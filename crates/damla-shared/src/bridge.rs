#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize};
use thiserror::Error;

use crate::models::{EnqueueRequest, InlineManifest, MediaFormat, VideoQuality};

/// Tarayıcı Native Messaging host adı (manifest dosya adı ve Windows kayıt anahtarı ile birebir aynı).
pub const NATIVE_HOST_NAME: &str = "com.damla.bridge";

/// Native Messaging manifest açıklaması.
pub const NATIVE_HOST_DESCRIPTION: &str = "Damla Masaüstü İndirici Köprüsü";

/// Chrome Native Messaging protokolü Host → Eklenti azami yanıt boyutu (kesin 1 MiB).
pub const MAX_HOST_RESPONSE_BYTES: usize = 1_048_576;

/// Eklenti → Host gelen çerçeve için OOM koruma üst sınırı (16 MiB — büyük inline manifest'ler için yeterli).
pub const MAX_CLIENT_MESSAGE_BYTES: usize = 16 * 1024 * 1024;

/// Masaüstü uygulamasını uyandırmak ve `bridge_inbox` kuyruğunu işlemek için kullanılan CLI bayrağı.
pub const BRIDGE_WAKEUP_ARG: &str = "--bridge-wakeup";

/// Standart `BridgeResponse::Error` hata kodları.
pub const BRIDGE_ERR_INVALID_JSON: &str = "invalid_json";
pub const BRIDGE_ERR_INVALID_REQUEST: &str = "invalid_request";
pub const BRIDGE_ERR_MESSAGE_TOO_LARGE: &str = "message_too_large";
pub const BRIDGE_ERR_RESPONSE_TOO_LARGE: &str = "response_too_large";
pub const BRIDGE_ERR_DB_ERROR: &str = "db_error";
pub const BRIDGE_ERR_INTERNAL: &str = "internal_error";

/// Eklentiden `damla-bridge` sürecine gönderilen Native Messaging istekleri.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BridgeRequest {
    Ping,
    Status,
    Enqueue(BridgeDownloadPayload),
}

/// Eklentiden `bridge_inbox` üzerinden masaüstü orkestratörüne aktarılan medya isteği.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BridgeDownloadPayload {
    pub url: String,
    #[serde(default)]
    pub page_url: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default = "default_bridge_format")]
    pub format: MediaFormat,
    #[serde(default = "default_bridge_quality")]
    pub quality: VideoQuality,
    #[serde(default, deserialize_with = "deserialize_headers")]
    pub headers: Vec<(String, String)>,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub inline_manifest: Option<InlineManifest>,
}

fn default_bridge_format() -> MediaFormat {
    MediaFormat::VideoMp4
}

fn default_bridge_quality() -> VideoQuality {
    VideoQuality::Best
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawHeaders {
    Pairs(Vec<(String, String)>),
    Map(BTreeMap<String, String>),
}

fn deserialize_headers<'de, D>(deserializer: D) -> Result<Vec<(String, String)>, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = Option::<RawHeaders>::deserialize(deserializer)?;
    Ok(match raw {
        None => Vec::new(),
        Some(RawHeaders::Pairs(pairs)) => pairs,
        Some(RawHeaders::Map(map)) => map.into_iter().collect(),
    })
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum BridgeValidationError {
    #[error("Geçerli bir bağlantı gerekli.")]
    InvalidUrl,
    #[error("Geçersiz sayfa adresi.")]
    InvalidPageUrl,
    #[error("Geçersiz temel adres.")]
    InvalidBaseUrl,
    #[error("Akış içeriği boş olamaz.")]
    EmptyInlineManifest,
    #[error("Geçersiz istek başlığı.")]
    InvalidHeader,
}

impl BridgeDownloadPayload {
    pub fn simple(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            page_url: None,
            title: None,
            format: MediaFormat::VideoMp4,
            quality: VideoQuality::Best,
            headers: Vec::new(),
            base_url: None,
            inline_manifest: None,
        }
    }

    /// Alanlardaki fazla boşlukları temizler ve boş opsiyonel alanları `None` yapar.
    pub fn normalized(mut self) -> Self {
        self.url = self.url.trim().to_owned();
        self.page_url = clean_optional(self.page_url);
        self.title = clean_optional(self.title);
        self.base_url = clean_optional(self.base_url);
        if let Some(inline) = &mut self.inline_manifest {
            inline.base_url = clean_optional(inline.base_url.take());
        }
        self.headers = self
            .headers
            .into_iter()
            .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
            .collect();
        self
    }

    /// Köprü isteğinin güvenli şema ve başlık kurallarına uyduğunu doğrular.
    pub fn validate(&self) -> Result<(), BridgeValidationError> {
        let trimmed_url = self.url.trim();

        if let Some(inline) = &self.inline_manifest {
            if inline.content.trim().is_empty() {
                return Err(BridgeValidationError::EmptyInlineManifest);
            }
            if !trimmed_url.is_empty() && !is_allowed_media_url(trimmed_url) {
                return Err(BridgeValidationError::InvalidUrl);
            }
            if let Some(inline_base) = inline
                .base_url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                && !is_http_or_https_url(inline_base)
            {
                return Err(BridgeValidationError::InvalidBaseUrl);
            }
        } else if !is_allowed_media_url(trimmed_url) {
            return Err(BridgeValidationError::InvalidUrl);
        }

        if let Some(page) = self
            .page_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && !is_http_or_https_url(page)
        {
            return Err(BridgeValidationError::InvalidPageUrl);
        }

        if let Some(base) = self
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && !is_http_or_https_url(base)
        {
            return Err(BridgeValidationError::InvalidBaseUrl);
        }

        for (name, value) in &self.headers {
            let trimmed_name = name.trim();
            if trimmed_name.is_empty()
                || trimmed_name.contains(['\r', '\n', ':', '\0'])
                || value.contains(['\r', '\n', '\0'])
            {
                return Err(BridgeValidationError::InvalidHeader);
            }
        }

        Ok(())
    }

    pub fn into_enqueue_request(self) -> EnqueueRequest {
        let normalized = self.normalized();
        let effective_url = if normalized.url.is_empty() {
            normalized
                .base_url
                .clone()
                .or_else(|| {
                    normalized
                        .inline_manifest
                        .as_ref()
                        .and_then(|m| m.base_url.clone())
                })
                .or_else(|| normalized.page_url.clone())
                .unwrap_or_else(|| "blob:inline".to_owned())
        } else {
            normalized.url
        };

        EnqueueRequest {
            url: effective_url,
            page_url: normalized.page_url,
            title: normalized.title,
            format: normalized.format,
            quality: normalized.quality,
            headers: normalized.headers,
            base_url: normalized.base_url,
            inline_manifest: normalized.inline_manifest,
        }
    }
}

impl From<BridgeDownloadPayload> for EnqueueRequest {
    fn from(payload: BridgeDownloadPayload) -> Self {
        payload.into_enqueue_request()
    }
}

/// `damla-bridge` sürecinden eklentiye dönen Native Messaging yanıtları.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BridgeResponse {
    Pong {
        version: String,
    },
    Status {
        version: String,
        pending_inbox_count: usize,
    },
    Queued {
        inbox_id: String,
        app_launched: bool,
    },
    Error {
        code: String,
        message: String,
    },
}

impl BridgeResponse {
    pub fn error(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::Error {
            code: code.into(),
            message: message.into(),
        }
    }

    pub fn invalid_json() -> Self {
        Self::error(
            BRIDGE_ERR_INVALID_JSON,
            "Geçersiz veya uyumsuz istek biçimi.",
        )
    }

    pub fn message_too_large() -> Self {
        Self::error(BRIDGE_ERR_MESSAGE_TOO_LARGE, "İstek boyutu sınırı aşıldı.")
    }

    pub fn response_too_large() -> Self {
        Self::error(BRIDGE_ERR_RESPONSE_TOO_LARGE, "Yanıt boyutu sınırı aşıldı.")
    }
}

/// SQLite `bridge_inbox` tablosundaki kayıt durumu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BridgeInboxStatus {
    Pending,
    Processing,
    Processed,
    Failed,
}

impl BridgeInboxStatus {
    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Processing => "processing",
            Self::Processed => "processed",
            Self::Failed => "failed",
        }
    }

    pub fn from_db_str(value: &str) -> Option<Self> {
        match value {
            "pending" => Some(Self::Pending),
            "processing" => Some(Self::Processing),
            "processed" => Some(Self::Processed),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }
}

/// SQLite `bridge_inbox` satır modeli.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BridgeInboxItem {
    pub id: String,
    pub url: String,
    pub page_url: Option<String>,
    pub title: Option<String>,
    pub format: MediaFormat,
    pub quality: VideoQuality,
    pub headers: Vec<(String, String)>,
    pub base_url: Option<String>,
    pub inline_manifest: Option<InlineManifest>,
    pub status: BridgeInboxStatus,
    pub job_id: Option<String>,
    pub error_message: Option<String>,
    pub created_at: DateTime<Utc>,
    pub processed_at: Option<DateTime<Utc>>,
}

impl BridgeInboxItem {
    pub fn into_enqueue_request(self) -> EnqueueRequest {
        BridgeDownloadPayload {
            url: self.url,
            page_url: self.page_url,
            title: self.title,
            format: self.format,
            quality: self.quality,
            headers: self.headers,
            base_url: self.base_url,
            inline_manifest: self.inline_manifest,
        }
        .into_enqueue_request()
    }
}

/// `damla-app` ve `damla-bridge` arasında ortak kullanılan platform veri dizini çözümleyici.
///
/// - Linux: `$XDG_DATA_HOME/damla` (varsayılan `~/.local/share/damla`)
/// - Windows: `%LOCALAPPDATA%\Damla`
pub fn resolve_default_data_dir() -> Option<PathBuf> {
    let home_dir = dirs::home_dir();

    #[cfg(windows)]
    {
        let local_app_data = std::env::var_os("LOCALAPPDATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(dirs::data_local_dir);
        resolve_data_dir_for_windows(local_app_data, home_dir)
    }

    #[cfg(not(windows))]
    {
        let xdg_data_home = std::env::var_os("XDG_DATA_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        resolve_data_dir_for_unix(xdg_data_home, home_dir)
    }
}

/// Ortak SQLite veritabanı yolunu (`<data_dir>/damla.db`) çözümler.
pub fn resolve_default_db_path() -> Option<PathBuf> {
    resolve_default_data_dir().map(|dir| dir.join("damla.db"))
}

pub fn resolve_data_dir_for_unix(
    xdg_data_home: Option<PathBuf>,
    home_dir: Option<PathBuf>,
) -> Option<PathBuf> {
    match xdg_data_home {
        Some(xdg) if !xdg.as_os_str().is_empty() && is_unix_absolute(&xdg) => {
            Some(xdg.join("damla"))
        }
        _ => home_dir.map(|h| h.join(".local").join("share").join("damla")),
    }
}

pub fn resolve_data_dir_for_windows(
    local_app_data: Option<PathBuf>,
    home_dir: Option<PathBuf>,
) -> Option<PathBuf> {
    match local_app_data {
        Some(local) if !local.as_os_str().is_empty() => Some(local.join("Damla")),
        _ => home_dir.map(|h| h.join("AppData").join("Local").join("Damla")),
    }
}

fn is_unix_absolute(path: &Path) -> bool {
    #[cfg(unix)]
    {
        path.is_absolute()
    }
    #[cfg(not(unix))]
    {
        path.to_string_lossy().starts_with('/')
    }
}

fn clean_optional(value: Option<String>) -> Option<String> {
    value.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

fn is_http_or_https_url(raw: &str) -> bool {
    if raw.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    let lower = raw.to_ascii_lowercase();
    let rest = if let Some(r) = lower.strip_prefix("https://") {
        r
    } else if let Some(r) = lower.strip_prefix("http://") {
        r
    } else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    !host.is_empty()
}

fn is_blob_url(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    lower.starts_with("blob:")
        && raw.len() > "blob:".len()
        && !raw.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn is_allowed_media_url(raw: &str) -> bool {
    is_http_or_https_url(raw) || is_blob_url(raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::ManifestKind;

    #[test]
    fn bridge_request_accepts_pair_and_map_headers_and_quality_aliases() {
        let json_pairs = r#"{
            "type": "enqueue",
            "url": "https://cdn.example.com/stream.m3u8",
            "page_url": "https://site.example.com/watch",
            "title": "Örnek",
            "format": "video_mp4",
            "quality": "1080p",
            "headers": [["Referer", "https://site.example.com/"], ["User-Agent", "TestUA"]]
        }"#;
        let parsed: BridgeRequest = serde_json::from_str(json_pairs).expect("pairs parse");
        let BridgeRequest::Enqueue(payload) = parsed else {
            panic!("Enqueue bekleniyordu");
        };
        assert_eq!(payload.quality, VideoQuality::P1080);
        assert_eq!(payload.headers.len(), 2);
        assert!(payload.validate().is_ok());

        let json_map = r##"{
            "type": "enqueue",
            "url": "blob:https://site.example.com/550e8400",
            "page_url": "https://site.example.com/watch",
            "headers": {"Origin": "https://site.example.com", "Referer": "https://site.example.com/"},
            "inline_manifest": {
                "content": "#EXTM3U\n#EXTINF:4.0,\nseg1.ts\n",
                "kind": "m3u8",
                "base_url": "https://cdn.example.com/live/"
            }
        }"##;
        let parsed_map: BridgeRequest = serde_json::from_str(json_map).expect("map parse");
        let BridgeRequest::Enqueue(map_payload) = parsed_map else {
            panic!("Enqueue bekleniyordu");
        };
        assert_eq!(map_payload.format, MediaFormat::VideoMp4);
        assert_eq!(map_payload.quality, VideoQuality::Best);
        assert_eq!(map_payload.headers.len(), 2);
        assert!(map_payload.validate().is_ok());
        let req = map_payload.into_enqueue_request();
        assert_eq!(
            req.inline_manifest.as_ref().map(|m| m.kind),
            Some(ManifestKind::M3u8)
        );
    }

    #[test]
    fn bridge_payload_validation_rejects_unsafe_urls_and_crlf_headers() {
        let mut bad_url = BridgeDownloadPayload::simple("file:///etc/passwd");
        assert_eq!(bad_url.validate(), Err(BridgeValidationError::InvalidUrl));

        bad_url.url = "javascript:alert(1)".to_owned();
        assert_eq!(bad_url.validate(), Err(BridgeValidationError::InvalidUrl));

        bad_url.url = "https://cdn.example.com/v.mp4\r\n--evil".to_owned();
        assert_eq!(bad_url.validate(), Err(BridgeValidationError::InvalidUrl));

        bad_url.url = "blob:https://example.com/1\0".to_owned();
        assert_eq!(bad_url.validate(), Err(BridgeValidationError::InvalidUrl));

        let mut bad_page = BridgeDownloadPayload::simple("https://cdn.example.com/v.mp4");
        bad_page.page_url = Some("file:///tmp/page.html".to_owned());
        assert_eq!(
            bad_page.validate(),
            Err(BridgeValidationError::InvalidPageUrl)
        );

        let mut bad_header = BridgeDownloadPayload::simple("https://cdn.example.com/v.mp4");
        bad_header.headers = vec![(
            "Referer".to_owned(),
            "https://a.com\r\nX-Injected: 1".to_owned(),
        )];
        assert_eq!(
            bad_header.validate(),
            Err(BridgeValidationError::InvalidHeader)
        );

        let mut empty_manifest = BridgeDownloadPayload::simple("blob:https://example.com/1");
        empty_manifest.inline_manifest = Some(InlineManifest {
            content: "   ".to_owned(),
            kind: ManifestKind::M3u8,
            base_url: None,
        });
        assert_eq!(
            empty_manifest.validate(),
            Err(BridgeValidationError::EmptyInlineManifest)
        );
    }

    #[test]
    fn bridge_error_responses_contain_no_forbidden_jargon() {
        const FORBIDDEN_JARGON: &[&str] = &[
            "HLS",
            "DASH",
            "MKV",
            "M3U8",
            "MPD",
            "FFmpeg",
            "yt-dlp",
            "Deno",
            "N_m3u8DL-RE",
            "Muxing",
            "Sidecar",
            "HTTP 206",
            "stderr",
            "exit code",
            "RPS",
        ];

        let responses = [
            BridgeResponse::invalid_json(),
            BridgeResponse::message_too_large(),
            BridgeResponse::response_too_large(),
        ];

        for resp in responses {
            if let BridgeResponse::Error { message, .. } = resp {
                let lower = message.to_lowercase();
                for term in FORBIDDEN_JARGON {
                    assert!(
                        !lower.contains(&term.to_lowercase()),
                        "Yanıt mesajı yasaklı terim içeriyor: {term} -> {message}"
                    );
                }
            }
        }
    }

    #[test]
    fn shared_data_dir_resolvers_match_spec_on_unix_and_windows() {
        assert_eq!(
            resolve_data_dir_for_unix(
                Some(PathBuf::from("/custom/xdg")),
                Some(PathBuf::from("/home/alice")),
            ),
            Some(PathBuf::from("/custom/xdg/damla"))
        );
        assert_eq!(
            resolve_data_dir_for_unix(
                Some(PathBuf::from("relative/xdg")),
                Some(PathBuf::from("/home/alice")),
            ),
            Some(PathBuf::from("/home/alice/.local/share/damla"))
        );
        assert_eq!(
            resolve_data_dir_for_windows(
                Some(PathBuf::from(r"C:\Users\Alice\AppData\Local")),
                Some(PathBuf::from(r"C:\Users\Alice")),
            ),
            Some(PathBuf::from(r"C:\Users\Alice\AppData\Local").join("Damla"))
        );
    }
}
