#![forbid(unsafe_code)]

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadStatus {
    Queued,
    Preparing,
    Downloading,
    Merging,
    Paused,
    Completed,
    Failed,
}

impl DownloadStatus {
    /// Uygulama kapanırken yarım kalmış kabul edilip başlangıçta `Paused` yapılacak aktif durumlar.
    pub fn is_active(self) -> bool {
        matches!(self, Self::Preparing | Self::Downloading | Self::Merging)
    }

    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Preparing => "preparing",
            Self::Downloading => "downloading",
            Self::Merging => "merging",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Failed => "failed",
        }
    }

    pub fn from_db_str(value: &str) -> Option<Self> {
        match value {
            "queued" => Some(Self::Queued),
            "preparing" => Some(Self::Preparing),
            "downloading" => Some(Self::Downloading),
            "merging" => Some(Self::Merging),
            "paused" => Some(Self::Paused),
            "completed" => Some(Self::Completed),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }

    pub fn display_tr(self) -> &'static str {
        match self {
            Self::Queued => "Sırada",
            Self::Preparing => "Hazırlanıyor",
            Self::Downloading => "İndiriliyor",
            Self::Merging => "Birleştiriliyor",
            Self::Paused => "Duraklatıldı",
            Self::Completed => "Tamamlandı",
            Self::Failed => "Hata",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaFormat {
    VideoMp4,
    AudioMp3,
}

impl MediaFormat {
    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::VideoMp4 => "video_mp4",
            Self::AudioMp3 => "audio_mp3",
        }
    }

    pub fn from_db_str(value: &str) -> Option<Self> {
        match value {
            "video_mp4" => Some(Self::VideoMp4),
            "audio_mp3" => Some(Self::AudioMp3),
            _ => None,
        }
    }

    pub fn file_extension(self) -> &'static str {
        match self {
            Self::VideoMp4 => "mp4",
            Self::AudioMp3 => "mp3",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoQuality {
    Best,
    #[serde(alias = "1080p")]
    P1080,
    #[serde(alias = "720p")]
    P720,
    #[serde(alias = "480p")]
    P480,
}

impl VideoQuality {
    pub fn max_height(self) -> Option<u32> {
        match self {
            Self::Best => None,
            Self::P1080 => Some(1080),
            Self::P720 => Some(720),
            Self::P480 => Some(480),
        }
    }

    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::Best => "best",
            Self::P1080 => "1080p",
            Self::P720 => "720p",
            Self::P480 => "480p",
        }
    }

    pub fn from_db_str(value: &str) -> Option<Self> {
        match value {
            "best" => Some(Self::Best),
            "1080p" => Some(Self::P1080),
            "720p" => Some(Self::P720),
            "480p" => Some(Self::P480),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SpeedLimit {
    #[default]
    Unlimited,
    Mbps2,
    Mbps5,
    Mbps10,
}

impl SpeedLimit {
    pub fn bytes_per_sec(self) -> Option<u64> {
        match self {
            Self::Unlimited => None,
            Self::Mbps2 => Some(2 * 1024 * 1024),
            Self::Mbps5 => Some(5 * 1024 * 1024),
            Self::Mbps10 => Some(10 * 1024 * 1024),
        }
    }

    /// `yt-dlp -r` ve `N_m3u8DL-RE -R` için doğrulanmış hız sınırı bayrağı değeri.
    pub fn cli_rate_arg(self) -> Option<&'static str> {
        match self {
            Self::Unlimited => None,
            Self::Mbps2 => Some("2M"),
            Self::Mbps5 => Some("5M"),
            Self::Mbps10 => Some("10M"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SubtitleMode {
    #[default]
    Off,
    AutoTrEn,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppSettings {
    pub theme: ThemeMode,
    pub download_dir: String,
    pub speed_limit: SpeedLimit,
    pub subtitle_mode: SubtitleMode,
}

impl AppSettings {
    pub fn with_default_download_dir(download_dir: String) -> Self {
        Self {
            theme: ThemeMode::System,
            download_dir,
            speed_limit: SpeedLimit::Unlimited,
            subtitle_mode: SubtitleMode::Off,
        }
    }
}

/// İndirme yönlendirme kararı (iç orkestrasyon için; arayüz metinlerinde kullanılmaz).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadRoute {
    StreamManifest,
    WebMedia,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ManifestKind {
    M3u8,
    Mpd,
    Ism,
}

impl ManifestKind {
    pub fn extension(self) -> &'static str {
        match self {
            Self::M3u8 => "m3u8",
            Self::Mpd => "mpd",
            Self::Ism => "ism",
        }
    }
}

/// Tarayıcı köprüsünden veya doğrudan gelen `blob:` / inline akış manifest içeriği.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InlineManifest {
    pub content: String,
    pub kind: ManifestKind,
    pub base_url: Option<String>,
}

/// Yeni indirme kuyruğa ekleme isteği.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnqueueRequest {
    pub url: String,
    pub page_url: Option<String>,
    pub title: Option<String>,
    pub format: MediaFormat,
    pub quality: VideoQuality,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    pub base_url: Option<String>,
    pub inline_manifest: Option<InlineManifest>,
}

impl EnqueueRequest {
    pub fn simple(url: impl Into<String>, format: MediaFormat, quality: VideoQuality) -> Self {
        Self {
            url: url.into(),
            page_url: None,
            title: None,
            format,
            quality,
            headers: Vec::new(),
            base_url: None,
            inline_manifest: None,
        }
    }
}

/// Alt süreçleri yeniden başlatırken (Devam / Tekrar Dene) gereken gizli olmayan/oturum bağlamı.
/// UI'a gönderilen `DownloadJob` nesnesinden ayrı tutulur.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobExecutionContext {
    pub base_url: Option<String>,
    pub headers: Vec<(String, String)>,
    pub manifest_rel_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DownloadJob {
    pub id: String,
    pub url: String,
    pub page_url: Option<String>,
    pub title: Option<String>,
    pub thumbnail_url: Option<String>,
    pub duration_secs: Option<u64>,
    pub format: MediaFormat,
    pub quality: VideoQuality,
    pub status: DownloadStatus,
    pub progress_percent: f64,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub speed_bytes_per_sec: Option<u64>,
    pub eta_secs: Option<u64>,
    pub work_dir: String,
    pub output_path: Option<String>,
    pub error_message: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Tamamlanan indirmelerin kalıcı geçmiş kaydı (`download_history` tablosu).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadHistoryEntry {
    pub id: String,
    pub job_id: String,
    pub url: String,
    pub title: String,
    pub thumbnail_url: Option<String>,
    pub duration_secs: Option<u64>,
    pub format: MediaFormat,
    pub quality: VideoQuality,
    pub output_path: String,
    pub file_size_bytes: u64,
    pub completed_at: DateTime<Utc>,
}

/// İndirme akışından okunan anlık ilerleme güncellemesi.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProgressUpdate {
    pub job_id: String,
    pub status: DownloadStatus,
    pub progress_percent: f64,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub speed_bytes_per_sec: Option<u64>,
    pub eta_secs: Option<u64>,
}

/// `META|title|thumbnail|duration` satırından ayrıştırılan medya üstverisi.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaMeta {
    pub title: Option<String>,
    pub thumbnail_url: Option<String>,
    pub duration_secs: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolId {
    YtDlp,
    Deno,
    Nm3u8dlRe,
    Ffmpeg,
    Ffprobe,
}

impl ToolId {
    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::YtDlp => "yt-dlp",
            Self::Deno => "deno",
            Self::Nm3u8dlRe => "N_m3u8DL-RE",
            Self::Ffmpeg => "ffmpeg",
            Self::Ffprobe => "ffprobe",
        }
    }

    pub fn from_db_str(value: &str) -> Option<Self> {
        match value {
            "yt-dlp" => Some(Self::YtDlp),
            "deno" => Some(Self::Deno),
            "N_m3u8DL-RE" => Some(Self::Nm3u8dlRe),
            "ffmpeg" => Some(Self::Ffmpeg),
            "ffprobe" => Some(Self::Ffprobe),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolState {
    Missing,
    Downloading,
    Verifying,
    Ready,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolMetadata {
    pub tool_id: ToolId,
    pub version: Option<String>,
    pub sha256: Option<String>,
    pub installed_path: Option<String>,
    pub last_checked_at: Option<DateTime<Utc>>,
    pub updated_at: DateTime<Utc>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_status_roundtrip_and_active_classification() {
        let all = [
            DownloadStatus::Queued,
            DownloadStatus::Preparing,
            DownloadStatus::Downloading,
            DownloadStatus::Merging,
            DownloadStatus::Paused,
            DownloadStatus::Completed,
            DownloadStatus::Failed,
        ];
        for status in all {
            assert_eq!(
                DownloadStatus::from_db_str(status.as_db_str()),
                Some(status)
            );
        }

        assert!(DownloadStatus::Preparing.is_active());
        assert!(DownloadStatus::Downloading.is_active());
        assert!(DownloadStatus::Merging.is_active());
        assert!(!DownloadStatus::Queued.is_active());
        assert!(!DownloadStatus::Paused.is_active());
        assert!(!DownloadStatus::Completed.is_active());
        assert!(!DownloadStatus::Failed.is_active());
    }

    #[test]
    fn display_labels_match_spec() {
        assert_eq!(DownloadStatus::Queued.display_tr(), "Sırada");
        assert_eq!(DownloadStatus::Preparing.display_tr(), "Hazırlanıyor");
        assert_eq!(DownloadStatus::Downloading.display_tr(), "İndiriliyor");
        assert_eq!(DownloadStatus::Merging.display_tr(), "Birleştiriliyor");
        assert_eq!(DownloadStatus::Paused.display_tr(), "Duraklatıldı");
        assert_eq!(DownloadStatus::Completed.display_tr(), "Tamamlandı");
    }

    #[test]
    fn speed_limit_cli_args_match_verified_flags() {
        assert_eq!(SpeedLimit::Unlimited.cli_rate_arg(), None);
        assert_eq!(SpeedLimit::Mbps2.cli_rate_arg(), Some("2M"));
        assert_eq!(SpeedLimit::Mbps5.cli_rate_arg(), Some("5M"));
        assert_eq!(SpeedLimit::Mbps10.cli_rate_arg(), Some("10M"));
    }
}
