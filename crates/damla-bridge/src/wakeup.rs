#![forbid(unsafe_code)]

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use damla_shared::{BRIDGE_WAKEUP_ARG, resolve_default_data_dir};

use crate::registry::{is_ephemeral_mount_path, write_file_atomic};

/// İsteğe bağlı ortam değişkeni geçersiz kılması (testler ve özel kurulumlar için).
pub const ENV_APP_BINARY: &str = "DAMLA_APP_BIN";

/// AppImage gibi taşınabilir kurulumlarda kalıcı ana uygulama yolunu saklayan dosya adı.
pub const APP_BINARY_POINTER_FILE: &str = "app_binary_path.txt";

/// Windows `CREATE_BREAKAWAY_FROM_JOB` bayrağı (Chrome Native Messaging Job Object'ten ayrılma).
pub const WIN_CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
/// Windows `CREATE_NEW_PROCESS_GROUP` bayrağı.
pub const WIN_CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
/// Windows `DETACHED_PROCESS` bayrağı.
pub const WIN_DETACHED_PROCESS: u32 = 0x0000_0008;

/// Windows birincil (breakaway) ve yedek süreç oluşturma bayraklarını döndürür.
pub const fn windows_wakeup_creation_flags() -> (u32, u32) {
    (
        WIN_CREATE_BREAKAWAY_FROM_JOB | WIN_CREATE_NEW_PROCESS_GROUP | WIN_DETACHED_PROCESS,
        WIN_CREATE_NEW_PROCESS_GROUP | WIN_DETACHED_PROCESS,
    )
}

/// Ana uygulamayı uyandırma arayüzü (testlerde sahte/casus uyandırıcı enjeksiyonu için).
pub trait AppWaker: Send + Sync {
    fn wake_main_app(&self) -> bool;
}

/// Gerçek ana Damla masaüstü ikilisini `--bridge-wakeup` ile bağımsız olarak başlatan uyandırıcı.
#[derive(Debug, Default, Clone)]
pub struct SystemAppWaker {
    explicit_binary: Option<PathBuf>,
}

impl SystemAppWaker {
    pub fn new() -> Self {
        Self {
            explicit_binary: None,
        }
    }

    pub fn with_binary(path: PathBuf) -> Self {
        Self {
            explicit_binary: Some(path),
        }
    }
}

impl AppWaker for SystemAppWaker {
    fn wake_main_app(&self) -> bool {
        let target = if let Some(bin) = &self.explicit_binary {
            Some(bin.clone())
        } else {
            let current_exe = std::env::current_exe().ok();
            discover_app_binary(current_exe.as_deref())
        };

        let Some(app_bin) = target else {
            eprintln!(
                "damla-bridge: ana Damla uygulaması bulunamadı; istek bridge_inbox tablosunda beklemeye alındı"
            );
            return false;
        };

        match spawn_detached_wakeup(&app_bin) {
            Ok(()) => true,
            Err(err) => {
                eprintln!(
                    "damla-bridge: ana uygulama `{}` (`{BRIDGE_WAKEUP_ARG}`) başlatılamadı: {err}",
                    app_bin.display()
                );
                false
            }
        }
    }
}

/// Kalıcı ana Damla uygulama yolunu (`APPIMAGE` veya kurulu ikili) `<data_dir>/app_binary_path.txt`
/// dosyasına atomik olarak kaydeder; geçici `.mount_` yolları asla kaydedilmez.
pub fn record_persistent_app_binary(data_dir: &Path, app_binary: &Path) -> io::Result<()> {
    if is_ephemeral_mount_path(app_binary) || !app_binary.is_file() {
        return Ok(());
    }
    let pointer_path = data_dir.join(APP_BINARY_POINTER_FILE);
    let clean_path = app_binary.to_string_lossy();
    write_file_atomic(&pointer_path, clean_path.as_bytes())
}

fn read_recorded_app_binary(data_dir: &Path) -> Option<PathBuf> {
    let raw = fs::read_to_string(data_dir.join(APP_BINARY_POINTER_FILE)).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let candidate = PathBuf::from(trimmed);
    if !is_ephemeral_mount_path(&candidate) && candidate.is_file() {
        Some(candidate)
    } else {
        None
    }
}

/// Çalıştırılabilir ana Damla masaüstü uygulamasının yolunu çözümler.
pub fn discover_app_binary(bridge_exe: Option<&Path>) -> Option<PathBuf> {
    if let Some(raw) = std::env::var_os(ENV_APP_BINARY)
        && !raw.is_empty()
    {
        let candidate = PathBuf::from(raw);
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    discover_app_binary_from_bridge_exe(bridge_exe)
}

pub fn discover_app_binary_from_bridge_exe(bridge_exe: Option<&Path>) -> Option<PathBuf> {
    #[cfg(windows)]
    const SIBLING_NAMES: &[&str] = &["Damla.exe", "damla-app.exe", "damla.exe"];
    #[cfg(not(windows))]
    const SIBLING_NAMES: &[&str] = &["damla-app", "Damla", "damla"];

    if let Some(parent) = bridge_exe.and_then(Path::parent) {
        for name in SIBLING_NAMES {
            let candidate = parent.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    if let Some(data_dir) = resolve_default_data_dir()
        && let Some(recorded) = read_recorded_app_binary(&data_dir)
    {
        return Some(recorded);
    }

    #[cfg(unix)]
    {
        let mut standard_candidates = vec![
            PathBuf::from("/usr/bin/damla-app"),
            PathBuf::from("/usr/bin/Damla"),
            PathBuf::from("/usr/local/bin/damla-app"),
        ];
        if let Some(home) = dirs::home_dir() {
            standard_candidates.push(home.join(".local/bin/damla-app"));
            standard_candidates.push(home.join(".local/bin/Damla"));
        }
        for candidate in standard_candidates {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    #[cfg(windows)]
    {
        let mut standard_candidates = Vec::new();
        if let Some(local) = std::env::var_os("LOCALAPPDATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
        {
            standard_candidates.push(local.join("Programs").join("Damla").join("Damla.exe"));
            standard_candidates.push(local.join("Programs").join("Damla").join("damla-app.exe"));
        }
        if let Some(pf) = std::env::var_os("ProgramFiles")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
        {
            standard_candidates.push(pf.join("Damla").join("Damla.exe"));
            standard_candidates.push(pf.join("Damla").join("damla-app.exe"));
        }
        for candidate in standard_candidates {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    find_in_path(SIBLING_NAMES)
}

fn find_in_path(names: &[&str]) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        for name in names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Ana Damla uygulamasını `--bridge-wakeup` bayrağıyla tamamen bağımsız (detached) başlatır.
///
/// - **Her iki platformda:** `stdin/stdout/stderr` kesinlikle `Stdio::null()` yapılır;
///   böylece ana uygulama Native Messaging borularını asla açık tutmaz veya bozmaz.
/// - **Linux/Unix:** `CommandExt::process_group(0)` ile bağımsız süreç grubunda başlatılır
///   (`unsafe` kod kullanılmaz).
/// - **Windows:** Önce `CREATE_BREAKAWAY_FROM_JOB | CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS`
///   denenir; Chrome Job Object kısıtlamasıyla reddedilirse hata `stderr`'e loglanıp
///   `CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS` yedeğiyle tekrar denenir.
pub fn spawn_detached_wakeup(app_bin: &Path) -> io::Result<()> {
    spawn_detached_with_args(app_bin, &[BRIDGE_WAKEUP_ARG])
}

pub fn spawn_detached_with_args(app_bin: &Path, args: &[&str]) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;

        let mut cmd = Command::new(app_bin);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0);

        cmd.spawn().map(|_child| ())
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;

        let (primary_flags, fallback_flags) = windows_wakeup_creation_flags();

        let mut primary = Command::new(app_bin);
        primary
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(primary_flags);

        match primary.spawn() {
            Ok(_child) => Ok(()),
            Err(primary_err) => {
                eprintln!(
                    "damla-bridge: CREATE_BREAKAWAY_FROM_JOB ile başlatma başarısız ({primary_err}); yedek bayraklarla tekrar deneniyor"
                );
                let mut fallback = Command::new(app_bin);
                fallback
                    .args(args)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .creation_flags(fallback_flags);
                fallback.spawn().map(|_child| ())
            }
        }
    }
}
