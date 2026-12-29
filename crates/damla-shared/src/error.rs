#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};

/// Kullanıcıya gösterilecek sade, teknik jargonsuz Türkçe hata kategorileri.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UserErrorCode {
    InvalidUrl,
    UnsupportedSource,
    DrmProtected,
    NetworkDisconnected,
    InsufficientDiskSpace,
    OutputVerificationFailed,
    ToolSetupFailed,
    ToolVerificationFailed,
    PermissionDenied,
    Cancelled,
    Unknown,
}

/// Teknik terim içermeyen kısa Türkçe hata metni döndürür.
pub fn user_friendly_message(code: UserErrorCode) -> &'static str {
    match code {
        UserErrorCode::InvalidUrl => "Geçerli bir bağlantı girin.",
        UserErrorCode::UnsupportedSource => "Bu bağlantıdaki medya indirilemiyor.",
        UserErrorCode::DrmProtected => "Bu içerik koruma nedeniyle indirilemiyor.",
        UserErrorCode::NetworkDisconnected => {
            "İnternet bağlantısı kesildi. Tekrar deneyebilirsiniz."
        }
        UserErrorCode::InsufficientDiskSpace => {
            "Diskte yeterli boş alan yok. Yer açıp tekrar deneyin."
        }
        UserErrorCode::OutputVerificationFailed => {
            "İndirilen dosya bozuk görünüyor. Tekrar deneyebilirsiniz."
        }
        UserErrorCode::ToolSetupFailed => {
            "Gerekli bileşenler hazırlanamadı. İnternet bağlantınızı kontrol edip tekrar deneyin."
        }
        UserErrorCode::ToolVerificationFailed => {
            "İndirilen bileşenin güvenlik doğrulaması başarısız oldu."
        }
        UserErrorCode::PermissionDenied => "Seçili indirme klasörüne yazılamıyor.",
        UserErrorCode::Cancelled => "İndirme iptal edildi.",
        UserErrorCode::Unknown => "İndirme sırasında bir sorun oluştu. Tekrar deneyebilirsiniz.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn user_error_messages_contain_no_forbidden_jargon() {
        let codes = [
            UserErrorCode::InvalidUrl,
            UserErrorCode::UnsupportedSource,
            UserErrorCode::DrmProtected,
            UserErrorCode::NetworkDisconnected,
            UserErrorCode::InsufficientDiskSpace,
            UserErrorCode::OutputVerificationFailed,
            UserErrorCode::ToolSetupFailed,
            UserErrorCode::ToolVerificationFailed,
            UserErrorCode::PermissionDenied,
            UserErrorCode::Cancelled,
            UserErrorCode::Unknown,
        ];

        for code in codes {
            let msg = user_friendly_message(code);
            assert!(!msg.trim().is_empty());
            let lower = msg.to_lowercase();
            for term in FORBIDDEN_JARGON {
                assert!(
                    !lower.contains(&term.to_lowercase()),
                    "Hata mesajı yasaklı terim içeriyor: {term} -> {msg}"
                );
            }
        }
    }
}
