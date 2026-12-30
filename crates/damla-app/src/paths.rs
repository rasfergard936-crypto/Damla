#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum PathsError {
    #[error("uygulama veri dizini çözümlenemedi")]
    MissingDataDir,
    #[error("geçersiz iş kimliği: {0}")]
    InvalidJobId(String),
    #[error("dizin oluşturulamadı ({path}): {source}")]
    CreateDir {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    pub data_dir: PathBuf,
    pub bin_dir: PathBuf,
    pub db_path: PathBuf,
    pub log_path: PathBuf,
    pub work_root: PathBuf,
    pub default_download_dir: PathBuf,
}

impl AppPaths {
    /// Mevcut işletim sistemi ortamına göre tüm Damla dizinlerini çözümler.
    pub fn resolve() -> Result<Self, PathsError> {
        let download_dir = dirs::download_dir();
        let home_dir = dirs::home_dir();

        #[cfg(windows)]
        {
            let local_app_data = std::env::var_os("LOCALAPPDATA")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .or_else(dirs::data_local_dir);
            Self::resolve_for_windows(local_app_data, home_dir, download_dir)
        }

        #[cfg(not(windows))]
        {
            let xdg_data_home = std::env::var_os("XDG_DATA_HOME")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from);
            Self::resolve_for_unix(xdg_data_home, home_dir, download_dir)
        }
    }

    /// Linux / Unix: `$XDG_DATA_HOME/damla` (varsayılan `~/.local/share/damla`).
    pub fn resolve_for_unix(
        xdg_data_home: Option<PathBuf>,
        home_dir: Option<PathBuf>,
        download_dir: Option<PathBuf>,
    ) -> Result<Self, PathsError> {
        let data_dir = match xdg_data_home {
            Some(xdg) if !xdg.as_os_str().is_empty() && is_unix_absolute(&xdg) => xdg.join("damla"),
            _ => home_dir
                .as_ref()
                .map(|h| h.join(".local").join("share").join("damla"))
                .ok_or(PathsError::MissingDataDir)?,
        };
        let default_download_dir =
            resolve_download_dir(download_dir, home_dir.as_deref(), &data_dir);
        Ok(Self::from_root(data_dir, default_download_dir))
    }

    /// Windows: `%LOCALAPPDATA%\Damla`.
    pub fn resolve_for_windows(
        local_app_data: Option<PathBuf>,
        home_dir: Option<PathBuf>,
        download_dir: Option<PathBuf>,
    ) -> Result<Self, PathsError> {
        let data_dir = match local_app_data {
            Some(local) if !local.as_os_str().is_empty() => local.join("Damla"),
            _ => home_dir
                .as_ref()
                .map(|h| h.join("AppData").join("Local").join("Damla"))
                .ok_or(PathsError::MissingDataDir)?,
        };
        let default_download_dir =
            resolve_download_dir(download_dir, home_dir.as_deref(), &data_dir);
        Ok(Self::from_root(data_dir, default_download_dir))
    }

    /// Testler ve özel kök dizinler için yardımcı oluşturucu.
    pub fn from_root(data_dir: PathBuf, default_download_dir: PathBuf) -> Self {
        let bin_dir = data_dir.join("bin");
        let db_path = data_dir.join("damla.db");
        let log_path = data_dir.join("app.log");
        let work_root = data_dir.join("work");
        Self {
            data_dir,
            bin_dir,
            db_path,
            log_path,
            work_root,
            default_download_dir,
        }
    }

    /// Gerekli tüm temel dizinlerin disk üzerinde var olmasını sağlar.
    pub fn ensure_dirs(&self) -> Result<(), PathsError> {
        for dir in [
            &self.data_dir,
            &self.bin_dir,
            &self.work_root,
            &self.default_download_dir,
        ] {
            std::fs::create_dir_all(dir).map_err(|source| PathsError::CreateDir {
                path: dir.clone(),
                source,
            })?;
        }
        Ok(())
    }

    /// İş kimliğine göre güvenli çalışma dizini yolunu döndürür (`<data_dir>/work/<job_id>`).
    pub fn work_dir_for_job(&self, job_id: &str) -> Result<PathBuf, PathsError> {
        if job_id.is_empty()
            || job_id.contains('/')
            || job_id.contains('\\')
            || job_id.contains("..")
            || !job_id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(PathsError::InvalidJobId(job_id.to_owned()));
        }
        Ok(self.work_root.join(job_id))
    }

    /// Yönetilen ikilinin `bin` dizinindeki tam yolunu döndürür.
    pub fn tool_binary_path(&self, base_name: &str) -> PathBuf {
        #[cfg(windows)]
        {
            let file_name = if base_name.ends_with(".exe") {
                base_name.to_owned()
            } else {
                format!("{base_name}.exe")
            };
            self.bin_dir.join(file_name)
        }

        #[cfg(not(windows))]
        {
            self.bin_dir.join(base_name)
        }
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

fn resolve_download_dir(
    os_download_dir: Option<PathBuf>,
    home_dir: Option<&Path>,
    fallback_root: &Path,
) -> PathBuf {
    if let Some(dir) = os_download_dir
        && !dir.as_os_str().is_empty()
    {
        return dir;
    }

    if let Some(home) = home_dir {
        let turkish = home.join("İndirilenler");
        if turkish.is_dir() {
            return turkish;
        }
        let english = home.join("Downloads");
        if english.is_dir() {
            return english;
        }
        return english;
    }

    fallback_root.join("Downloads")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unix_paths_prefer_xdg_data_home() {
        let paths = AppPaths::resolve_for_unix(
            Some(PathBuf::from("/custom/xdg")),
            Some(PathBuf::from("/home/alice")),
            Some(PathBuf::from("/home/alice/Downloads")),
        )
        .expect("unix yolları çözümlenmeli");

        assert_eq!(paths.data_dir, PathBuf::from("/custom/xdg/damla"));
        assert_eq!(paths.bin_dir, PathBuf::from("/custom/xdg/damla/bin"));
        assert_eq!(paths.db_path, PathBuf::from("/custom/xdg/damla/damla.db"));
        assert_eq!(paths.log_path, PathBuf::from("/custom/xdg/damla/app.log"));
        assert_eq!(paths.work_root, PathBuf::from("/custom/xdg/damla/work"));
        assert_eq!(
            paths.default_download_dir,
            PathBuf::from("/home/alice/Downloads")
        );
    }

    #[test]
    fn unix_paths_fallback_to_local_share_and_home_downloads() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let home = tmp.path().to_path_buf();
        let paths = AppPaths::resolve_for_unix(None, Some(home.clone()), None)
            .expect("varsayılan unix yolları çözümlenmeli");

        assert_eq!(paths.data_dir, home.join(".local/share/damla"));
        assert_eq!(paths.bin_dir, home.join(".local/share/damla/bin"));
        assert_eq!(paths.default_download_dir, home.join("Downloads"));

        paths.ensure_dirs().expect("dizinler oluşturulabilmeli");
        assert!(paths.bin_dir.is_dir());
        assert!(paths.work_root.is_dir());
        assert!(paths.default_download_dir.is_dir());
    }

    #[test]
    fn windows_paths_use_localappdata_damla() {
        let paths = AppPaths::resolve_for_windows(
            Some(PathBuf::from(r"C:\Users\Alice\AppData\Local")),
            Some(PathBuf::from(r"C:\Users\Alice")),
            Some(PathBuf::from(r"C:\Users\Alice\Downloads")),
        )
        .expect("windows yolları çözümlenmeli");

        assert_eq!(
            paths.data_dir,
            PathBuf::from(r"C:\Users\Alice\AppData\Local").join("Damla")
        );
        assert_eq!(
            paths.bin_dir,
            PathBuf::from(r"C:\Users\Alice\AppData\Local")
                .join("Damla")
                .join("bin")
        );
    }

    #[test]
    fn unix_paths_ignore_relative_xdg_data_home() {
        let paths = AppPaths::resolve_for_unix(
            Some(PathBuf::from("relative/xdg")),
            Some(PathBuf::from("/home/alice")),
            Some(PathBuf::from("/home/alice/Downloads")),
        )
        .expect("göreli XDG_DATA_HOME yok sayılıp ev dizinine düşmeli");

        assert_eq!(
            paths.data_dir,
            PathBuf::from("/home/alice/.local/share/damla")
        );
    }

    #[test]
    fn unix_absolute_check_matches_posix_rules_cross_platform() {
        assert!(is_unix_absolute(Path::new("/custom/xdg")));
        assert!(!is_unix_absolute(Path::new("relative/xdg")));
        assert!(!is_unix_absolute(Path::new(r"C:\Users\Alice")));
        assert!(!is_unix_absolute(Path::new("")));
    }

    #[test]
    fn work_dir_rejects_path_traversal() {
        let paths = AppPaths::from_root(PathBuf::from("/data"), PathBuf::from("/dl"));
        assert!(paths.work_dir_for_job("../escape").is_err());
        assert!(paths.work_dir_for_job("a/b").is_err());
        assert!(paths.work_dir_for_job("").is_err());
        assert_eq!(
            paths.work_dir_for_job("job-123_abc").expect("geçerli id"),
            PathBuf::from("/data/work/job-123_abc")
        );
    }
}
