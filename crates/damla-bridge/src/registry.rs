#![forbid(unsafe_code)]

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

static TEMP_FILE_SEQ: AtomicU64 = AtomicU64::new(0);

use damla_shared::{NATIVE_HOST_DESCRIPTION, NATIVE_HOST_NAME, default_extension_origin};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::cli::normalize_extension_id;

/// Manifest dosya adı (`com.damla.bridge.json`).
pub const MANIFEST_FILE_NAME: &str = "com.damla.bridge.json";

/// Linux temel tarayıcı yapılandırma dizinleri (`~/.config/<rel>/NativeMessagingHosts/com.damla.bridge.json`).
/// Temiz (hiç tarayıcı profili bulunmayan) ortamlarda bu 4 varsayılan hedefe yazılır.
pub const UNIX_BROWSER_DIRS: &[(&str, &str)] = &[
    ("google-chrome", "google-chrome"),
    ("chromium", "chromium"),
    ("microsoft-edge", "microsoft-edge"),
    ("brave", "BraveSoftware/Brave-Browser"),
];

/// Linux ek Chromium tabanlı tarayıcı ve kanal dizinleri (yalnızca diskte mevcutsa kayıt yapılır).
pub const UNIX_EXTRA_BROWSER_DIRS: &[(&str, &str)] = &[
    ("google-chrome-beta", "google-chrome-beta"),
    ("google-chrome-unstable", "google-chrome-unstable"),
    ("chromium-browser", "chromium-browser"),
    ("microsoft-edge-beta", "microsoft-edge-beta"),
    ("microsoft-edge-dev", "microsoft-edge-dev"),
    ("brave-beta", "BraveSoftware/Brave-Browser-Beta"),
    ("brave-nightly", "BraveSoftware/Brave-Browser-Nightly"),
    ("brave-origin", "BraveSoftware/Brave-Origin"),
    ("brave-origin-beta", "BraveSoftware/Brave-Origin-Beta"),
    ("brave-origin-nightly", "BraveSoftware/Brave-Origin-Nightly"),
    ("vivaldi", "vivaldi"),
    ("vivaldi-snapshot", "vivaldi-snapshot"),
    ("opera", "opera"),
    ("opera-beta", "opera-beta"),
    ("opera-developer", "opera-developer"),
    ("thorium", "thorium"),
];

/// Windows `HKCU` NativeMessagingHosts kayıt defteri anahtarları (Chrome, Edge, Chromium, Brave, Brave Origin ve Vivaldi).
pub const WINDOWS_BROWSER_REGISTRY_KEYS: &[(&str, &str)] = &[
    (
        "google-chrome",
        r"Software\Google\Chrome\NativeMessagingHosts\com.damla.bridge",
    ),
    (
        "microsoft-edge",
        r"Software\Microsoft\Edge\NativeMessagingHosts\com.damla.bridge",
    ),
    (
        "chromium",
        r"Software\Chromium\NativeMessagingHosts\com.damla.bridge",
    ),
    (
        "brave",
        r"Software\BraveSoftware\Brave-Browser\NativeMessagingHosts\com.damla.bridge",
    ),
    (
        "brave-beta",
        r"Software\BraveSoftware\Brave-Browser-Beta\NativeMessagingHosts\com.damla.bridge",
    ),
    (
        "brave-nightly",
        r"Software\BraveSoftware\Brave-Browser-Nightly\NativeMessagingHosts\com.damla.bridge",
    ),
    (
        "brave-origin",
        r"Software\BraveSoftware\Brave-Origin\NativeMessagingHosts\com.damla.bridge",
    ),
    (
        "vivaldi",
        r"Software\Vivaldi\NativeMessagingHosts\com.damla.bridge",
    ),
];

const RENAME_BACKOFF_MS: [u64; 5] = [50, 100, 200, 400, 800];

#[derive(Debug, Error)]
pub enum RegistryError {
    #[error(
        "eklenti kimliği belirtilmedi ve mevcut kayıtlı manifest bulunamadı; `--register <EKLENTI_ID>` kullanın"
    )]
    MissingExtensionId,
    #[error("geçersiz eklenti kimliği: {0}")]
    InvalidExtensionId(String),
    #[error("çalıştırılabilir `damla-bridge` yolu belirlenemedi: {0}")]
    CurrentExe(io::Error),
    #[error("`damla-bridge` ikilisi diskte bulunamadı: {0}")]
    MissingBinary(PathBuf),
    #[error("kullanıcı yapılandırma/veri dizini çözümlenemedi")]
    MissingBaseDir,
    #[error("manifest serileştirilemedi: {0}")]
    Json(#[from] serde_json::Error),
    #[error("dosya/kayıt işlemi başarısız ({path}): {source}")]
    Io {
        path: String,
        #[source]
        source: io::Error,
    },
}

/// Standart Chromium/Chrome/Edge/Brave Native Messaging host manifest şeması.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeHostManifest {
    pub name: String,
    pub description: String,
    pub path: String,
    #[serde(rename = "type")]
    pub host_type: String,
    pub allowed_origins: Vec<String>,
}

impl NativeHostManifest {
    pub fn new(binary_path: String, allowed_origins: Vec<String>) -> Self {
        Self {
            name: NATIVE_HOST_NAME.to_owned(),
            description: NATIVE_HOST_DESCRIPTION.to_owned(),
            path: strip_windows_verbatim_prefix(&binary_path),
            host_type: "stdio".to_owned(),
            allowed_origins,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserRegistrationEntry {
    pub browser: String,
    pub location: String,
    pub registered: bool,
    pub binary_path: Option<String>,
    pub binary_exists: bool,
    pub allowed_origins: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistrationStatus {
    pub host_name: String,
    pub registered: bool,
    pub browsers: Vec<BrowserRegistrationEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistrationReport {
    pub host_name: String,
    pub binary_path: String,
    pub allowed_origins: Vec<String>,
    pub written_locations: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnregisterReport {
    pub host_name: String,
    pub removed_locations: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestValidation {
    pub valid: bool,
    pub binary_path: Option<String>,
    pub binary_exists: bool,
    pub allowed_origins: Vec<String>,
}

impl ManifestValidation {
    pub fn invalid() -> Self {
        Self {
            valid: false,
            binary_path: None,
            binary_exists: false,
            allowed_origins: Vec::new(),
        }
    }
}

/// Windows `std::fs::canonicalize()` tarafından eklenen `\\?\` ve `\\?\UNC\` uzun yol öneklerini temizler.
///
/// Chrome/Edge Native Messaging manifest `path` ve kayıt defteri değerleri `\\?\` önekini reddeder.
/// Çapraz platform test edilebilmesi için tüm hedeflerde derlenir.
pub fn strip_windows_verbatim_prefix(raw: &str) -> String {
    if let Some(rest) = raw.strip_prefix(r"\\?\") {
        if rest.len() >= 4 && rest.as_bytes()[..4].eq_ignore_ascii_case(b"UNC\\") {
            return format!(r"\\{}", &rest[4..]);
        }
        return rest.to_owned();
    }
    raw.to_owned()
}

/// Linux AppImage geçici FUSE bağlama yolunu (`/tmp/.mount_...` vb.) tespit eder.
///
/// Bu yollar uygulama kapandığında kaybolduğu için Native Messaging manifest'ine doğrudan
/// yazılmamalıdır; önce kalıcı `~/.local/share/damla/bin/damla-bridge` yoluna kopyalanır.
pub fn is_ephemeral_mount_path(path: &Path) -> bool {
    path.components().any(|component| match component {
        Component::Normal(part) => part.to_string_lossy().starts_with(".mount_"),
        _ => false,
    })
}

fn is_ephemeral_runtime_path(path: &Path) -> bool {
    #[cfg(unix)]
    {
        let inside_appdir = std::env::var_os("APPDIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .is_some_and(|appdir_path| path.starts_with(&appdir_path));
        is_ephemeral_mount_path(path) || inside_appdir
    }

    #[cfg(not(unix))]
    {
        is_ephemeral_mount_path(path)
    }
}

/// Çalıştırılabilir bir ikiliyi hedef dizine `.tmp` → `sync_all` → Unix `0o755` → atomik rename
/// sırasıyla kopyalar.
pub fn copy_executable_atomic(src: &Path, dst: &Path) -> io::Result<()> {
    if let Some(parent) = dst.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    let tmp_path = temp_path_for(dst);
    let copy_result = (|| -> io::Result<()> {
        let mut reader = File::open(src)?;
        let mut writer = File::create(&tmp_path)?;
        io::copy(&mut reader, &mut writer)?;
        writer.sync_all()?;
        drop(writer);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o755))?;
        }

        atomic_rename_with_retry(&tmp_path, dst)?;
        Ok(())
    })();

    if copy_result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    copy_result
}

/// Kaynak `damla-bridge` ikilisi geçici bir AppImage mount yolundaysa (`/tmp/.mount_...` veya
/// `$APPDIR`), belirtilen kalıcı `bin` dizinine (`<persistent_bin_dir>/damla-bridge`) atomik
/// ve `0o755` izinle kopyalayıp o kalıcı yolu döndürür.
pub fn ensure_persistent_bridge_binary_in_dir(
    source_binary: &Path,
    persistent_bin_dir: &Path,
) -> Result<PathBuf, RegistryError> {
    if !source_binary.is_file() {
        return Err(RegistryError::MissingBinary(source_binary.to_path_buf()));
    }

    #[cfg(unix)]
    if is_ephemeral_runtime_path(source_binary) {
        let target = persistent_bin_dir.join("damla-bridge");
        let same_target = fs::canonicalize(source_binary)
            .ok()
            .zip(fs::canonicalize(&target).ok())
            .is_some_and(|(a, b)| a == b);

        if !same_target {
            copy_executable_atomic(source_binary, &target).map_err(|source| RegistryError::Io {
                path: target.to_string_lossy().into_owned(),
                source,
            })?;
        }
        return Ok(target);
    }

    let _ = persistent_bin_dir;
    Ok(source_binary.to_path_buf())
}

/// Varsayılan kalıcı araç dizinini (`~/.local/share/damla/bin`) çözümler.
pub fn resolve_default_persistent_bin_dir() -> Result<PathBuf, RegistryError> {
    damla_shared::resolve_default_data_dir()
        .map(|dir| dir.join("bin"))
        .ok_or(RegistryError::MissingBaseDir)
}

/// İkili dosya yolunu kanonikleştirir, diskte var olduğunu doğrular ve Windows `\\?\` önekini temizler.
pub fn normalize_manifest_binary_path(path: &Path) -> Result<String, RegistryError> {
    if !path.is_file() {
        return Err(RegistryError::MissingBinary(path.to_path_buf()));
    }
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let cleaned = strip_windows_verbatim_prefix(&canonical.to_string_lossy());
    if !Path::new(&cleaned).is_file() {
        return Err(RegistryError::MissingBinary(PathBuf::from(cleaned)));
    }
    Ok(cleaned)
}

/// Diskteki bir `com.damla.bridge.json` manifest dosyasını ve işaret ettiği `damla-bridge`
/// ikilisinin diskte gerçekten var olduğunu doğrular.
pub fn validate_manifest_file(manifest_path: &Path) -> ManifestValidation {
    let Ok(raw) = fs::read_to_string(manifest_path) else {
        return ManifestValidation::invalid();
    };
    let Ok(manifest) = serde_json::from_str::<NativeHostManifest>(&raw) else {
        return ManifestValidation::invalid();
    };

    let clean_path = strip_windows_verbatim_prefix(&manifest.path);
    let has_verbatim_prefix = manifest.path.starts_with(r"\\?\");
    let clean_path_ref = Path::new(&clean_path);
    let binary_is_absolute = clean_path_ref.is_absolute();
    let binary_exists = !clean_path.trim().is_empty() && clean_path_ref.is_file();
    let ephemeral_mount = is_ephemeral_mount_path(clean_path_ref);

    let origins_valid = !manifest.allowed_origins.is_empty()
        && manifest
            .allowed_origins
            .iter()
            .all(|origin| is_valid_origin(origin));

    let valid = manifest.name == NATIVE_HOST_NAME
        && manifest.host_type == "stdio"
        && origins_valid
        && !has_verbatim_prefix
        && !ephemeral_mount
        && binary_is_absolute
        && binary_exists;

    ManifestValidation {
        valid,
        binary_path: if clean_path.is_empty() {
            None
        } else {
            Some(clean_path)
        },
        binary_exists,
        allowed_origins: manifest.allowed_origins,
    }
}

/// Hedef dosyayı önce aynı dizinde `.tmp` dosyasına yazar, diske boşaltır (`sync_all`) ve
/// Windows AV/dizinleyici kilitlerine karşı üstel geri çekilmeli (exponential backoff)
/// atomik `rename` ile hedefe taşır.
pub fn write_file_atomic(target: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = target.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    let tmp_path = temp_path_for(target);
    let write_res = (|| -> io::Result<()> {
        let mut file = File::create(&tmp_path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        atomic_rename_with_retry(&tmp_path, target)
    })();

    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }

    write_res
}

fn temp_path_for(target: &Path) -> PathBuf {
    let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
    let mut os = target.as_os_str().to_os_string();
    os.push(format!(".{}.{}.tmp", std::process::id(), seq));
    PathBuf::from(os)
}

pub fn atomic_rename_with_retry(src: &Path, dst: &Path) -> io::Result<()> {
    let mut last_err: Option<io::Error> = None;

    for (attempt, delay_ms) in std::iter::once(0u64)
        .chain(RENAME_BACKOFF_MS.iter().copied())
        .enumerate()
    {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(delay_ms));
        }

        match fs::rename(src, dst) {
            Ok(()) => return Ok(()),
            Err(err) if is_retryable_lock_error(&err) => {
                last_err = Some(err);
            }
            Err(err) => return Err(err),
        }
    }

    Err(last_err.unwrap_or_else(|| io::Error::other("dosya yeniden adlandırılamadı")))
}

fn is_retryable_lock_error(err: &io::Error) -> bool {
    if matches!(
        err.kind(),
        io::ErrorKind::PermissionDenied | io::ErrorKind::WouldBlock
    ) {
        return true;
    }

    // Windows paylaşım/erişim ihlali hata kodları:
    // ERROR_ACCESS_DENIED (5), ERROR_SHARING_VIOLATION (32), ERROR_LOCK_VIOLATION (33)
    #[cfg(windows)]
    if matches!(err.raw_os_error(), Some(5 | 32 | 33)) {
        return true;
    }

    false
}

fn is_valid_origin(origin: &str) -> bool {
    let Some(rest) = origin.strip_prefix("chrome-extension://") else {
        return false;
    };
    let Some(id_part) = rest.strip_suffix('/') else {
        return false;
    };
    !id_part.is_empty() && !id_part.contains('/') && normalize_extension_id(id_part).is_ok()
}

fn filter_valid_origins(origins: Vec<String>) -> Vec<String> {
    origins.into_iter().filter(|o| is_valid_origin(o)).collect()
}

fn build_allowed_origins(
    extension_id: Option<&str>,
    existing_origins: Vec<String>,
) -> Result<Vec<String>, RegistryError> {
    if let Some(raw_id) = extension_id {
        let normalized = normalize_extension_id(raw_id)
            .map_err(|_| RegistryError::InvalidExtensionId(raw_id.to_owned()))?;
        return Ok(vec![format!("chrome-extension://{normalized}/")]);
    }

    // Sabit MV3 eklenti kimliği her zaman otomatik dahil edilir; varsa önceden kayıtlı
    // geçerli özel kökenler de bozulmadan korunur (kod kopyala-yapıştır gerekmez).
    let mut origins = vec![default_extension_origin()];
    for origin in filter_valid_origins(existing_origins) {
        if !origins.contains(&origin) {
            origins.push(origin);
        }
    }
    Ok(origins)
}

/// Linux / Unix: Verilen yapılandırma kökünde (`~/.config`) mevcut tarayıcı dizinlerine
/// `com.damla.bridge.json` manifestini atomik `.tmp` rename ile kurar.
///
/// İkili geçici bir AppImage mount yolundaysa önce kalıcı `persistent_bin_dir/damla-bridge`
/// yoluna (`0o755`, atomik) kopyalanıp manifest'e o kalıcı yol yazılır.
pub fn register_in_unix_config_root_with_persistent_dir(
    config_root: &Path,
    bridge_binary: &Path,
    persistent_bin_dir: Option<&Path>,
    extension_id: Option<&str>,
) -> Result<RegistrationReport, RegistryError> {
    let effective_binary = if let Some(bin_dir) = persistent_bin_dir {
        ensure_persistent_bridge_binary_in_dir(bridge_binary, bin_dir)?
    } else if is_ephemeral_runtime_path(bridge_binary) {
        let default_bin_dir = resolve_default_persistent_bin_dir()?;
        ensure_persistent_bridge_binary_in_dir(bridge_binary, &default_bin_dir)?
    } else {
        bridge_binary.to_path_buf()
    };

    let binary_path = normalize_manifest_binary_path(&effective_binary)?;
    let existing_origins = first_existing_unix_origins(config_root);
    let allowed_origins = build_allowed_origins(extension_id, existing_origins)?;

    let manifest = NativeHostManifest::new(binary_path.clone(), allowed_origins.clone());
    let json_bytes = serde_json::to_vec_pretty(&manifest)?;

    let existing_browsers = discover_existing_unix_browsers(config_root);

    let targets: Vec<(String, String)> = if existing_browsers.is_empty() {
        UNIX_BROWSER_DIRS
            .iter()
            .map(|(name, rel)| ((*name).to_owned(), (*rel).to_owned()))
            .collect()
    } else {
        existing_browsers
    };

    let mut written_locations = Vec::with_capacity(targets.len());
    for (_, rel) in &targets {
        let manifest_path = unix_manifest_path(config_root, rel);
        write_file_atomic(&manifest_path, &json_bytes).map_err(|source| RegistryError::Io {
            path: manifest_path.to_string_lossy().into_owned(),
            source,
        })?;
        written_locations.push(manifest_path.to_string_lossy().into_owned());
    }

    Ok(RegistrationReport {
        host_name: NATIVE_HOST_NAME.to_owned(),
        binary_path,
        allowed_origins,
        written_locations,
    })
}

/// Linux / Unix: Verilen yapılandırma kökünde (`~/.config`) mevcut tarayıcı dizinlerine
/// `com.damla.bridge.json` manifestini atomik `.tmp` rename ile kurar.
///
/// Desteklenen tarayıcı klasörlerinden en az biri mevcutsa mevcut tüm Chromium/Brave/Origin/Vivaldi/Opera
/// kanallarına kurulur; hiçbiri henüz oluşmamışsa (temiz ortam) temel 4 tarayıcı için kurulur.
pub fn register_in_unix_config_root(
    config_root: &Path,
    bridge_binary: &Path,
    extension_id: Option<&str>,
) -> Result<RegistrationReport, RegistryError> {
    register_in_unix_config_root_with_persistent_dir(config_root, bridge_binary, None, extension_id)
}

/// Linux / Unix: Desteklenen tüm tarayıcı dizinlerindeki `com.damla.bridge.json` manifestlerini kaldırır.
pub fn unregister_in_unix_config_root(
    config_root: &Path,
) -> Result<UnregisterReport, RegistryError> {
    let mut removed_locations = Vec::new();

    for (_, rel) in discover_all_known_unix_browsers(config_root) {
        let manifest_path = unix_manifest_path(config_root, &rel);
        match fs::remove_file(&manifest_path) {
            Ok(()) => removed_locations.push(manifest_path.to_string_lossy().into_owned()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(RegistryError::Io {
                    path: manifest_path.to_string_lossy().into_owned(),
                    source,
                });
            }
        }
    }

    Ok(UnregisterReport {
        host_name: NATIVE_HOST_NAME.to_owned(),
        removed_locations,
    })
}

/// Linux / Unix: Temel ve mevcut ek Chromium/Brave/Origin tarayıcıları için kayıt durumunu
/// ve kayıtlı `damla-bridge` ikilisinin diskte gerçekten var olduğunu sorgular.
pub fn registration_status_in_unix_config_root(config_root: &Path) -> RegistrationStatus {
    let targets = discover_status_unix_browsers(config_root);
    let mut browsers = Vec::with_capacity(targets.len());
    let mut any_valid = false;

    for (browser_name, rel) in targets {
        let manifest_path = unix_manifest_path(config_root, &rel);
        let validation = validate_manifest_file(&manifest_path);
        if validation.valid {
            any_valid = true;
        }
        browsers.push(BrowserRegistrationEntry {
            browser: browser_name,
            location: manifest_path.to_string_lossy().into_owned(),
            registered: validation.valid,
            binary_path: validation.binary_path,
            binary_exists: validation.binary_exists,
            allowed_origins: validation.allowed_origins,
        });
    }

    RegistrationStatus {
        host_name: NATIVE_HOST_NAME.to_owned(),
        registered: any_valid,
        browsers,
    }
}

pub fn is_registered_in_unix_config_root(config_root: &Path) -> bool {
    registration_status_in_unix_config_root(config_root).registered
}

fn push_unique_unix_browser(targets: &mut Vec<(String, String)>, name: String, rel: String) {
    if !targets.iter().any(|(_, existing_rel)| existing_rel == &rel) {
        targets.push((name, rel));
    }
}

/// `BraveSoftware/` altındaki tüm mevcut Brave kanallarını (`Brave-Browser`, `Brave-Origin`,
/// `Brave-Browser-Beta`, özel kanallar vb.) dinamik olarak keşfeder.
fn discover_dynamic_brave_dirs(config_root: &Path) -> Vec<(String, String)> {
    let brave_root = config_root.join("BraveSoftware");
    let Ok(entries) = fs::read_dir(&brave_root) else {
        return Vec::new();
    };

    let mut found = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(dir_name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if dir_name.starts_with('.') || dir_name.eq_ignore_ascii_case("Crash Reports") {
            continue;
        }
        let rel = format!("BraveSoftware/{dir_name}");
        let label = dir_name.to_ascii_lowercase();
        found.push((label, rel));
    }
    found.sort_by(|a, b| a.1.cmp(&b.1));
    found
}

fn discover_existing_unix_browsers(config_root: &Path) -> Vec<(String, String)> {
    let mut targets = Vec::new();
    for (name, rel) in UNIX_BROWSER_DIRS
        .iter()
        .chain(UNIX_EXTRA_BROWSER_DIRS.iter())
    {
        if config_root.join(rel).is_dir() {
            push_unique_unix_browser(&mut targets, (*name).to_owned(), (*rel).to_owned());
        }
    }
    for (name, rel) in discover_dynamic_brave_dirs(config_root) {
        push_unique_unix_browser(&mut targets, name, rel);
    }
    targets
}

fn discover_all_known_unix_browsers(config_root: &Path) -> Vec<(String, String)> {
    let mut targets = Vec::new();
    for (name, rel) in UNIX_BROWSER_DIRS
        .iter()
        .chain(UNIX_EXTRA_BROWSER_DIRS.iter())
    {
        push_unique_unix_browser(&mut targets, (*name).to_owned(), (*rel).to_owned());
    }
    for (name, rel) in discover_dynamic_brave_dirs(config_root) {
        push_unique_unix_browser(&mut targets, name, rel);
    }
    targets
}

fn discover_status_unix_browsers(config_root: &Path) -> Vec<(String, String)> {
    let mut targets = Vec::new();
    for (name, rel) in UNIX_BROWSER_DIRS {
        push_unique_unix_browser(&mut targets, (*name).to_owned(), (*rel).to_owned());
    }
    for (name, rel) in UNIX_EXTRA_BROWSER_DIRS {
        if config_root.join(rel).is_dir() || unix_manifest_path(config_root, rel).is_file() {
            push_unique_unix_browser(&mut targets, (*name).to_owned(), (*rel).to_owned());
        }
    }
    for (name, rel) in discover_dynamic_brave_dirs(config_root) {
        push_unique_unix_browser(&mut targets, name, rel);
    }
    targets
}

fn unix_manifest_path(config_root: &Path, browser_rel: &str) -> PathBuf {
    config_root
        .join(browser_rel)
        .join("NativeMessagingHosts")
        .join(MANIFEST_FILE_NAME)
}

fn first_existing_unix_origins(config_root: &Path) -> Vec<String> {
    for (_, rel) in discover_all_known_unix_browsers(config_root) {
        let validation = validate_manifest_file(&unix_manifest_path(config_root, &rel));
        if !validation.allowed_origins.is_empty() {
            return validation.allowed_origins;
        }
    }
    Vec::new()
}

#[cfg(unix)]
fn resolve_unix_config_root() -> Result<PathBuf, RegistryError> {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME")
        && !xdg.is_empty()
    {
        let path = PathBuf::from(xdg);
        if path.is_absolute() {
            return Ok(path);
        }
    }
    dirs::home_dir()
        .map(|h| h.join(".config"))
        .ok_or(RegistryError::MissingBaseDir)
}

#[cfg(windows)]
fn resolve_windows_manifest_path() -> Result<PathBuf, RegistryError> {
    damla_shared::resolve_default_data_dir()
        .map(|dir| dir.join(MANIFEST_FILE_NAME))
        .ok_or(RegistryError::MissingBaseDir)
}

/// Çalıştırılan `damla-bridge` ikilisini mevcut platformun desteklenen tarayıcılarına kaydeder.
pub fn register(extension_id: Option<&str>) -> Result<RegistrationReport, RegistryError> {
    let exe = std::env::current_exe().map_err(RegistryError::CurrentExe)?;
    register_for_binary(&exe, extension_id)
}

/// Belirtilen `damla-bridge` ikilisi için platform kaydını yapar.
pub fn register_for_binary(
    bridge_binary: &Path,
    extension_id: Option<&str>,
) -> Result<RegistrationReport, RegistryError> {
    #[cfg(unix)]
    {
        let config_root = resolve_unix_config_root()?;
        register_in_unix_config_root(&config_root, bridge_binary, extension_id)
    }

    #[cfg(windows)]
    {
        register_windows(bridge_binary, extension_id)
    }
}

/// Belirtilen `damla-bridge` ikilisi ve kalıcı `bin` dizini ile platform kaydını yapar.
///
/// Linux'ta `bridge_binary` geçici bir AppImage mount yolundaysa önce `persistent_bin_dir/damla-bridge`
/// yoluna (`0o755`, atomik) kopyalanır ve manifest'e o kalıcı yol yazılır.
pub fn register_for_binary_with_persistent_dir(
    bridge_binary: &Path,
    persistent_bin_dir: &Path,
    extension_id: Option<&str>,
) -> Result<RegistrationReport, RegistryError> {
    #[cfg(unix)]
    {
        let config_root = resolve_unix_config_root()?;
        register_in_unix_config_root_with_persistent_dir(
            &config_root,
            bridge_binary,
            Some(persistent_bin_dir),
            extension_id,
        )
    }

    #[cfg(windows)]
    {
        let _ = persistent_bin_dir;
        register_windows(bridge_binary, extension_id)
    }
}

/// Platform üzerindeki tüm Damla Native Messaging kayıtlarını kaldırır.
pub fn unregister() -> Result<UnregisterReport, RegistryError> {
    #[cfg(unix)]
    {
        let config_root = resolve_unix_config_root()?;
        unregister_in_unix_config_root(&config_root)
    }

    #[cfg(windows)]
    {
        unregister_windows()
    }
}

/// Platform üzerindeki kayıt durumunu ve kayıtlı `damla-bridge` dosyasının diskte var olduğunu doğrular.
pub fn registration_status() -> RegistrationStatus {
    #[cfg(unix)]
    {
        match resolve_unix_config_root() {
            Ok(config_root) => registration_status_in_unix_config_root(&config_root),
            Err(_) => RegistrationStatus {
                host_name: NATIVE_HOST_NAME.to_owned(),
                registered: false,
                browsers: Vec::new(),
            },
        }
    }

    #[cfg(windows)]
    {
        registration_status_windows()
    }
}

/// Köprünün geçerli biçimde kayıtlı olduğunu ve kayıtlı `damla-bridge` dosyasının
/// diskte gerçekten var olduğunu döndürür.
pub fn is_registered() -> bool {
    registration_status().registered
}

#[cfg(windows)]
fn register_windows(
    bridge_binary: &Path,
    extension_id: Option<&str>,
) -> Result<RegistrationReport, RegistryError> {
    use winreg::HKCU;

    let binary_path = normalize_manifest_binary_path(bridge_binary)?;
    let manifest_path = resolve_windows_manifest_path()?;

    let existing_origins = validate_manifest_file(&manifest_path).allowed_origins;
    let allowed_origins = build_allowed_origins(extension_id, existing_origins)?;

    let manifest = NativeHostManifest::new(binary_path.clone(), allowed_origins.clone());
    let json_bytes = serde_json::to_vec_pretty(&manifest)?;

    write_file_atomic(&manifest_path, &json_bytes).map_err(|source| RegistryError::Io {
        path: manifest_path.to_string_lossy().into_owned(),
        source,
    })?;

    let canonical_manifest = fs::canonicalize(&manifest_path).unwrap_or(manifest_path);
    let clean_manifest_str = strip_windows_verbatim_prefix(&canonical_manifest.to_string_lossy());

    let mut written_locations = vec![clean_manifest_str.clone()];
    for (_, subkey) in WINDOWS_BROWSER_REGISTRY_KEYS {
        let (key, _) = HKCU
            .create_subkey(subkey)
            .map_err(|source| RegistryError::Io {
                path: format!(r"HKCU\{subkey}"),
                source,
            })?;
        key.set_value("", &clean_manifest_str)
            .map_err(|source| RegistryError::Io {
                path: format!(r"HKCU\{subkey}"),
                source,
            })?;
        written_locations.push(format!(r"HKCU\{subkey}"));
    }

    Ok(RegistrationReport {
        host_name: NATIVE_HOST_NAME.to_owned(),
        binary_path,
        allowed_origins,
        written_locations,
    })
}

#[cfg(windows)]
fn unregister_windows() -> Result<UnregisterReport, RegistryError> {
    use winreg::HKCU;

    let mut removed_locations = Vec::new();

    for (_, subkey) in WINDOWS_BROWSER_REGISTRY_KEYS {
        match HKCU.delete_subkey(subkey) {
            Ok(()) => removed_locations.push(format!(r"HKCU\{subkey}")),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(RegistryError::Io {
                    path: format!(r"HKCU\{subkey}"),
                    source,
                });
            }
        }
    }

    if let Ok(manifest_path) = resolve_windows_manifest_path() {
        match fs::remove_file(&manifest_path) {
            Ok(()) => removed_locations.push(manifest_path.to_string_lossy().into_owned()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(RegistryError::Io {
                    path: manifest_path.to_string_lossy().into_owned(),
                    source,
                });
            }
        }
    }

    Ok(UnregisterReport {
        host_name: NATIVE_HOST_NAME.to_owned(),
        removed_locations,
    })
}

#[cfg(windows)]
fn registration_status_windows() -> RegistrationStatus {
    use winreg::HKCU;

    let mut browsers = Vec::with_capacity(WINDOWS_BROWSER_REGISTRY_KEYS.len());
    let mut any_valid = false;

    for (browser_name, subkey) in WINDOWS_BROWSER_REGISTRY_KEYS {
        let location = format!(r"HKCU\{subkey}");
        let validation = match HKCU
            .open_subkey(subkey)
            .and_then(|k| k.get_value::<String, _>(""))
        {
            Ok(raw_manifest_path) if !raw_manifest_path.starts_with(r"\\?\") => {
                validate_manifest_file(Path::new(&raw_manifest_path))
            }
            _ => ManifestValidation::invalid(),
        };

        if validation.valid {
            any_valid = true;
        }

        browsers.push(BrowserRegistrationEntry {
            browser: (*browser_name).to_owned(),
            location,
            registered: validation.valid,
            binary_path: validation.binary_path,
            binary_exists: validation.binary_exists,
            allowed_origins: validation.allowed_origins,
        });
    }

    RegistrationStatus {
        host_name: NATIVE_HOST_NAME.to_owned(),
        registered: any_valid,
        browsers,
    }
}
