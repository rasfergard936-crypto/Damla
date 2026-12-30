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
    AccessBlocked,
    InsufficientDiskSpace,
    OutputVerificationFailed,
    ToolSetupFailed,
    ToolVerificationFailed,
    PermissionDenied,
    Cancelled,
    Unknown,
}

/// Alt süreç hata çıktısının iç sınıflandırma sonucu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EngineErrorClassification {
    pub code: UserErrorCode,
    pub is_drm: bool,
    pub is_waf_or_403: bool,
    pub is_network: bool,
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
        UserErrorCode::AccessBlocked => {
            "Site erişimi geçici olarak engellendi. Biraz sonra tekrar deneyebilirsiniz."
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

/// Ham alt süreç hata çıktısını (yalnızca iç karar ve Türkçe kullanıcı mesajı için) sınıflandırır.
pub fn classify_engine_error(raw_output: &str) -> EngineErrorClassification {
    let lower = raw_output.to_ascii_lowercase();

    let is_drm = contains_any(
        &lower,
        &[
            "drm",
            "widevine",
            "playready",
            "fairplay",
            "sample_aes",
            "sample-aes",
            "cenc",
            "content protection",
            "decryption key",
            "key is required",
            "mp4decrypt",
            "protected stream",
            "encrypted stream",
        ],
    );
    if is_drm {
        return EngineErrorClassification {
            code: UserErrorCode::DrmProtected,
            is_drm: true,
            is_waf_or_403: false,
            is_network: false,
        };
    }

    let is_waf_or_403 = contains_any(
        &lower,
        &[
            "http error 403",
            "403 forbidden",
            "status code 403",
            "status: 403",
            "http 403",
            "cloudflare",
            "just a moment",
            "attention required",
            "ddos-guard",
            "bot detection",
            "verify you are human",
            "confirm you're not a bot",
            "confirm you\u{2019}re not a bot",
            "waf",
            "impersonat",
            "unable to extract webpage: http error 403",
        ],
    );
    if is_waf_or_403 {
        return EngineErrorClassification {
            code: UserErrorCode::AccessBlocked,
            is_drm: false,
            is_waf_or_403: true,
            is_network: false,
        };
    }

    if contains_any(
        &lower,
        &[
            "no space left on device",
            "not enough space",
            "disk full",
            "insufficient disk space",
            "enospc",
        ],
    ) {
        return EngineErrorClassification {
            code: UserErrorCode::InsufficientDiskSpace,
            is_drm: false,
            is_waf_or_403: false,
            is_network: false,
        };
    }

    if contains_any(
        &lower,
        &[
            "permission denied",
            "access is denied",
            "read-only file system",
            "eacces",
            "eperm",
        ],
    ) {
        return EngineErrorClassification {
            code: UserErrorCode::PermissionDenied,
            is_drm: false,
            is_waf_or_403: false,
            is_network: false,
        };
    }

    let is_network = contains_any(
        &lower,
        &[
            "timed out",
            "timeout",
            "connection reset",
            "connection refused",
            "connection aborted",
            "failed to establish a new connection",
            "temporary failure in name resolution",
            "name or service not known",
            "nodename nor servname",
            "getaddrinfo failed",
            "failed to resolve",
            "network is unreachable",
            "no route to host",
            "broken pipe",
            "eof occurred in violation of protocol",
            "ssl:",
            "tls handshake",
            "socket error",
        ],
    );
    if is_network {
        return EngineErrorClassification {
            code: UserErrorCode::NetworkDisconnected,
            is_drm: false,
            is_waf_or_403: false,
            is_network: true,
        };
    }

    if contains_any(
        &lower,
        &[
            "unsupported url",
            "video unavailable",
            "private video",
            "members-only",
            "this video has been removed",
            "http error 404",
            "404 not found",
            "410 gone",
            "geo-restricted",
            "not available in your country",
            "no video formats found",
            "requested format is not available",
        ],
    ) {
        return EngineErrorClassification {
            code: UserErrorCode::UnsupportedSource,
            is_drm: false,
            is_waf_or_403: false,
            is_network: false,
        };
    }

    if lower.contains("unable to download webpage") {
        return EngineErrorClassification {
            code: UserErrorCode::NetworkDisconnected,
            is_drm: false,
            is_waf_or_403: false,
            is_network: true,
        };
    }

    EngineErrorClassification {
        code: UserErrorCode::Unknown,
        is_drm: false,
        is_waf_or_403: false,
        is_network: false,
    }
}

fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| haystack.contains(needle))
}

const SENSITIVE_HEADER_NAMES: &[&str] = &[
    "cookie",
    "set-cookie",
    "authorization",
    "proxy-authorization",
    "x-api-key",
    "x-auth-token",
    "x-access-token",
    "api-key",
    "apikey",
    "token",
];

pub fn is_sensitive_header_name(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    SENSITIVE_HEADER_NAMES
        .iter()
        .any(|&s| lower == s || lower.contains("token") || lower.contains("secret"))
}

/// `Name: Value` biçimindeki HTTP başlığında hassas değerleri `[MASKED]` ile gizler.
pub fn mask_header_pair(raw: &str) -> String {
    if let Some((name, _val)) = raw.split_once(':')
        && is_sensitive_header_name(name)
    {
        return format!("{}: [MASKED]", name.trim());
    }
    raw.to_owned()
}

/// `app.log` kaydı öncesinde komut satırındaki gizli HTTP başlıklarını ve anahtarları maskeler.
pub fn sanitize_command_for_log(program: &str, args: &[String]) -> String {
    let mut out = Vec::with_capacity(args.len() + 1);
    out.push(program.to_owned());

    let mut mask_next_header = false;
    let mut mask_next_secret = false;

    for arg in args {
        if mask_next_secret {
            out.push("[MASKED]".to_owned());
            mask_next_secret = false;
            continue;
        }
        if mask_next_header {
            out.push(mask_header_pair(arg));
            mask_next_header = false;
            continue;
        }

        match arg.as_str() {
            "-H" | "--header" | "--add-headers" => {
                out.push(arg.clone());
                mask_next_header = true;
            }
            "--key" | "--custom-hls-key" | "--custom-hls-iv" => {
                out.push(arg.clone());
                mask_next_secret = true;
            }
            _ => {
                if let Some(rest) = arg.strip_prefix("--add-headers=") {
                    out.push(format!("--add-headers={}", mask_header_pair(rest)));
                } else if let Some(rest) = arg.strip_prefix("--header=") {
                    out.push(format!("--header={}", mask_header_pair(rest)));
                } else {
                    out.push(mask_url_credentials(arg));
                }
            }
        }
    }

    out.join(" ")
}

/// `app.log` satırlarında geçebilecek hassas başlık değerlerini maskeler.
pub fn sanitize_log_text(input: &str) -> String {
    let mut lines = Vec::new();
    for line in input.lines() {
        let lower = line.to_ascii_lowercase();
        let has_sensitive = SENSITIVE_HEADER_NAMES.iter().any(|h| {
            let pattern = format!("{h}:");
            lower.contains(&pattern)
        });
        if has_sensitive {
            lines.push(mask_inline_sensitive_headers(line));
        } else {
            lines.push(mask_url_credentials(line));
        }
    }
    lines.join("\n")
}

fn mask_inline_sensitive_headers(line: &str) -> String {
    let lower = line.to_ascii_lowercase();
    for header in SENSITIVE_HEADER_NAMES {
        let needle = format!("{header}:");
        let mut search_from = 0;
        while let Some(rel_pos) = lower[search_from..].find(&needle) {
            let pos = search_from + rel_pos;
            let after = &line[pos + needle.len()..];
            if after.trim_start().starts_with("[MASKED]") {
                search_from = pos + needle.len();
                continue;
            }
            let prefix = &line[..pos + needle.len()];
            return format!("{prefix} [MASKED]");
        }
    }
    line.to_owned()
}

fn mask_url_credentials(text: &str) -> String {
    // `https://user:pass@host/...` -> `https://[MASKED]@host/...`
    if let Some(scheme_idx) = text.find("://") {
        let after_scheme = &text[scheme_idx + 3..];
        let authority_end = after_scheme
            .find(['/', '?', '#', ' '])
            .unwrap_or(after_scheme.len());
        let authority = &after_scheme[..authority_end];
        if let Some(at_idx) = authority.rfind('@') {
            let mut masked = String::with_capacity(text.len());
            masked.push_str(&text[..scheme_idx + 3]);
            masked.push_str("[MASKED]@");
            masked.push_str(&after_scheme[at_idx + 1..]);
            return masked;
        }
    }
    text.to_owned()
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
            UserErrorCode::AccessBlocked,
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

    #[test]
    fn engine_error_classifier_identifies_drm_403_network_disk_and_unsupported() {
        let drm = classify_engine_error("ERROR: This video is DRM protected (Widevine CENC)");
        assert_eq!(drm.code, UserErrorCode::DrmProtected);
        assert!(drm.is_drm);
        assert!(!drm.is_waf_or_403);

        let waf = classify_engine_error(
            "ERROR: unable to download webpage: HTTP Error 403: Forbidden (Cloudflare)",
        );
        assert_eq!(waf.code, UserErrorCode::AccessBlocked);
        assert!(waf.is_waf_or_403);
        assert!(!waf.is_drm);

        let net = classify_engine_error("Connection reset by peer (timed out)");
        assert_eq!(net.code, UserErrorCode::NetworkDisconnected);
        assert!(net.is_network);

        let disk = classify_engine_error("OSError: [Errno 28] No space left on device");
        assert_eq!(disk.code, UserErrorCode::InsufficientDiskSpace);

        let unsup = classify_engine_error("ERROR: Unsupported URL: https://example.com/nope");
        assert_eq!(unsup.code, UserErrorCode::UnsupportedSource);

        let http_404 = classify_engine_error(
            "ERROR: [generic] does-not-exist-404: Unable to download webpage: HTTP Error 404: Not Found",
        );
        assert_eq!(http_404.code, UserErrorCode::UnsupportedSource);
        assert!(!http_404.is_network);

        let dns_err = classify_engine_error(
            "ERROR: [generic] video: Unable to download webpage: Failed to resolve 'nonexistent.invalid'",
        );
        assert_eq!(dns_err.code, UserErrorCode::NetworkDisconnected);
        assert!(dns_err.is_network);
    }

    #[test]
    fn command_and_log_sanitization_masks_secret_headers_and_credentials() {
        let args = vec![
            "-H".to_owned(),
            "Cookie: session=supersecret123".to_owned(),
            "-H".to_owned(),
            "Referer: https://example.com/watch".to_owned(),
            "--add-headers".to_owned(),
            "Authorization: Bearer topsecret".to_owned(),
            "https://alice:pw123@media.example.com/video.m3u8".to_owned(),
        ];
        let logged = sanitize_command_for_log("N_m3u8DL-RE", &args);
        assert!(!logged.contains("supersecret123"));
        assert!(!logged.contains("topsecret"));
        assert!(!logged.contains("pw123"));
        assert!(logged.contains("Cookie: [MASKED]"));
        assert!(logged.contains("Authorization: [MASKED]"));
        assert!(logged.contains("Referer: https://example.com/watch"));

        let text = sanitize_log_text("DEBUG Cookie: secret=abc\nINFO ok");
        assert!(!text.contains("secret=abc"));
        assert!(text.contains("Cookie: [MASKED]"));
    }
}
