#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};

use damla_bridge::{
    RegistrationStatus, record_persistent_app_binary, register_for_binary_with_persistent_dir,
    registration_status,
};
use serde::{Deserialize, Serialize};

use crate::paths::AppPaths;

/// Testler ve özel kurulumlar için `damla-bridge` yolu geçersiz kılması.
pub const ENV_BRIDGE_BINARY: &str = "DAMLA_BRIDGE_BIN";

/// Ayarlar → Tarayıcı Eklentisi ekranı için sade bağlantı özeti (sıfır teknik jargon).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserExtensionStatus {
    pub connected: bool,
    pub extension_id: Option<String>,
    pub bridge_available: bool,
    pub browsers_registered: usize,
    pub message: String,
}

/// 32 karakterli Chrome/Edge/Chromium/Brave eklenti kimliğini temizler ve doğrular.
///
/// Hem ham 32 harfli kimliği (`abcdefghijklmnopabcdefghijklmnop`) hem de tam köken biçimini
/// (`chrome-extension://abcdefghijklmnopabcdefghijklmnop/`) kabul eder.
pub fn validate_extension_id(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Lütfen 32 karakterli eklenti kimliğini girin.".to_owned());
    }

    let lower = trimmed.to_ascii_lowercase();
    let stripped = lower
        .strip_prefix("chrome-extension://")
        .unwrap_or(&lower)
        .trim_end_matches('/');

    if stripped.len() != 32 || !stripped.bytes().all(|b| matches!(b, b'a'..=b'p')) {
        return Err("Eklenti kimliği 32 küçük harften (a-p) oluşmalıdır.".to_owned());
    }

    Ok(stripped.to_owned())
}

/// `damla-app` konumuna göre kurulu `damla-bridge` ikilisini çözümler.
pub fn discover_bridge_binary(app_exe: Option<&Path>, bin_dir: &Path) -> Option<PathBuf> {
    if let Some(raw) = std::env::var_os(ENV_BRIDGE_BINARY)
        && !raw.is_empty()
    {
        let candidate = PathBuf::from(raw);
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    discover_bridge_binary_from_paths(app_exe, bin_dir)
}

pub fn discover_bridge_binary_from_paths(
    app_exe: Option<&Path>,
    bin_dir: &Path,
) -> Option<PathBuf> {
    #[cfg(windows)]
    const BRIDGE_NAMES: &[&str] = &[
        "damla-bridge.exe",
        "damla-bridge-x86_64-pc-windows-msvc.exe",
    ];
    #[cfg(not(windows))]
    const BRIDGE_NAMES: &[&str] = &["damla-bridge", "damla-bridge-x86_64-unknown-linux-gnu"];

    if let Some(parent) = app_exe.and_then(Path::parent) {
        for name in BRIDGE_NAMES {
            let candidate = parent.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    for name in BRIDGE_NAMES {
        let candidate = bin_dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    #[cfg(unix)]
    {
        for candidate in [
            PathBuf::from("/usr/bin/damla-bridge"),
            PathBuf::from("/usr/local/bin/damla-bridge"),
        ] {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    find_in_path(BRIDGE_NAMES)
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

/// Mevcut çalışan Damla uygulamasının kalıcı yürütülebilir yolunu (`APPIMAGE` varsa onu,
/// yoksa geçici olmayan `current_exe()` yolunu) kaydeder.
pub fn persist_app_launcher_path(paths: &AppPaths) {
    let candidate = std::env::var_os("APPIMAGE")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::current_exe().ok());

    if let Some(app_bin) = candidate {
        let _ = record_persistent_app_binary(&paths.data_dir, &app_bin);
    }
}

/// Tarayıcı eklentisi bağlantı durumunu denetler (bloklayıcı dosya/kayıt erişimi yaptığı için
/// yalnızca `tokio::task::spawn_blocking` içinde çağrılmalıdır).
pub fn inspect_browser_extension_status(paths: &AppPaths) -> BrowserExtensionStatus {
    let status = registration_status();
    let current_exe = std::env::current_exe().ok();
    let bridge_available = discover_bridge_binary(current_exe.as_deref(), &paths.bin_dir).is_some();
    summarize_registration_status(&status, bridge_available)
}

/// Tarayıcı eklentisi köprüsünü kullanıcıdan hiçbir kod istemeden mevcut tüm tarayıcılara
/// otomatik olarak kaydeder veya onarır.
///
/// Linux AppImage içinden çalışılıyorsa (`damla-bridge` `/tmp/.mount_...` altındaysa) önce
/// kalıcı `<data_dir>/bin/damla-bridge` (`~/.local/share/damla/bin/damla-bridge`) yoluna
/// `0o755` izinle atomik olarak kopyalar ve tarayıcı yapılandırmasına o kalıcı yolu yazar.
pub fn ensure_browser_extension_registered(
    paths: &AppPaths,
) -> Result<BrowserExtensionStatus, String> {
    register_browser_extension(paths, None)
}

/// Tarayıcı bağlantısını kurar veya onarır. `raw_extension_id` boş/`None` ise sabit eklenti
/// kimliğiyle doğrudan otomatik bağlanır.
pub fn register_browser_extension(
    paths: &AppPaths,
    raw_extension_id: Option<&str>,
) -> Result<BrowserExtensionStatus, String> {
    let extension_id = match raw_extension_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(validate_extension_id(raw)?),
        None => None,
    };

    let current_exe = std::env::current_exe().ok();
    let Some(bridge_bin) = discover_bridge_binary(current_exe.as_deref(), &paths.bin_dir) else {
        return Err("Bağlantı bileşeni bulunamadı. Uygulamayı yeniden kurmayı deneyin.".to_owned());
    };

    persist_app_launcher_path(paths);

    register_for_binary_with_persistent_dir(&bridge_bin, &paths.bin_dir, extension_id.as_deref())
        .map_err(|_| {
        "Tarayıcı bağlantısı kaydedilemedi. Lütfen izinleri kontrol edip tekrar deneyin.".to_owned()
    })?;

    let status = registration_status();
    let mut summary = summarize_registration_status(&status, true);
    if summary.connected {
        summary.message = if summary.browsers_registered > 1 {
            format!(
                "Tarayıcı eklentisi bağlandı ({} tarayıcı).",
                summary.browsers_registered
            )
        } else {
            "Tarayıcı eklentisi bağlandı.".to_owned()
        };
    }
    Ok(summary)
}

fn summarize_registration_status(
    status: &RegistrationStatus,
    bridge_available: bool,
) -> BrowserExtensionStatus {
    let browsers_registered = status.browsers.iter().filter(|b| b.registered).count();
    let extension_id = status
        .browsers
        .iter()
        .find(|b| b.registered)
        .or_else(|| {
            status
                .browsers
                .iter()
                .find(|b| !b.allowed_origins.is_empty())
        })
        .and_then(|b| b.allowed_origins.first())
        .and_then(|origin| extract_extension_id_from_origin(origin));

    let message = if status.registered {
        if browsers_registered > 1 {
            format!("Bağlı ({browsers_registered} tarayıcı)")
        } else {
            "Bağlı".to_owned()
        }
    } else if !bridge_available {
        "Bağlantı bileşeni eksik".to_owned()
    } else {
        "Bağlı değil".to_owned()
    };

    BrowserExtensionStatus {
        connected: status.registered,
        extension_id,
        bridge_available,
        browsers_registered,
        message,
    }
}

fn extract_extension_id_from_origin(origin: &str) -> Option<String> {
    origin
        .strip_prefix("chrome-extension://")
        .and_then(|rest| rest.strip_suffix('/'))
        .map(str::to_owned)
        .filter(|id| !id.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_and_normalizes_32_char_extension_ids() {
        assert_eq!(
            validate_extension_id("ABCDEFGHIJKLMNOPABCDEFGHIJKLMNOP").unwrap(),
            "abcdefghijklmnopabcdefghijklmnop"
        );
        assert_eq!(
            validate_extension_id("  chrome-extension://abcdefghijklmnopabcdefghijklmnop/  ")
                .unwrap(),
            "abcdefghijklmnopabcdefghijklmnop"
        );

        assert!(validate_extension_id("").is_err());
        assert!(validate_extension_id("abc").is_err());
        assert!(validate_extension_id("zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz").is_err());
        assert!(validate_extension_id("abcdefghijklmnopabcdefghijklmnopq").is_err());
    }

    #[test]
    fn bridge_discovery_prefers_sibling_then_persistent_bin_dir() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let app_dir = tmp.path().join("app");
        let bin_dir = tmp.path().join("data-bin");
        std::fs::create_dir_all(&app_dir).unwrap();
        std::fs::create_dir_all(&bin_dir).unwrap();

        let fake_app = app_dir.join("damla-app");
        std::fs::write(&fake_app, b"app").unwrap();

        #[cfg(windows)]
        let bridge_name = "damla-bridge.exe";
        #[cfg(not(windows))]
        let bridge_name = "damla-bridge";

        let persistent_bridge = bin_dir.join(bridge_name);
        std::fs::write(&persistent_bridge, b"persistent").unwrap();

        assert_eq!(
            discover_bridge_binary_from_paths(Some(&fake_app), &bin_dir),
            Some(persistent_bridge.clone())
        );

        let sibling_bridge = app_dir.join(bridge_name);
        std::fs::write(&sibling_bridge, b"sibling").unwrap();
        assert_eq!(
            discover_bridge_binary_from_paths(Some(&fake_app), &bin_dir),
            Some(sibling_bridge)
        );
    }

    #[test]
    fn browser_extension_status_messages_contain_no_forbidden_jargon() {
        const FORBIDDEN: &[&str] = &[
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

        let err_messages = [
            validate_extension_id("").unwrap_err(),
            validate_extension_id("bad").unwrap_err(),
        ];
        for msg in err_messages {
            let lower = msg.to_lowercase();
            for term in FORBIDDEN {
                assert!(
                    !lower.contains(&term.to_lowercase()),
                    "yasaklı terim bulundu: {term} -> {msg}"
                );
            }
        }
    }
}
