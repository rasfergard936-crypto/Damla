#![allow(unsafe_code)]

use std::collections::HashMap;
use std::process::{ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use thiserror::Error;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, ChildStderr, ChildStdout, Command};

/// Unix süreç grubuna zarif kapanma (SIGTERM) sonrası zorla kapatma (SIGKILL)
/// öncesinde tanınan standart bekleme süresi.
pub const DEFAULT_GRACE_PERIOD: Duration = Duration::from_secs(2);
const POLL_INTERVAL: Duration = Duration::from_millis(25);

#[derive(Debug, Error)]
pub enum ProcessError {
    #[error("alt süreç başlatılamadı: {0}")]
    Spawn(#[from] std::io::Error),
    #[error("alt süreç kimliği alınamadı")]
    MissingPid,
    #[error("alt süreç zaman aşımına uğradı")]
    Timeout,
    #[error("alt süreç çıktısı okunamadı: {0}")]
    PipeRead(std::io::Error),
    #[error("alt süreç çıktı görevi başarısız oldu: {0}")]
    OutputTaskJoin(#[from] tokio::task::JoinError),
    #[cfg(windows)]
    #[error("Windows Job Object yapılandırılamadı: {0}")]
    WindowsJobObject(std::io::Error),
}

#[derive(Debug, Clone)]
pub struct CapturedOutput {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

#[cfg(unix)]
#[derive(Debug, Clone, Copy)]
struct RegisteredProcess {
    pgid: libc::pid_t,
}

#[cfg(windows)]
#[derive(Debug)]
struct WindowsJobHandle {
    handle: Mutex<windows_sys::Win32::Foundation::HANDLE>,
}

#[cfg(windows)]
// HANDLE bir Win32 çekirdek nesnesi tanıtıcısıdır; erişim Mutex ile korunur.
unsafe impl Send for WindowsJobHandle {}
#[cfg(windows)]
unsafe impl Sync for WindowsJobHandle {}

#[cfg(windows)]
impl WindowsJobHandle {
    fn create() -> Result<Self, ProcessError> {
        use std::ptr;
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::JobObjects::{
            CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        };

        let job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if job.is_null() {
            return Err(ProcessError::WindowsJobObject(
                std::io::Error::last_os_error(),
            ));
        }

        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;

        let ok = unsafe {
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if ok == 0 {
            let err = std::io::Error::last_os_error();
            unsafe {
                CloseHandle(job);
            }
            return Err(ProcessError::WindowsJobObject(err));
        }

        Ok(Self {
            handle: Mutex::new(job),
        })
    }

    fn assign(&self, raw_process_handle: *mut core::ffi::c_void) -> Result<(), ProcessError> {
        use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;

        let guard = self.handle.lock().unwrap_or_else(|e| e.into_inner());
        let job = *guard;
        if job.is_null() {
            return Err(ProcessError::WindowsJobObject(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Windows Job Object kapalı",
            )));
        }
        let ok = unsafe { AssignProcessToJobObject(job, raw_process_handle) };
        if ok == 0 {
            return Err(ProcessError::WindowsJobObject(
                std::io::Error::last_os_error(),
            ));
        }
        Ok(())
    }

    fn terminate_and_close(&self) {
        use std::ptr;
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::JobObjects::TerminateJobObject;

        let mut guard = self.handle.lock().unwrap_or_else(|e| e.into_inner());
        let job = *guard;
        if !job.is_null() {
            unsafe {
                TerminateJobObject(job, 1);
                CloseHandle(job);
            }
            *guard = ptr::null_mut();
        }
    }
}

#[cfg(windows)]
impl Drop for WindowsJobHandle {
    fn drop(&mut self) {
        self.terminate_and_close();
    }
}

#[cfg(windows)]
#[derive(Debug, Clone)]
struct RegisteredProcess {
    job: Arc<WindowsJobHandle>,
}

/// Çalışan tüm izole alt süreçlerin kaydını tutar; kapanış ve sinyal
/// anında tüm süreç gruplarını veya Job Object ağaçlarını temizler.
#[derive(Debug, Clone, Default)]
pub struct ProcessRegistry {
    next_token: Arc<AtomicU64>,
    active: Arc<Mutex<HashMap<u64, RegisteredProcess>>>,
}

impl ProcessRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Alt süreci platforma özgü izolasyonla başlatır:
    /// - Her iki platformda `stdin(Stdio::null())` zorunludur.
    /// - Linux/Unix: `CommandExt::process_group(0)` ile ayrı süreç grubu.
    /// - Windows: `CREATE_NO_WINDOW` + `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`.
    pub fn spawn(&self, cmd: Command) -> Result<ManagedChild, ProcessError> {
        self.spawn_with_grace(cmd, DEFAULT_GRACE_PERIOD)
    }

    pub fn spawn_with_grace(
        &self,
        mut cmd: Command,
        grace_period: Duration,
    ) -> Result<ManagedChild, ProcessError> {
        cmd.stdin(Stdio::null());

        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;

            cmd.as_std_mut().process_group(0);
            let child = cmd.spawn()?;
            let pid_u32 = child.id().ok_or(ProcessError::MissingPid)?;
            let pgid = libc::pid_t::try_from(pid_u32).map_err(|_| ProcessError::MissingPid)?;
            let token = self.next_token.fetch_add(1, Ordering::Relaxed);
            self.lock_active().insert(token, RegisteredProcess { pgid });
            Ok(ManagedChild {
                child,
                token,
                registry: self.clone(),
                grace_period,
                cleaned: false,
                pgid,
            })
        }

        #[cfg(windows)]
        {
            let _ = grace_period;
            use std::os::windows::process::CommandExt;
            use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

            cmd.as_std_mut().creation_flags(CREATE_NO_WINDOW);
            let job = Arc::new(WindowsJobHandle::create()?);
            let mut child = cmd.spawn()?;
            if let Some(raw_handle) = child.raw_handle()
                && let Err(err) = job.assign(raw_handle)
                && matches!(child.try_wait(), Ok(None))
            {
                let _ = child.start_kill();
                return Err(err);
            }
            let token = self.next_token.fetch_add(1, Ordering::Relaxed);
            self.lock_active().insert(
                token,
                RegisteredProcess {
                    job: Arc::clone(&job),
                },
            );
            Ok(ManagedChild {
                child,
                token,
                registry: self.clone(),
                cleaned: false,
                job,
            })
        }
    }

    /// Kısa ömürlü bir komutu (ör. `--version` duman testi) izole olarak çalıştırır
    /// ve zaman aşımı halinde tüm süreç grubunu temizler.
    pub async fn run_capture(
        &self,
        mut cmd: Command,
        timeout: Duration,
    ) -> Result<CapturedOutput, ProcessError> {
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = self.spawn(cmd)?;
        let mut stdout_pipe = child.take_stdout();
        let mut stderr_pipe = child.take_stderr();

        let stdout_task = tokio::spawn(async move {
            let mut buf = Vec::new();
            if let Some(mut out) = stdout_pipe.take() {
                out.read_to_end(&mut buf).await?;
            }
            Ok::<Vec<u8>, std::io::Error>(buf)
        });
        let stderr_task = tokio::spawn(async move {
            let mut buf = Vec::new();
            if let Some(mut err) = stderr_pipe.take() {
                err.read_to_end(&mut buf).await?;
            }
            Ok::<Vec<u8>, std::io::Error>(buf)
        });

        let status = match tokio::time::timeout(timeout, child.wait()).await {
            Ok(Ok(status)) => status,
            Ok(Err(err)) => {
                stdout_task.abort();
                stderr_task.abort();
                return Err(ProcessError::Spawn(err));
            }
            Err(_) => {
                child.terminate_async().await;
                stdout_task.abort();
                stderr_task.abort();
                return Err(ProcessError::Timeout);
            }
        };

        let stdout = stdout_task.await?.map_err(ProcessError::PipeRead)?;
        let stderr = stderr_task.await?.map_err(ProcessError::PipeRead)?;
        Ok(CapturedOutput {
            status,
            stdout,
            stderr,
        })
    }

    fn lock_active(&self) -> MutexGuard<'_, HashMap<u64, RegisteredProcess>> {
        self.active.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn active_count(&self) -> usize {
        self.lock_active().len()
    }

    fn unregister(&self, token: u64) {
        self.lock_active().remove(&token);
    }

    /// Kayıtlı tüm süreç gruplarını bloklayıcı olarak sonlandırır (uygulama kapanışı).
    pub fn terminate_all_blocking(&self) {
        self.terminate_all_blocking_with_grace(DEFAULT_GRACE_PERIOD);
    }

    pub fn terminate_all_blocking_with_grace(&self, grace_period: Duration) {
        let entries: Vec<RegisteredProcess> = {
            let mut guard = self.lock_active();
            guard.drain().map(|(_, entry)| entry).collect()
        };

        if entries.is_empty() {
            return;
        }

        #[cfg(unix)]
        {
            let mut remaining: Vec<libc::pid_t> = Vec::with_capacity(entries.len());
            for entry in entries {
                if send_killpg(entry.pgid, libc::SIGTERM) {
                    remaining.push(entry.pgid);
                }
            }

            let deadline = Instant::now() + grace_period;
            while !remaining.is_empty() && Instant::now() < deadline {
                remaining.retain(|&pgid| process_group_has_live_non_zombie(pgid));
                if !remaining.is_empty() {
                    std::thread::sleep(POLL_INTERVAL);
                }
            }

            for pgid in remaining {
                if process_group_has_live_non_zombie(pgid) {
                    let _ = send_killpg(pgid, libc::SIGKILL);
                }
            }
        }

        #[cfg(windows)]
        {
            let _ = grace_period;
            for entry in entries {
                entry.job.terminate_and_close();
            }
        }
    }

    /// Kayıtlı tüm süreç gruplarını Tokio worker'larını bloklamadan sonlandırır.
    pub async fn terminate_all_async(&self) {
        self.terminate_all_async_with_grace(DEFAULT_GRACE_PERIOD)
            .await;
    }

    pub async fn terminate_all_async_with_grace(&self, grace_period: Duration) {
        let registry = self.clone();
        if let Err(err) = tokio::task::spawn_blocking(move || {
            registry.terminate_all_blocking_with_grace(grace_period);
        })
        .await
        {
            tracing::warn!("Alt süreç grubu temizleme görevi sonlanırken hata oluştu: {err}");
        }
    }

    /// Linux/Unix sistemlerde `SIGINT` veya `SIGTERM` sinyallerinden biri gelene kadar bekler.
    #[cfg(unix)]
    pub async fn wait_for_shutdown_signal(&self) -> bool {
        use tokio::signal::unix::{SignalKind, signal};

        let mut sigint = match signal(SignalKind::interrupt()) {
            Ok(s) => s,
            Err(err) => {
                tracing::warn!("SIGINT yakalayıcı kurulamadı: {err}");
                return false;
            }
        };
        let mut sigterm = match signal(SignalKind::terminate()) {
            Ok(s) => s,
            Err(err) => {
                tracing::warn!("SIGTERM yakalayıcı kurulamadı: {err}");
                return false;
            }
        };

        tokio::select! {
            _ = sigint.recv() => {
                tracing::info!("SIGINT alındı; tüm alt süreç grupları sonlandırılıyor");
            }
            _ = sigterm.recv() => {
                tracing::info!("SIGTERM alındı; tüm alt süreç grupları sonlandırılıyor");
            }
        }
        true
    }

    /// Windows sistemlerde Ctrl+C kapanış sinyalini bekler.
    #[cfg(windows)]
    pub async fn wait_for_shutdown_signal(&self) -> bool {
        match tokio::signal::ctrl_c().await {
            Ok(()) => {
                tracing::info!("Ctrl+C alındı; tüm alt süreç ağaçları sonlandırılıyor");
                true
            }
            Err(err) => {
                tracing::warn!("Ctrl+C yakalayıcı kurulamadı: {err}");
                false
            }
        }
    }

    /// Platform kapanış sinyallerini bekler, tüm alt süreç gruplarını veya Job Object
    /// ağaçlarını temizler ve `on_shutdown` çağırır.
    pub async fn wait_and_terminate_on_signal<F>(&self, on_shutdown: F)
    where
        F: FnOnce() + Send + 'static,
    {
        if self.wait_for_shutdown_signal().await {
            self.terminate_all_async().await;
            on_shutdown();
        }
    }

    /// Arka plan görevinde platform kapanış sinyal yakalayıcısını başlatır.
    pub fn install_signal_handlers<F>(&self, on_shutdown: F) -> tokio::task::JoinHandle<()>
    where
        F: FnOnce() + Send + 'static,
    {
        let registry = self.clone();
        tokio::spawn(async move {
            registry.wait_and_terminate_on_signal(on_shutdown).await;
        })
    }
}

/// İzole edilmiş alt süreç tutacağı. `Drop` edildiğinde süreç veya alt süreçleri
/// hâlâ hayattaysa platforma özgü temiz sonlandırma uygular.
pub struct ManagedChild {
    child: Child,
    token: u64,
    registry: ProcessRegistry,
    #[cfg(unix)]
    grace_period: Duration,
    cleaned: bool,
    #[cfg(unix)]
    pgid: libc::pid_t,
    #[cfg(windows)]
    job: Arc<WindowsJobHandle>,
}

impl ManagedChild {
    pub fn id(&self) -> Option<u32> {
        self.child.id()
    }

    #[cfg(unix)]
    pub fn pgid(&self) -> libc::pid_t {
        self.pgid
    }

    pub fn take_stdout(&mut self) -> Option<ChildStdout> {
        self.child.stdout.take()
    }

    pub fn take_stderr(&mut self) -> Option<ChildStderr> {
        self.child.stderr.take()
    }

    pub fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
        let res = self.child.try_wait()?;
        if res.is_some() {
            self.cleanup_after_direct_exit();
        }
        Ok(res)
    }

    pub async fn wait(&mut self) -> std::io::Result<ExitStatus> {
        let status = self.child.wait().await?;
        self.cleanup_after_direct_exit_async().await;
        Ok(status)
    }

    /// Alt süreç grubunu Tokio worker'larını bloklamadan sonlandırır.
    pub async fn terminate_async(&mut self) {
        if self.cleaned {
            return;
        }

        #[cfg(unix)]
        {
            let pgid = self.pgid;
            let _ = self.child.try_wait();

            if send_killpg(pgid, libc::SIGTERM) {
                let deadline = Instant::now() + self.grace_period;
                while Instant::now() < deadline {
                    let _ = self.child.try_wait();
                    if !process_group_alive(pgid) {
                        break;
                    }
                    tokio::time::sleep(POLL_INTERVAL).await;
                }

                let _ = self.child.try_wait();
                if process_group_alive(pgid) {
                    let _ = send_killpg(pgid, libc::SIGKILL);
                }
            }

            let reap_deadline = Instant::now() + Duration::from_secs(1);
            while Instant::now() < reap_deadline {
                let child_reaped = !matches!(self.child.try_wait(), Ok(None));
                if child_reaped && !process_group_alive(pgid) {
                    break;
                }
                tokio::time::sleep(POLL_INTERVAL).await;
            }
        }

        #[cfg(windows)]
        {
            self.job.terminate_and_close();
            let _ = self.child.start_kill();
            // Sürecin çekirdek düzeyinde kapanıp NTFS dosya tanıtıcılarını serbest bırakmasını bekle.
            let _ = tokio::time::timeout(Duration::from_secs(2), self.child.wait()).await;
        }

        self.cleaned = true;
        self.registry.unregister(self.token);
    }

    /// Alt süreç grubunu senkron olarak sonlandırır (`Drop` ve kapanış için).
    pub fn terminate_blocking(&mut self) {
        if self.cleaned {
            return;
        }
        self.cleaned = true;

        #[cfg(unix)]
        {
            let pgid = self.pgid;
            let _ = self.child.try_wait();

            if send_killpg(pgid, libc::SIGTERM) {
                let deadline = Instant::now() + self.grace_period;
                while Instant::now() < deadline {
                    let _ = self.child.try_wait();
                    if !process_group_alive(pgid) {
                        break;
                    }
                    std::thread::sleep(POLL_INTERVAL);
                }

                let _ = self.child.try_wait();
                if process_group_alive(pgid) {
                    let _ = send_killpg(pgid, libc::SIGKILL);
                }
            }

            let reap_deadline = Instant::now() + Duration::from_secs(1);
            while Instant::now() < reap_deadline {
                let child_reaped = !matches!(self.child.try_wait(), Ok(None));
                if child_reaped && !process_group_alive(pgid) {
                    break;
                }
                std::thread::sleep(POLL_INTERVAL);
            }
        }

        #[cfg(windows)]
        {
            self.job.terminate_and_close();
            let _ = self.child.start_kill();
            let reap_deadline = Instant::now() + Duration::from_secs(1);
            while Instant::now() < reap_deadline {
                let child_reaped = !matches!(self.child.try_wait(), Ok(None));
                if child_reaped && !process_group_alive(pgid) {
                    break;
                }
                std::thread::sleep(POLL_INTERVAL);
            }
        }

        self.registry.unregister(self.token);
    }

    async fn cleanup_after_direct_exit_async(&mut self) {
        if self.cleaned {
            return;
        }

        #[cfg(unix)]
        {
            // Doğrudan çocuk çıkmış olsa bile süreç grubunda yetim torun kalmışsa
            // Tokio worker'ını bloklamadan asenkron temizle.
            if process_group_alive(self.pgid) {
                self.terminate_async().await;
                return;
            }
        }

        #[cfg(windows)]
        {
            self.job.terminate_and_close();
        }

        self.cleaned = true;
        self.registry.unregister(self.token);
    }

    fn cleanup_after_direct_exit(&mut self) {
        if self.cleaned {
            return;
        }

        #[cfg(unix)]
        {
            // Doğrudan çocuk çıkmış olsa bile süreç grubunda yetim torun kalmışsa temizle.
            if process_group_alive(self.pgid) {
                self.terminate_blocking();
                return;
            }
        }

        #[cfg(windows)]
        {
            self.job.terminate_and_close();
        }

        self.cleaned = true;
        self.registry.unregister(self.token);
    }
}

impl Drop for ManagedChild {
    fn drop(&mut self) {
        self.terminate_blocking();
    }
}

#[cfg(unix)]
fn send_killpg(pgid: libc::pid_t, signal: libc::c_int) -> bool {
    if pgid <= 0 {
        return false;
    }
    let ret = unsafe { libc::killpg(pgid, signal) };
    if ret == 0 {
        return true;
    }
    let err = std::io::Error::last_os_error();
    err.raw_os_error() != Some(libc::ESRCH)
}

#[cfg(unix)]
fn process_group_alive(pgid: libc::pid_t) -> bool {
    send_killpg(pgid, 0)
}

#[cfg(target_os = "linux")]
fn process_group_has_live_non_zombie(pgid: libc::pid_t) -> bool {
    if !process_group_alive(pgid) {
        return false;
    }

    let Ok(entries) = std::fs::read_dir("/proc") else {
        return true;
    };

    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid_str) = name.to_str() else {
            continue;
        };
        if !pid_str.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
            continue;
        };
        if let Some((state, pgrp)) = parse_linux_proc_stat_state_and_pgrp(&stat)
            && pgrp == pgid
            && !matches!(state, 'Z' | 'X')
        {
            return true;
        }
    }

    false
}

#[cfg(all(unix, not(target_os = "linux")))]
fn process_group_has_live_non_zombie(pgid: libc::pid_t) -> bool {
    process_group_alive(pgid)
}

#[cfg(target_os = "linux")]
fn parse_linux_proc_stat_state_and_pgrp(stat: &str) -> Option<(char, libc::pid_t)> {
    // `/proc/<pid>/stat` biçimi: `<pid> (<comm>) <state> <ppid> <pgrp> ...`
    // `<comm>` boşluk ve parantez içerebileceğinden son `)` konumundan sonrası ayrıştırılır.
    let after_comm = stat.rsplit_once(')')?.1;
    let mut fields = after_comm.split_whitespace();
    let state = fields.next()?.chars().next()?;
    let _ppid = fields.next()?;
    let pgrp = fields.next()?.parse::<libc::pid_t>().ok()?;
    Some((state, pgrp))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::path::Path;

    fn pid_exists(pid: libc::pid_t) -> bool {
        let ret = unsafe { libc::kill(pid, 0) };
        if ret == 0 {
            return true;
        }
        std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
    }

    #[tokio::test]
    async fn stdin_is_null_and_does_not_block() {
        let registry = ProcessRegistry::new();
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "cat"]);
        let output = registry
            .run_capture(cmd, Duration::from_secs(3))
            .await
            .expect("stdin null olduğu için cat hemen EOF ile çıkmalı");
        assert!(output.status.success());
        assert!(output.stdout.is_empty());
        assert_eq!(registry.active_count(), 0);
    }

    #[tokio::test]
    async fn drop_kills_entire_process_group_including_grandchildren() {
        let registry = ProcessRegistry::new();
        let tmp = tempfile::tempdir().expect("tempdir");
        let pid_file = tmp.path().join("grandchild.pid");

        let mut cmd = Command::new("sh");
        cmd.args([
            "-c",
            "sleep 60 & echo $! > \"$1\"; wait",
            "sh",
            &pid_file.to_string_lossy(),
        ]);

        let child = registry.spawn(cmd).expect("alt süreç başlamalı");
        let pgid = child.pgid();
        assert_eq!(registry.active_count(), 1);

        // Torun sürecin PID dosyasını yazmasını bekle.
        let deadline = Instant::now() + Duration::from_secs(3);
        let grandchild_pid: libc::pid_t = loop {
            if let Ok(text) = std::fs::read_to_string(&pid_file)
                && let Ok(pid) = text.trim().parse::<libc::pid_t>()
            {
                break pid;
            }
            assert!(Instant::now() < deadline, "torun PID dosyası oluşmadı");
            tokio::time::sleep(Duration::from_millis(20)).await;
        };

        assert!(pid_exists(grandchild_pid), "torun süreç çalışıyor olmalı");

        // Drop tetikle: tüm süreç grubu SIGTERM ile temizlenmeli.
        drop(child);

        assert_eq!(registry.active_count(), 0);
        assert!(!process_group_alive(pgid), "süreç grubu sonlanmış olmalı");
        // Çekirdeğin torun süreci temizlemesi için kısa nefes.
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!pid_exists(grandchild_pid), "torun süreç yetim kalmamalı");
    }

    #[tokio::test]
    async fn sigterm_ignoring_process_group_escalates_to_sigkill_after_grace() {
        let registry = ProcessRegistry::new();
        let tmp = tempfile::tempdir().expect("tempdir");
        let ready_file = tmp.path().join("ready");

        let mut cmd = Command::new("sh");
        cmd.args([
            "-c",
            "trap '' TERM; touch \"$1\"; sleep 60",
            "sh",
            &ready_file.to_string_lossy(),
        ]);

        // Test süresini makul tutmak için 400ms grace ile escalation davranışını doğrula;
        // ayrıca DEFAULT_GRACE_PERIOD sabitinin kesin 2 saniye olduğunu assert et.
        assert_eq!(DEFAULT_GRACE_PERIOD, Duration::from_secs(2));
        let grace = Duration::from_millis(400);
        let mut child = registry
            .spawn_with_grace(cmd, grace)
            .expect("alt süreç başlamalı");
        let pgid = child.pgid();

        let deadline = Instant::now() + Duration::from_secs(3);
        while !Path::new(&ready_file).exists() {
            assert!(Instant::now() < deadline, "ready dosyası oluşmadı");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        let start = Instant::now();
        child.terminate_async().await;
        let elapsed = start.elapsed();

        assert!(
            elapsed >= Duration::from_millis(350),
            "SIGTERM sonrası grace süresi beklenmeden SIGKILL atılmamalı: {elapsed:?}"
        );
        assert!(
            !process_group_alive(pgid),
            "SIGTERM'i yok sayan süreç grubu SIGKILL ile kapatılmalı"
        );
        assert_eq!(registry.active_count(), 0);
    }

    #[tokio::test]
    async fn terminate_all_cleans_up_multiple_groups() {
        let registry = ProcessRegistry::new();

        let mut cmd1 = Command::new("sh");
        cmd1.args(["-c", "sleep 60"]);
        let mut cmd2 = Command::new("sh");
        cmd2.args(["-c", "sleep 60"]);

        let child1 = registry.spawn(cmd1).expect("child1");
        let child2 = registry.spawn(cmd2).expect("child2");
        let pgid1 = child1.pgid();
        let pgid2 = child2.pgid();
        assert_eq!(registry.active_count(), 2);

        let start = Instant::now();
        registry.terminate_all_async().await;
        let elapsed = start.elapsed();
        assert_eq!(registry.active_count(), 0);
        // Normal SIGTERM ile ölen süreçler unreaped zombie yüzünden 2 sn takılmamalı.
        assert!(
            elapsed < Duration::from_secs(1),
            "SIGTERM ile ölen süreçler için gereksiz 2s bekleme olmamalı: {elapsed:?}"
        );

        drop(child1);
        drop(child2);

        assert!(!process_group_alive(pgid1));
        assert!(!process_group_alive(pgid2));
    }

    #[tokio::test]
    async fn terminate_all_escalates_to_sigkill_for_sigterm_ignoring_group() {
        let registry = ProcessRegistry::new();
        let tmp = tempfile::tempdir().expect("tempdir");
        let ready_file = tmp.path().join("ready");

        let mut cmd = Command::new("sh");
        cmd.args([
            "-c",
            "trap '' TERM; touch \"$1\"; sleep 60",
            "sh",
            &ready_file.to_string_lossy(),
        ]);

        let child = registry.spawn(cmd).expect("child");
        let pgid = child.pgid();

        let deadline = Instant::now() + Duration::from_secs(3);
        while !Path::new(&ready_file).exists() {
            assert!(Instant::now() < deadline, "ready dosyası oluşmadı");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        let start = Instant::now();
        registry
            .terminate_all_async_with_grace(Duration::from_millis(300))
            .await;
        let elapsed = start.elapsed();
        assert!(
            elapsed >= Duration::from_millis(250),
            "grace süresi dolmadan SIGKILL atılmamalı: {elapsed:?}"
        );

        drop(child);
        assert!(!process_group_alive(pgid));
    }

    #[tokio::test]
    async fn wait_cleans_up_orphan_grandchild_async() {
        let registry = ProcessRegistry::new();
        let tmp = tempfile::tempdir().expect("tempdir");
        let pid_file = tmp.path().join("orphan.pid");

        let mut cmd = Command::new("sh");
        cmd.args([
            "-c",
            "sleep 60 & echo $! > \"$1\"; exit 0",
            "sh",
            &pid_file.to_string_lossy(),
        ]);

        let mut child = registry.spawn(cmd).expect("child");
        let pgid = child.pgid();
        let status = child.wait().await.expect("wait");
        assert!(status.success());

        assert_eq!(registry.active_count(), 0);
        assert!(!process_group_alive(pgid));
        if let Ok(text) = std::fs::read_to_string(&pid_file)
            && let Ok(grandchild_pid) = text.trim().parse::<libc::pid_t>()
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
            assert!(!pid_exists(grandchild_pid), "yetim torun temizlenmeli");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn proc_stat_parser_handles_spaces_and_parentheses_in_comm() {
        let sample = "4321 (my (weird) proc) Z 1000 4321 4321 0 -1 4194304";
        assert_eq!(
            parse_linux_proc_stat_state_and_pgrp(sample),
            Some(('Z', 4321))
        );

        let running = "9876 (sleep) S 4321 4321 4321 0 -1 4194304";
        assert_eq!(
            parse_linux_proc_stat_state_and_pgrp(running),
            Some(('S', 4321))
        );
    }
}
