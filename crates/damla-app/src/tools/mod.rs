#![forbid(unsafe_code)]

pub mod archive;
pub mod checksum;
pub mod fs_atomic;
pub mod github;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use damla_shared::{ToolId, ToolMetadata};
use futures_util::StreamExt;
use reqwest::Client;
use thiserror::Error;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::db::{Database, DbError};
use crate::paths::AppPaths;
use crate::platform_process::{ProcessError, ProcessRegistry};

use self::archive::{ArchiveKind, extract_binaries_by_name};
use self::checksum::{
    parse_deno_checksum, parse_sha256sums_for_file, sha256_file, verify_file_sha256,
};
use self::fs_atomic::{set_executable_permissions, swap_with_bak_rollback, temp_path_for};
use self::github::{GitHubRelease, select_nm3u8dl_asset};

const USER_AGENT: &str = "Damla/0.1.0 (+https://github.com/damla-app)";
const SMOKE_TEST_TIMEOUT: Duration = Duration::from_secs(20);
const YTDLP_UPDATE_MIN_INTERVAL_HOURS: i64 = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetPlatform {
    LinuxX64,
    WindowsX64,
}

impl TargetPlatform {
    pub fn current() -> Self {
        #[cfg(windows)]
        {
            Self::WindowsX64
        }
        #[cfg(not(windows))]
        {
            Self::LinuxX64
        }
    }

    pub fn yt_dlp_asset_name(self) -> &'static str {
        match self {
            Self::LinuxX64 => "yt-dlp_linux",
            Self::WindowsX64 => "yt-dlp.exe",
        }
    }

    pub fn yt_dlp_binary_name(self) -> &'static str {
        match self {
            Self::LinuxX64 => "yt-dlp",
            Self::WindowsX64 => "yt-dlp.exe",
        }
    }

    pub fn deno_archive_name(self) -> &'static str {
        match self {
            Self::LinuxX64 => "deno-x86_64-unknown-linux-gnu.zip",
            Self::WindowsX64 => "deno-x86_64-pc-windows-msvc.zip",
        }
    }

    pub fn deno_binary_name(self) -> &'static str {
        match self {
            Self::LinuxX64 => "deno",
            Self::WindowsX64 => "deno.exe",
        }
    }

    pub fn nm3u8dl_binary_name(self) -> &'static str {
        match self {
            Self::LinuxX64 => "N_m3u8DL-RE",
            Self::WindowsX64 => "N_m3u8DL-RE.exe",
        }
    }

    pub fn nm3u8dl_archive_kind(self) -> ArchiveKind {
        match self {
            Self::LinuxX64 => ArchiveKind::TarGz,
            Self::WindowsX64 => ArchiveKind::Zip,
        }
    }

    pub fn ffmpeg_archive_name(self) -> &'static str {
        match self {
            Self::LinuxX64 => "ffmpeg-master-latest-linux64-gpl.tar.xz",
            Self::WindowsX64 => "ffmpeg-master-latest-win64-gpl.zip",
        }
    }

    pub fn ffmpeg_archive_kind(self) -> ArchiveKind {
        match self {
            Self::LinuxX64 => ArchiveKind::TarXz,
            Self::WindowsX64 => ArchiveKind::Zip,
        }
    }

    pub fn ffmpeg_binary_names(self) -> [&'static str; 2] {
        match self {
            Self::LinuxX64 => ["ffmpeg", "ffprobe"],
            Self::WindowsX64 => ["ffmpeg.exe", "ffprobe.exe"],
        }
    }
}

/// 4 harici aracın indirme ve doğrulama uç noktaları (testlerde mock sunucuya yönlendirilebilir).
#[derive(Debug, Clone)]
pub struct ToolEndpoints {
    pub yt_dlp_base_url: String,
    pub deno_base_url: String,
    pub nm3u8dl_latest_api_url: String,
    pub ffmpeg_base_url: String,
}

impl Default for ToolEndpoints {
    fn default() -> Self {
        Self {
            yt_dlp_base_url: "https://github.com/yt-dlp/yt-dlp/releases/latest/download".to_owned(),
            deno_base_url: "https://github.com/denoland/deno/releases/latest/download".to_owned(),
            nm3u8dl_latest_api_url:
                "https://api.github.com/repos/nilaoda/N_m3u8DL-RE/releases/latest".to_owned(),
            ffmpeg_base_url: "https://github.com/yt-dlp/FFmpeg-Builds/releases/download/latest"
                .to_owned(),
        }
    }
}

#[derive(Debug, Error)]
pub enum ToolError {
    #[error("ağ isteği başarısız oldu: {0}")]
    Http(#[from] reqwest::Error),
    #[error("HTTP hata durumu ({status}): {url}")]
    HttpStatus { status: u16, url: String },
    #[error("dosya sistemi hatası: {0}")]
    Io(#[from] std::io::Error),
    #[error("veritabanı hatası: {0}")]
    Db(#[from] DbError),
    #[error("alt süreç hatası: {0}")]
    Process(#[from] ProcessError),
    #[error("geçersiz SHA-256 biçimi: {0}")]
    InvalidChecksumFormat(String),
    #[error("checksum dosyasında beklenen kayıt bulunamadı: {filename}")]
    ChecksumEntryNotFound { filename: String },
    #[error("SHA-256 eşleşmedi ({file}): beklenen={expected}, gerçek={actual}")]
    ChecksumMismatch {
        file: PathBuf,
        expected: String,
        actual: String,
    },
    #[error("güvensiz arşiv yolu reddedildi: {0}")]
    UnsafeArchivePath(String),
    #[error("arşiv hatası: {0}")]
    Archive(String),
    #[error("arşiv içinde beklenen ikili bulunamadı: {binary}")]
    BinaryNotFoundInArchive { binary: String },
    #[error("{tool} için {platform:?} platformuna uygun sürüm varlığı bulunamadı")]
    ReleaseAssetNotFound {
        tool: &'static str,
        platform: TargetPlatform,
    },
    #[error("ikili duman testi başarısız oldu ({tool}): {reason}")]
    SmokeTestFailed { tool: &'static str, reason: String },
    #[error("arka plan görev hatası: {0}")]
    Join(#[from] tokio::task::JoinError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledTool {
    pub path: PathBuf,
    pub sha256: String,
    pub version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledFfmpegPair {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    pub archive_sha256: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManagedToolSlot {
    YtDlp,
    Deno,
    Nm3u8dlRe,
    FfmpegPair,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolStepStage {
    Downloading,
    Verifying,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolBootstrapProgress {
    pub completed_count: usize,
    pub total_missing: usize,
    pub overall_percent: f64,
    pub stage: ToolStepStage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum YtDlpUpdateOutcome {
    SkippedRecentlyChecked,
    AlreadyUpToDate {
        sha256: String,
    },
    Updated {
        path: PathBuf,
        version: String,
        sha256: String,
    },
}

#[derive(Clone)]
pub struct ToolManager {
    paths: AppPaths,
    platform: TargetPlatform,
    endpoints: ToolEndpoints,
    client: Client,
    processes: ProcessRegistry,
    op_lock: Arc<tokio::sync::Mutex<()>>,
}

impl ToolManager {
    pub fn new(paths: AppPaths, processes: ProcessRegistry) -> Result<Self, ToolError> {
        Self::with_config(
            paths,
            TargetPlatform::current(),
            ToolEndpoints::default(),
            processes,
        )
    }

    pub fn with_config(
        paths: AppPaths,
        platform: TargetPlatform,
        endpoints: ToolEndpoints,
        processes: ProcessRegistry,
    ) -> Result<Self, ToolError> {
        let client = Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(Duration::from_secs(20))
            .timeout(Duration::from_secs(600))
            .build()?;

        Ok(Self {
            paths,
            platform,
            endpoints,
            client,
            processes,
            op_lock: Arc::new(tokio::sync::Mutex::new(())),
        })
    }

    pub fn bin_dir(&self) -> &Path {
        &self.paths.bin_dir
    }

    pub fn yt_dlp_path(&self) -> PathBuf {
        self.paths.bin_dir.join(self.platform.yt_dlp_binary_name())
    }

    pub fn deno_path(&self) -> PathBuf {
        self.paths.bin_dir.join(self.platform.deno_binary_name())
    }

    pub fn nm3u8dl_path(&self) -> PathBuf {
        self.paths.bin_dir.join(self.platform.nm3u8dl_binary_name())
    }

    pub fn ffmpeg_path(&self) -> PathBuf {
        let [ffmpeg, _] = self.platform.ffmpeg_binary_names();
        self.paths.bin_dir.join(ffmpeg)
    }

    pub fn ffprobe_path(&self) -> PathBuf {
        let [_, ffprobe] = self.platform.ffmpeg_binary_names();
        self.paths.bin_dir.join(ffprobe)
    }

    /// Eksik olan çekirdek araç yuvalarını döndürür.
    pub async fn missing_tools(&self) -> Vec<ManagedToolSlot> {
        let mut missing = Vec::with_capacity(4);
        if !is_file_async(&self.yt_dlp_path()).await {
            missing.push(ManagedToolSlot::YtDlp);
        }
        if !is_file_async(&self.deno_path()).await {
            missing.push(ManagedToolSlot::Deno);
        }
        if !is_file_async(&self.nm3u8dl_path()).await {
            missing.push(ManagedToolSlot::Nm3u8dlRe);
        }
        if !is_file_async(&self.ffmpeg_path()).await || !is_file_async(&self.ffprobe_path()).await {
            missing.push(ManagedToolSlot::FfmpegPair);
        }
        missing
    }

    /// 4 çekirdek aracın tamamının diskte mevcut olup olmadığını döndürür.
    pub async fn all_tools_present(&self) -> bool {
        self.missing_tools().await.is_empty()
    }

    /// 4 çekirdek aracın tümünü eksikse indirip SHA-256 ile doğrulayarak kurar.
    pub async fn ensure_all_tools(&self, db: Option<&Database>) -> Result<(), ToolError> {
        self.ensure_all_tools_with_progress(db, |_| {}).await
    }

    /// 4 çekirdek araçtan eksik olanları ilerleme geri bildirimiyle indirip SHA-256 ile doğrular.
    pub async fn ensure_all_tools_with_progress<F>(
        &self,
        db: Option<&Database>,
        on_progress: F,
    ) -> Result<(), ToolError>
    where
        F: Fn(ToolBootstrapProgress) + Send + Sync,
    {
        let _op_guard = self.op_lock.lock().await;
        tokio::fs::create_dir_all(&self.paths.bin_dir).await?;

        let missing = self.missing_tools().await;
        let total = missing.len();
        if total == 0 {
            return Ok(());
        }

        for (idx, slot) in missing.into_iter().enumerate() {
            let report = |stage: ToolStepStage, local_fraction: f64| {
                let clamped = local_fraction.clamp(0.0, 1.0);
                let overall = ((idx as f64 + clamped) / total as f64) * 100.0;
                on_progress(ToolBootstrapProgress {
                    completed_count: idx,
                    total_missing: total,
                    overall_percent: overall.clamp(0.0, 100.0),
                    stage,
                });
            };

            report(ToolStepStage::Downloading, 0.0);
            match slot {
                ManagedToolSlot::YtDlp => {
                    self.install_or_update_yt_dlp_with_progress(db, Utc::now(), &report)
                        .await?;
                }
                ManagedToolSlot::Deno => {
                    self.install_deno_with_progress(db, &report).await?;
                }
                ManagedToolSlot::Nm3u8dlRe => {
                    self.install_nm3u8dl_with_progress(db, &report).await?;
                }
                ManagedToolSlot::FfmpegPair => {
                    self.install_ffmpeg_pair_with_progress(db, &report).await?;
                }
            }

            on_progress(ToolBootstrapProgress {
                completed_count: idx + 1,
                total_missing: total,
                overall_percent: (((idx + 1) as f64 / total as f64) * 100.0).clamp(0.0, 100.0),
                stage: ToolStepStage::Verifying,
            });
        }

        Ok(())
    }

    /// 4 çekirdek aracın tamamını SHA-256 / sürüm özeti üzerinden denetler ve yalnızca
    /// eksik veya yeni sürümü bulunanları günceller. Güncellenen bileşen sayısını döndürür.
    pub async fn check_and_update_all(&self, db: &Database) -> Result<usize, ToolError> {
        let _op_guard = self.op_lock.lock().await;
        tokio::fs::create_dir_all(&self.paths.bin_dir).await?;
        let mut updated = 0usize;

        // 1) yt-dlp: zorunlu güncelleme denetimi (SHA-256 + --version + .bak rollback; -U yasak).
        if matches!(
            self.update_yt_dlp_if_due_unlocked(db, Utc::now(), true)
                .await?,
            YtDlpUpdateOutcome::Updated { .. }
        ) {
            updated += 1;
        }

        // 2) deno: .sha256sum özetini kayıtlı özetle karşılaştır.
        let deno_archive = self.platform.deno_archive_name();
        let deno_base = self.endpoints.deno_base_url.trim_end_matches('/');
        let deno_sum_text = self
            .fetch_text(&format!("{deno_base}/{deno_archive}.sha256sum"))
            .await?;
        let deno_expected = parse_deno_checksum(&deno_sum_text, Some(deno_archive))?;
        let deno_meta = db.get_tool_metadata(ToolId::Deno).await?;
        let deno_up_to_date = is_file_async(&self.deno_path()).await
            && deno_meta
                .as_ref()
                .and_then(|m| m.sha256.as_deref())
                .is_some_and(|s| s == deno_expected);
        if deno_up_to_date {
            if let Some(mut meta) = deno_meta {
                let now = Utc::now();
                meta.last_checked_at = Some(now);
                meta.updated_at = now;
                db.upsert_tool_metadata(meta).await?;
            }
        } else {
            self.install_deno_with_progress(Some(db), &|_, _| {})
                .await?;
            updated += 1;
        }

        // 3) N_m3u8DL-RE: GitHub API asset digest özetini karşılaştır.
        let release: GitHubRelease = self
            .fetch_json(&self.endpoints.nm3u8dl_latest_api_url)
            .await?;
        let selected = select_nm3u8dl_asset(&release, self.platform)?;
        let re_meta = db.get_tool_metadata(ToolId::Nm3u8dlRe).await?;
        let re_up_to_date = is_file_async(&self.nm3u8dl_path()).await
            && re_meta
                .as_ref()
                .and_then(|m| m.sha256.as_deref())
                .is_some_and(|s| s == selected.sha256);
        if re_up_to_date {
            if let Some(mut meta) = re_meta {
                let now = Utc::now();
                meta.last_checked_at = Some(now);
                meta.updated_at = now;
                db.upsert_tool_metadata(meta).await?;
            }
        } else {
            self.install_nm3u8dl_with_progress(Some(db), &|_, _| {})
                .await?;
            updated += 1;
        }

        // 4) ffmpeg + ffprobe: checksums.sha256 özetini karşılaştır.
        let ff_archive = self.platform.ffmpeg_archive_name();
        let ff_base = self.endpoints.ffmpeg_base_url.trim_end_matches('/');
        let ff_sums = self
            .fetch_text(&format!("{ff_base}/checksums.sha256"))
            .await?;
        let ff_expected = parse_sha256sums_for_file(&ff_sums, ff_archive)?;
        let ff_meta = db.get_tool_metadata(ToolId::Ffmpeg).await?;
        let ff_up_to_date = is_file_async(&self.ffmpeg_path()).await
            && is_file_async(&self.ffprobe_path()).await
            && ff_meta
                .as_ref()
                .and_then(|m| m.sha256.as_deref())
                .is_some_and(|s| s == ff_expected);
        if ff_up_to_date {
            if let Some(mut meta) = ff_meta {
                let now = Utc::now();
                meta.last_checked_at = Some(now);
                meta.updated_at = now;
                db.upsert_tool_metadata(meta).await?;
            }
        } else {
            self.install_ffmpeg_pair_with_progress(Some(db), &|_, _| {})
                .await?;
            updated += 1;
        }

        Ok(updated)
    }

    /// `yt-dlp` ikilisini günde en fazla 1 kez (`force == false`) kontrol edip günceller.
    /// `yt-dlp -U` / `--update` kesinlikle kullanılmaz.
    pub async fn update_yt_dlp_if_due(
        &self,
        db: &Database,
        now: DateTime<Utc>,
        force: bool,
    ) -> Result<YtDlpUpdateOutcome, ToolError> {
        let _op_guard = self.op_lock.lock().await;
        self.update_yt_dlp_if_due_unlocked(db, now, force).await
    }

    async fn update_yt_dlp_if_due_unlocked(
        &self,
        db: &Database,
        now: DateTime<Utc>,
        force: bool,
    ) -> Result<YtDlpUpdateOutcome, ToolError> {
        let target = self.yt_dlp_path();
        if !force
            && is_file_async(&target).await
            && let Some(meta) = db.get_tool_metadata(ToolId::YtDlp).await?
            && let Some(last_checked) = meta.last_checked_at
            && now.signed_duration_since(last_checked)
                < chrono::Duration::hours(YTDLP_UPDATE_MIN_INTERVAL_HOURS)
        {
            return Ok(YtDlpUpdateOutcome::SkippedRecentlyChecked);
        }

        self.install_or_update_yt_dlp_with_progress(Some(db), now, &|_, _| {})
            .await
    }

    /// `yt-dlp` indirir, `SHA2-256SUMS` ile doğrular, `--version` duman testinden geçirir
    /// ve `.bak` rollback korumasıyla atomik olarak kurar.
    pub async fn install_or_update_yt_dlp(
        &self,
        db: Option<&Database>,
        now: DateTime<Utc>,
    ) -> Result<YtDlpUpdateOutcome, ToolError> {
        let _op_guard = self.op_lock.lock().await;
        self.install_or_update_yt_dlp_with_progress(db, now, &|_, _| {})
            .await
    }

    async fn install_or_update_yt_dlp_with_progress(
        &self,
        db: Option<&Database>,
        now: DateTime<Utc>,
        report: &(dyn Fn(ToolStepStage, f64) + Send + Sync),
    ) -> Result<YtDlpUpdateOutcome, ToolError> {
        tokio::fs::create_dir_all(&self.paths.bin_dir).await?;

        let asset_name = self.platform.yt_dlp_asset_name();
        let sums_url = format!(
            "{}/SHA2-256SUMS",
            self.endpoints.yt_dlp_base_url.trim_end_matches('/')
        );
        let sums_text = self.fetch_text(&sums_url).await?;
        let expected_sha = parse_sha256sums_for_file(&sums_text, asset_name)?;

        let target = self.yt_dlp_path();
        if is_file_async(&target).await {
            let target_clone = target.clone();
            let current_sha =
                tokio::task::spawn_blocking(move || sha256_file(&target_clone)).await??;
            if current_sha == expected_sha {
                if let Some(database) = db {
                    let existing_ver = database
                        .get_tool_metadata(ToolId::YtDlp)
                        .await?
                        .and_then(|m| m.version);
                    database
                        .upsert_tool_metadata(ToolMetadata {
                            tool_id: ToolId::YtDlp,
                            version: existing_ver,
                            sha256: Some(current_sha.clone()),
                            installed_path: Some(target.to_string_lossy().into_owned()),
                            last_checked_at: Some(now),
                            updated_at: now,
                        })
                        .await?;
                }
                return Ok(YtDlpUpdateOutcome::AlreadyUpToDate {
                    sha256: current_sha,
                });
            }
        }

        let download_url = format!(
            "{}/{asset_name}",
            self.endpoints.yt_dlp_base_url.trim_end_matches('/')
        );
        let staged_tmp = temp_path_for(&target);
        self.download_and_verify_tmp_with_progress(
            &download_url,
            &staged_tmp,
            &expected_sha,
            report,
        )
        .await?;

        let staged_perm = staged_tmp.clone();
        tokio::task::spawn_blocking(move || set_executable_permissions(&staged_perm)).await??;

        // Canlıya almadan önce yeni ikili üzerinde `--version` duman testi çalıştır.
        report(ToolStepStage::Verifying, 0.92);
        let version = match self.smoke_test_yt_dlp(&staged_tmp).await {
            Ok(ver) => ver,
            Err(err) => {
                let _ = tokio::fs::remove_file(&staged_tmp).await;
                return Err(err);
            }
        };

        // Mevcut çalışan ikiliyi `.bak` yedekleyip yeni sürümü atomik olarak taşı.
        let target_for_swap = target.clone();
        let staged_for_swap = staged_tmp.clone();
        let swap_res: Result<(), ToolError> = tokio::task::spawn_blocking(move || {
            swap_with_bak_rollback(&target_for_swap, &staged_for_swap, |installed_path| {
                if !installed_path.is_file() {
                    return Err(ToolError::SmokeTestFailed {
                        tool: "yt-dlp",
                        reason: "hedef dosya geçiş sonrası bulunamadı".to_owned(),
                    });
                }
                Ok(())
            })
        })
        .await?;
        swap_res?;

        if let Some(database) = db {
            database
                .upsert_tool_metadata(ToolMetadata {
                    tool_id: ToolId::YtDlp,
                    version: Some(version.clone()),
                    sha256: Some(expected_sha.clone()),
                    installed_path: Some(target.to_string_lossy().into_owned()),
                    last_checked_at: Some(now),
                    updated_at: now,
                })
                .await?;
        }

        Ok(YtDlpUpdateOutcome::Updated {
            path: target,
            version,
            sha256: expected_sha,
        })
    }

    /// Tam `deno` ikilisini (`denort` değil) indirir, `.zip.sha256sum` ile doğrular ve çıkarır.
    pub async fn install_deno(&self, db: Option<&Database>) -> Result<InstalledTool, ToolError> {
        let _op_guard = self.op_lock.lock().await;
        self.install_deno_with_progress(db, &|_, _| {}).await
    }

    async fn install_deno_with_progress(
        &self,
        db: Option<&Database>,
        report: &(dyn Fn(ToolStepStage, f64) + Send + Sync),
    ) -> Result<InstalledTool, ToolError> {
        tokio::fs::create_dir_all(&self.paths.bin_dir).await?;

        let archive_name = self.platform.deno_archive_name();
        let base = self.endpoints.deno_base_url.trim_end_matches('/');
        let checksum_url = format!("{base}/{archive_name}.sha256sum");
        let archive_url = format!("{base}/{archive_name}");

        let checksum_text = self.fetch_text(&checksum_url).await?;
        let expected_sha = parse_deno_checksum(&checksum_text, Some(archive_name))?;

        let archive_tmp = self.paths.bin_dir.join(format!("{archive_name}.tmp"));
        self.download_and_verify_tmp_with_progress(
            &archive_url,
            &archive_tmp,
            &expected_sha,
            report,
        )
        .await?;

        report(ToolStepStage::Verifying, 0.92);
        let bin_name = self.platform.deno_binary_name();
        let dest_dir = self.paths.bin_dir.clone();
        let archive_for_extract = archive_tmp.clone();
        let extract_res = tokio::task::spawn_blocking(move || {
            let res = extract_binaries_by_name(
                &archive_for_extract,
                ArchiveKind::Zip,
                &[bin_name],
                &dest_dir,
            );
            let _ = fs::remove_file(&archive_for_extract);
            res
        })
        .await??;

        let installed_path = extract_res.get(bin_name).cloned().ok_or_else(|| {
            ToolError::BinaryNotFoundInArchive {
                binary: bin_name.to_owned(),
            }
        })?;

        if let Some(database) = db {
            let now = Utc::now();
            database
                .upsert_tool_metadata(ToolMetadata {
                    tool_id: ToolId::Deno,
                    version: None,
                    sha256: Some(expected_sha.clone()),
                    installed_path: Some(installed_path.to_string_lossy().into_owned()),
                    last_checked_at: Some(now),
                    updated_at: now,
                })
                .await?;
        }

        Ok(InstalledTool {
            path: installed_path,
            sha256: expected_sha,
            version: None,
        })
    }

    /// `N_m3u8DL-RE` son sürümünü GitHub Releases API'den sorgular, platform varlığını seçer,
    /// asset `digest` (`sha256:...`) ile doğrular ve çıkarır.
    pub async fn install_nm3u8dl(&self, db: Option<&Database>) -> Result<InstalledTool, ToolError> {
        let _op_guard = self.op_lock.lock().await;
        self.install_nm3u8dl_with_progress(db, &|_, _| {}).await
    }

    async fn install_nm3u8dl_with_progress(
        &self,
        db: Option<&Database>,
        report: &(dyn Fn(ToolStepStage, f64) + Send + Sync),
    ) -> Result<InstalledTool, ToolError> {
        tokio::fs::create_dir_all(&self.paths.bin_dir).await?;

        let release: GitHubRelease = self
            .fetch_json(&self.endpoints.nm3u8dl_latest_api_url)
            .await?;
        let selected = select_nm3u8dl_asset(&release, self.platform)?;

        let archive_tmp = self.paths.bin_dir.join(format!("{}.tmp", selected.name));
        self.download_and_verify_tmp_with_progress(
            &selected.download_url,
            &archive_tmp,
            &selected.sha256,
            report,
        )
        .await?;

        report(ToolStepStage::Verifying, 0.92);
        let bin_name = self.platform.nm3u8dl_binary_name();
        let kind = self.platform.nm3u8dl_archive_kind();
        let dest_dir = self.paths.bin_dir.clone();
        let archive_for_extract = archive_tmp.clone();
        let extract_res = tokio::task::spawn_blocking(move || {
            let res = extract_binaries_by_name(&archive_for_extract, kind, &[bin_name], &dest_dir);
            let _ = fs::remove_file(&archive_for_extract);
            res
        })
        .await??;

        let installed_path = extract_res.get(bin_name).cloned().ok_or_else(|| {
            ToolError::BinaryNotFoundInArchive {
                binary: bin_name.to_owned(),
            }
        })?;

        if let Some(database) = db {
            let now = Utc::now();
            database
                .upsert_tool_metadata(ToolMetadata {
                    tool_id: ToolId::Nm3u8dlRe,
                    version: Some(selected.tag_name.clone()),
                    sha256: Some(selected.sha256.clone()),
                    installed_path: Some(installed_path.to_string_lossy().into_owned()),
                    last_checked_at: Some(now),
                    updated_at: now,
                })
                .await?;
        }

        Ok(InstalledTool {
            path: installed_path,
            sha256: selected.sha256,
            version: Some(selected.tag_name),
        })
    }

    /// `yt-dlp/FFmpeg-Builds` `latest` arşivini `checksums.sha256` ile doğrulayıp
    /// içinden `ffmpeg` ve `ffprobe` ikililerini özyinelemeli çıkarır.
    pub async fn install_ffmpeg_pair(
        &self,
        db: Option<&Database>,
    ) -> Result<InstalledFfmpegPair, ToolError> {
        let _op_guard = self.op_lock.lock().await;
        self.install_ffmpeg_pair_with_progress(db, &|_, _| {}).await
    }

    async fn install_ffmpeg_pair_with_progress(
        &self,
        db: Option<&Database>,
        report: &(dyn Fn(ToolStepStage, f64) + Send + Sync),
    ) -> Result<InstalledFfmpegPair, ToolError> {
        tokio::fs::create_dir_all(&self.paths.bin_dir).await?;

        let archive_name = self.platform.ffmpeg_archive_name();
        let base = self.endpoints.ffmpeg_base_url.trim_end_matches('/');
        let checksum_url = format!("{base}/checksums.sha256");
        let archive_url = format!("{base}/{archive_name}");

        let sums_text = self.fetch_text(&checksum_url).await?;
        let expected_sha = parse_sha256sums_for_file(&sums_text, archive_name)?;

        let archive_tmp = self.paths.bin_dir.join(format!("{archive_name}.tmp"));
        self.download_and_verify_tmp_with_progress(
            &archive_url,
            &archive_tmp,
            &expected_sha,
            report,
        )
        .await?;

        report(ToolStepStage::Verifying, 0.92);
        let [ffmpeg_name, ffprobe_name] = self.platform.ffmpeg_binary_names();
        let kind = self.platform.ffmpeg_archive_kind();
        let dest_dir = self.paths.bin_dir.clone();
        let archive_for_extract = archive_tmp.clone();
        let extract_res = tokio::task::spawn_blocking(move || {
            let res = extract_binaries_by_name(
                &archive_for_extract,
                kind,
                &[ffmpeg_name, ffprobe_name],
                &dest_dir,
            );
            let _ = fs::remove_file(&archive_for_extract);
            res
        })
        .await??;

        let ffmpeg = extract_res.get(ffmpeg_name).cloned().ok_or_else(|| {
            ToolError::BinaryNotFoundInArchive {
                binary: ffmpeg_name.to_owned(),
            }
        })?;
        let ffprobe = extract_res.get(ffprobe_name).cloned().ok_or_else(|| {
            ToolError::BinaryNotFoundInArchive {
                binary: ffprobe_name.to_owned(),
            }
        })?;

        if let Some(database) = db {
            let now = Utc::now();
            for (tool_id, path) in [(ToolId::Ffmpeg, &ffmpeg), (ToolId::Ffprobe, &ffprobe)] {
                database
                    .upsert_tool_metadata(ToolMetadata {
                        tool_id,
                        version: Some("latest".to_owned()),
                        sha256: Some(expected_sha.clone()),
                        installed_path: Some(path.to_string_lossy().into_owned()),
                        last_checked_at: Some(now),
                        updated_at: now,
                    })
                    .await?;
            }
        }

        Ok(InstalledFfmpegPair {
            ffmpeg,
            ffprobe,
            archive_sha256: expected_sha,
        })
    }

    async fn smoke_test_yt_dlp(&self, binary_path: &Path) -> Result<String, ToolError> {
        let mut cmd = Command::new(binary_path);
        cmd.arg("--version");
        let output = self.processes.run_capture(cmd, SMOKE_TEST_TIMEOUT).await?;

        if !output.status.success() {
            return Err(ToolError::SmokeTestFailed {
                tool: "yt-dlp",
                reason: format!("çıkış durumu: {}", output.status),
            });
        }

        let version = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if version.is_empty() {
            return Err(ToolError::SmokeTestFailed {
                tool: "yt-dlp",
                reason: "--version boş çıktı döndürdü".to_owned(),
            });
        }
        Ok(version)
    }

    async fn fetch_text(&self, url: &str) -> Result<String, ToolError> {
        let resp = self.client.get(url).send().await?;
        let status = resp.status();
        if !status.is_success() {
            return Err(ToolError::HttpStatus {
                status: status.as_u16(),
                url: url.to_owned(),
            });
        }
        Ok(resp.text().await?)
    }

    async fn fetch_json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, ToolError> {
        let resp = self
            .client
            .get(url)
            .header("Accept", "application/vnd.github+json")
            .send()
            .await?;
        let status = resp.status();
        if !status.is_success() {
            return Err(ToolError::HttpStatus {
                status: status.as_u16(),
                url: url.to_owned(),
            });
        }
        Ok(resp.json::<T>().await?)
    }

    /// URL'den içeriği `.tmp` dosyasına indirip SHA-256 doğrulamasından geçirir.
    /// Herhangi bir indirme veya hash hatasında `.tmp` dosyası derhal silinir.
    async fn download_and_verify_tmp_with_progress(
        &self,
        url: &str,
        tmp_path: &Path,
        expected_sha256: &str,
        report: &(dyn Fn(ToolStepStage, f64) + Send + Sync),
    ) -> Result<(), ToolError> {
        let resp = self.client.get(url).send().await?;
        let status = resp.status();
        if !status.is_success() {
            return Err(ToolError::HttpStatus {
                status: status.as_u16(),
                url: url.to_owned(),
            });
        }

        let total_len = resp.content_length();
        let mut downloaded: u64 = 0;
        let mut last_reported_frac: f64 = -1.0;

        let mut file = tokio::fs::File::create(tmp_path).await?;
        let mut stream = resp.bytes_stream();
        let write_result: Result<(), ToolError> = async {
            while let Some(chunk_res) = stream.next().await {
                let chunk = chunk_res?;
                file.write_all(&chunk).await?;
                downloaded = downloaded.saturating_add(chunk.len() as u64);
                if let Some(total) = total_len
                    && total > 0
                {
                    let frac = (downloaded as f64 / total as f64).clamp(0.0, 1.0) * 0.85;
                    if frac - last_reported_frac >= 0.02 || downloaded >= total {
                        report(ToolStepStage::Downloading, frac);
                        last_reported_frac = frac;
                    }
                }
            }
            file.flush().await?;
            file.sync_all().await?;
            Ok(())
        }
        .await;

        drop(file);

        if let Err(err) = write_result {
            let _ = tokio::fs::remove_file(tmp_path).await;
            return Err(err);
        }

        report(ToolStepStage::Verifying, 0.88);
        let path_for_hash = tmp_path.to_path_buf();
        let expected_owned = expected_sha256.to_owned();
        let verify_res = tokio::task::spawn_blocking(move || {
            verify_file_sha256(&path_for_hash, &expected_owned)
        })
        .await?;

        if let Err(err) = verify_res {
            let _ = tokio::fs::remove_file(tmp_path).await;
            return Err(err);
        }

        Ok(())
    }
}

async fn is_file_async(path: &Path) -> bool {
    tokio::fs::metadata(path)
        .await
        .map(|m| m.is_file())
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use flate2::Compression;
    #[cfg(unix)]
    use flate2::write::GzEncoder;
    use sha2::{Digest, Sha256};
    use std::io::Write;
    #[cfg(unix)]
    use tar::Builder as TarBuilder;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};
    #[cfg(unix)]
    use xz2::write::XzEncoder;
    use zip::write::SimpleFileOptions;

    fn sha256_bytes(bytes: &[u8]) -> String {
        hex::encode(Sha256::digest(bytes))
    }

    fn build_zip_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut cursor = std::io::Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut cursor);
            for (name, data) in entries {
                writer
                    .start_file(*name, SimpleFileOptions::default())
                    .expect("start_file");
                writer.write_all(data).expect("write");
            }
            writer.finish().expect("finish");
        }
        cursor.into_inner()
    }

    #[cfg(unix)]
    fn build_tar_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut buf = Vec::new();
        {
            let mut builder = TarBuilder::new(&mut buf);
            for (name, data) in entries {
                let mut hdr = tar::Header::new_gnu();
                hdr.set_size(data.len() as u64);
                hdr.set_mode(0o755);
                hdr.set_cksum();
                builder.append_data(&mut hdr, *name, *data).expect("append");
            }
            builder.finish().expect("finish");
        }
        buf
    }

    #[cfg(unix)]
    fn build_tar_gz_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let tar_bytes = build_tar_bytes(entries);
        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&tar_bytes).expect("gz write");
        enc.finish().expect("gz finish")
    }

    #[cfg(unix)]
    fn build_tar_xz_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let tar_bytes = build_tar_bytes(entries);
        let mut enc = XzEncoder::new(Vec::new(), 1);
        enc.write_all(&tar_bytes).expect("xz write");
        enc.finish().expect("xz finish")
    }

    fn mock_manager(tmp: &Path, server_uri: &str) -> ToolManager {
        let paths = AppPaths::from_root(tmp.join("data"), tmp.join("downloads"));
        paths.ensure_dirs().expect("dirs");
        let endpoints = ToolEndpoints {
            yt_dlp_base_url: format!("{server_uri}/yt-dlp"),
            deno_base_url: format!("{server_uri}/deno"),
            nm3u8dl_latest_api_url: format!("{server_uri}/nm3u8dl/releases/latest"),
            ffmpeg_base_url: format!("{server_uri}/ffmpeg"),
        };
        ToolManager::with_config(
            paths,
            TargetPlatform::LinuxX64,
            endpoints,
            ProcessRegistry::new(),
        )
        .expect("manager")
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn full_mock_install_for_all_four_tools_and_daily_yt_dlp_update_guard() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let server = MockServer::start().await;
        let manager = mock_manager(tmp.path(), &server.uri());
        let db = Database::open(tmp.path().join("data/damla.db"))
            .await
            .expect("db");

        // 1) yt-dlp v1 (gerçek çalıştırılabilir kabuk betiği, --version destekli)
        let yt_dlp_v1 =
            b"#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 2026.12.12; exit 0; fi\nexit 1\n";
        let yt_dlp_v1_sha = sha256_bytes(yt_dlp_v1);
        Mock::given(method("GET"))
            .and(path("/yt-dlp/SHA2-256SUMS"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_string(format!("{yt_dlp_v1_sha}  yt-dlp_linux\n")),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/yt-dlp/yt-dlp_linux"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(yt_dlp_v1.as_slice()))
            .mount(&server)
            .await;

        // 2) deno (.zip + PowerShell Get-FileHash biçimli .sha256sum)
        let deno_zip = build_zip_bytes(&[("nested/deno", b"fake-deno-full-binary")]);
        let deno_sha = sha256_bytes(&deno_zip);
        let deno_ps_sum = format!(
            "Algorithm : SHA256\r\nHash      : {}\r\nPath      : C:\\release\\deno-x86_64-unknown-linux-gnu.zip\r\n",
            deno_sha.to_ascii_uppercase()
        );
        Mock::given(method("GET"))
            .and(path("/deno/deno-x86_64-unknown-linux-gnu.zip.sha256sum"))
            .respond_with(ResponseTemplate::new(200).set_body_string(deno_ps_sum))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/deno/deno-x86_64-unknown-linux-gnu.zip"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(deno_zip))
            .mount(&server)
            .await;

        // 3) N_m3u8DL-RE (GitHub API + digest + .tar.gz)
        let re_targz = build_tar_gz_bytes(&[("N_m3u8DL-RE_v0.6.0/N_m3u8DL-RE", b"fake-re-binary")]);
        let re_sha = sha256_bytes(&re_targz);
        let release_json = serde_json::json!({
            "tag_name": "v0.6.0-beta",
            "assets": [
                {
                    "name": "N_m3u8DL-RE_v0.6.0-beta_linux-x64-musl_20260629.tar.gz",
                    "browser_download_url": format!("{}/nm3u8dl/musl.tar.gz", server.uri()),
                    "digest": format!("sha256:{}", "0".repeat(64))
                },
                {
                    "name": "N_m3u8DL-RE_v0.6.0-beta_linux-x64_20260629.tar.gz",
                    "browser_download_url": format!("{}/nm3u8dl/linux-x64.tar.gz", server.uri()),
                    "digest": format!("sha256:{re_sha}")
                }
            ]
        });
        Mock::given(method("GET"))
            .and(path("/nm3u8dl/releases/latest"))
            .respond_with(ResponseTemplate::new(200).set_body_json(release_json))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/nm3u8dl/linux-x64.tar.gz"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(re_targz))
            .mount(&server)
            .await;

        // 4) ffmpeg + ffprobe (.tar.xz + checksums.sha256)
        let ffmpeg_tarxz = build_tar_xz_bytes(&[
            (
                "ffmpeg-master-latest-linux64-gpl/bin/ffmpeg",
                b"fake-ffmpeg",
            ),
            (
                "ffmpeg-master-latest-linux64-gpl/bin/ffprobe",
                b"fake-ffprobe",
            ),
        ]);
        let ffmpeg_sha = sha256_bytes(&ffmpeg_tarxz);
        Mock::given(method("GET"))
            .and(path("/ffmpeg/checksums.sha256"))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                "{ffmpeg_sha}  ffmpeg-master-latest-linux64-gpl.tar.xz\n"
            )))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/ffmpeg/ffmpeg-master-latest-linux64-gpl.tar.xz"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(ffmpeg_tarxz))
            .mount(&server)
            .await;

        // Tüm 4 aracı ilerleme geri bildirimiyle kur.
        assert_eq!(manager.missing_tools().await.len(), 4);
        assert!(!manager.all_tools_present().await);

        let progress_samples = std::sync::Arc::new(std::sync::Mutex::new(Vec::<f64>::new()));
        let samples_clone = std::sync::Arc::clone(&progress_samples);
        manager
            .ensure_all_tools_with_progress(Some(&db), move |p| {
                samples_clone
                    .lock()
                    .expect("samples lock")
                    .push(p.overall_percent);
            })
            .await
            .expect("tüm 4 araç kurulmalı");

        assert!(manager.all_tools_present().await);
        let samples = progress_samples.lock().expect("samples").clone();
        assert!(!samples.is_empty());
        assert!(
            samples.windows(2).all(|w| w[1] + f64::EPSILON >= w[0]),
            "bootstrap ilerlemesi monoton olmalı: {samples:?}"
        );
        assert!((samples.last().copied().unwrap_or(0.0) - 100.0).abs() < 0.01);

        // Tüm araçlar güncelken check_and_update_all 0 döndürmeli.
        let updated_count = manager
            .check_and_update_all(&db)
            .await
            .expect("update check");
        assert_eq!(updated_count, 0);

        assert!(manager.yt_dlp_path().is_file());
        assert_eq!(
            fs::read(manager.deno_path()).expect("deno"),
            b"fake-deno-full-binary"
        );
        assert_eq!(
            fs::read(manager.nm3u8dl_path()).expect("re"),
            b"fake-re-binary"
        );
        assert_eq!(
            fs::read(manager.ffmpeg_path()).expect("ffmpeg"),
            b"fake-ffmpeg"
        );
        assert_eq!(
            fs::read(manager.ffprobe_path()).expect("ffprobe"),
            b"fake-ffprobe"
        );

        // Günde max 1 kez kontrol: 1 saat sonra force=false -> SkippedRecentlyChecked.
        let one_hour_later = Utc::now() + chrono::Duration::hours(1);
        let outcome = manager
            .update_yt_dlp_if_due(&db, one_hour_later, false)
            .await
            .expect("skip");
        assert_eq!(outcome, YtDlpUpdateOutcome::SkippedRecentlyChecked);

        // 25 saat sonra aynı hash -> AlreadyUpToDate.
        let next_day = Utc::now() + chrono::Duration::hours(25);
        let outcome_same = manager
            .update_yt_dlp_if_due(&db, next_day, false)
            .await
            .expect("already up to date");
        assert_eq!(
            outcome_same,
            YtDlpUpdateOutcome::AlreadyUpToDate {
                sha256: yt_dlp_v1_sha
            }
        );

        // Eşzamanlı check_and_update_all + force yt-dlp güncellemesi .tmp yarışı veya deadlock üretmemeli.
        let (c1, c2) = tokio::join!(
            manager.check_and_update_all(&db),
            manager.update_yt_dlp_if_due(&db, next_day, true),
        );
        assert_eq!(c1.expect("concurrent check_and_update_all"), 0);
        assert!(matches!(
            c2.expect("concurrent yt-dlp update"),
            YtDlpUpdateOutcome::AlreadyUpToDate { .. }
        ));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn yt_dlp_updater_rejects_broken_binary_without_clobbering_working_install() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let server = MockServer::start().await;
        let manager = mock_manager(tmp.path(), &server.uri());
        let db = Database::open(tmp.path().join("data/damla.db"))
            .await
            .expect("db");

        // Mevcut çalışan sürümü diske yerleştir.
        let working = b"#!/bin/sh\necho 2026.12.01\n";
        fs::write(manager.yt_dlp_path(), working).expect("write working");
        set_executable_permissions(&manager.yt_dlp_path()).expect("chmod");

        // Bozuk yeni sürüm (--version 1 çıkış kodu verir).
        let broken = b"#!/bin/sh\nexit 1\n";
        let broken_sha = sha256_bytes(broken);
        Mock::given(method("GET"))
            .and(path("/yt-dlp/SHA2-256SUMS"))
            .respond_with(
                ResponseTemplate::new(200).set_body_string(format!("{broken_sha}  yt-dlp_linux\n")),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/yt-dlp/yt-dlp_linux"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(broken.as_slice()))
            .mount(&server)
            .await;

        let err = manager
            .update_yt_dlp_if_due(&db, Utc::now(), true)
            .await
            .expect_err("duman testi başarısız olmalı");
        assert!(matches!(err, ToolError::SmokeTestFailed { .. }));

        // Mevcut çalışan ikili korunmalı ve .tmp bırakılmamalı.
        assert_eq!(fs::read(manager.yt_dlp_path()).expect("read"), working);
        assert!(!temp_path_for(&manager.yt_dlp_path()).exists());
    }

    #[tokio::test]
    async fn checksum_mismatch_deletes_tmp_file_immediately() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let server = MockServer::start().await;
        let manager = mock_manager(tmp.path(), &server.uri());

        Mock::given(method("GET"))
            .and(path("/yt-dlp/SHA2-256SUMS"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_string(format!("{}  yt-dlp_linux\n", "f".repeat(64))),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/yt-dlp/yt-dlp_linux"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"corrupted-data".as_slice()))
            .mount(&server)
            .await;

        let err = manager
            .install_or_update_yt_dlp(None, Utc::now())
            .await
            .expect_err("hash eşleşmemeli");
        assert!(matches!(err, ToolError::ChecksumMismatch { .. }));
        assert!(!temp_path_for(&manager.yt_dlp_path()).exists());
        assert!(!manager.yt_dlp_path().exists());
    }

    #[tokio::test]
    async fn windows_platform_installs_deno_nm3u8dl_and_ffmpeg_zip_assets() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let server = MockServer::start().await;
        let paths = AppPaths::from_root(tmp.path().join("data"), tmp.path().join("downloads"));
        paths.ensure_dirs().expect("dirs");
        let endpoints = ToolEndpoints {
            yt_dlp_base_url: format!("{}/yt-dlp", server.uri()),
            deno_base_url: format!("{}/deno", server.uri()),
            nm3u8dl_latest_api_url: format!("{}/nm3u8dl/releases/latest", server.uri()),
            ffmpeg_base_url: format!("{}/ffmpeg", server.uri()),
        };
        let manager = ToolManager::with_config(
            paths,
            TargetPlatform::WindowsX64,
            endpoints,
            ProcessRegistry::new(),
        )
        .expect("win manager");

        // Deno Windows PowerShell Get-FileHash + deno.exe
        let deno_zip = build_zip_bytes(&[("deno.exe", b"win-deno-exe")]);
        let deno_sha = sha256_bytes(&deno_zip);
        Mock::given(method("GET"))
            .and(path("/deno/deno-x86_64-pc-windows-msvc.zip.sha256sum"))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                "\r\nAlgorithm : SHA256\r\nHash      : {}\r\nPath      : C:\\a\\deno-x86_64-pc-windows-msvc.zip\r\n",
                deno_sha.to_ascii_uppercase()
            )))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/deno/deno-x86_64-pc-windows-msvc.zip"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(deno_zip))
            .mount(&server)
            .await;

        // N_m3u8DL-RE Windows win-x64 .zip
        let re_zip = build_zip_bytes(&[("N_m3u8DL-RE_v0.6.0/N_m3u8DL-RE.exe", b"win-re-exe")]);
        let re_sha = sha256_bytes(&re_zip);
        Mock::given(method("GET"))
            .and(path("/nm3u8dl/releases/latest"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "tag_name": "v0.6.0-beta",
                "assets": [
                    {
                        "name": "N_m3u8DL-RE_v0.6.0-beta_win-arm64_20260629.zip",
                        "browser_download_url": format!("{}/nm3u8dl/arm64.zip", server.uri()),
                        "digest": format!("sha256:{}", "1".repeat(64))
                    },
                    {
                        "name": "N_m3u8DL-RE_v0.6.0-beta_win-x64_20260629.zip",
                        "browser_download_url": format!("{}/nm3u8dl/win-x64.zip", server.uri()),
                        "digest": format!("sha256:{re_sha}")
                    }
                ]
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/nm3u8dl/win-x64.zip"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(re_zip))
            .mount(&server)
            .await;

        // FFmpeg Windows win64-gpl.zip
        let ffmpeg_zip = build_zip_bytes(&[
            (
                "ffmpeg-master-latest-win64-gpl/bin/ffmpeg.exe",
                b"win-ffmpeg",
            ),
            (
                "ffmpeg-master-latest-win64-gpl/bin/ffprobe.exe",
                b"win-ffprobe",
            ),
        ]);
        let ffmpeg_sha = sha256_bytes(&ffmpeg_zip);
        Mock::given(method("GET"))
            .and(path("/ffmpeg/checksums.sha256"))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                "{ffmpeg_sha}  ffmpeg-master-latest-win64-gpl.zip\n"
            )))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/ffmpeg/ffmpeg-master-latest-win64-gpl.zip"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(ffmpeg_zip))
            .mount(&server)
            .await;

        let deno = manager.install_deno(None).await.expect("win deno");
        assert_eq!(fs::read(deno.path).expect("read"), b"win-deno-exe");

        let re = manager.install_nm3u8dl(None).await.expect("win re");
        assert_eq!(fs::read(re.path).expect("read"), b"win-re-exe");

        let ff = manager.install_ffmpeg_pair(None).await.expect("win ffmpeg");
        assert_eq!(fs::read(ff.ffmpeg).expect("read"), b"win-ffmpeg");
        assert_eq!(fs::read(ff.ffprobe).expect("read"), b"win-ffprobe");
    }

    #[tokio::test]
    async fn yt_dlp_windows_update_guard_and_sha256_match_work_cross_platform() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let server = MockServer::start().await;
        let paths = AppPaths::from_root(tmp.path().join("data"), tmp.path().join("downloads"));
        paths.ensure_dirs().expect("dirs");
        let endpoints = ToolEndpoints {
            yt_dlp_base_url: format!("{}/yt-dlp", server.uri()),
            deno_base_url: format!("{}/deno", server.uri()),
            nm3u8dl_latest_api_url: format!("{}/nm3u8dl/releases/latest", server.uri()),
            ffmpeg_base_url: format!("{}/ffmpeg", server.uri()),
        };
        let manager = ToolManager::with_config(
            paths.clone(),
            TargetPlatform::WindowsX64,
            endpoints,
            ProcessRegistry::new(),
        )
        .expect("win manager");
        let db = Database::open(&paths.db_path).await.expect("db");

        let existing = b"existing-yt-dlp-win-exe-bytes";
        let sha = sha256_bytes(existing);
        fs::write(manager.yt_dlp_path(), existing).expect("write yt-dlp.exe");
        Mock::given(method("GET"))
            .and(path("/yt-dlp/SHA2-256SUMS"))
            .respond_with(
                ResponseTemplate::new(200).set_body_string(format!("{sha}  yt-dlp.exe\n")),
            )
            .mount(&server)
            .await;

        let t0 = Utc::now();
        let first = manager
            .update_yt_dlp_if_due(&db, t0, false)
            .await
            .expect("first check");
        assert_eq!(
            first,
            YtDlpUpdateOutcome::AlreadyUpToDate {
                sha256: sha.clone()
            }
        );

        let within_day = manager
            .update_yt_dlp_if_due(&db, t0 + chrono::Duration::hours(1), false)
            .await
            .expect("throttled check");
        assert_eq!(within_day, YtDlpUpdateOutcome::SkippedRecentlyChecked);

        let next_day = manager
            .update_yt_dlp_if_due(&db, t0 + chrono::Duration::hours(25), false)
            .await
            .expect("next day check");
        assert_eq!(
            next_day,
            YtDlpUpdateOutcome::AlreadyUpToDate { sha256: sha }
        );
    }

    #[tokio::test]
    #[ignore = "Gerçek GitHub indirmesi yapar; canlı Linux doğrulaması için --ignored ile çalıştırılır"]
    async fn live_download_and_verify_yt_dlp_and_nm3u8dl_on_linux() {
        let paths = AppPaths::resolve().expect("paths");
        paths.ensure_dirs().expect("dirs");
        let manager = ToolManager::new(paths, ProcessRegistry::new()).expect("manager");

        let yt_outcome = manager
            .install_or_update_yt_dlp(None, Utc::now())
            .await
            .expect("gerçek yt-dlp indirimi ve SHA-256 + --version testi geçmeli");
        println!("yt-dlp outcome: {yt_outcome:?}");
        assert!(manager.yt_dlp_path().is_file());

        let re_installed = manager
            .install_nm3u8dl(None)
            .await
            .expect("gerçek N_m3u8DL-RE indirimi ve GitHub digest doğrulaması geçmeli");
        println!("N_m3u8DL-RE installed: {re_installed:?}");
        assert!(manager.nm3u8dl_path().is_file());
    }
}
