#![forbid(unsafe_code)]

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use thiserror::Error;

/// İndirme başlatılmadan önce hedef dosya sisteminde bulunması zorunlu en az boş alan (200 MB).
pub const MIN_FREE_DISK_BYTES: u64 = 200 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum DiskSpaceError {
    #[error(
        "hedef diskte yeterli boş alan yok: mevcut={available_bytes} B, gerekli={required_bytes} B"
    )]
    Insufficient {
        available_bytes: u64,
        required_bytes: u64,
    },
    #[error("disk boş alanı sorgulanamadı ({path}): {source}")]
    QueryFailed {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("disk denetim görevi başarısız oldu: {0}")]
    Join(#[from] tokio::task::JoinError),
}

/// Hedef dosya sistemindeki kullanılabilir boş alanı (bayt cinsinden) sorgular.
pub trait DiskSpaceChecker: Send + Sync {
    fn available_bytes(&self, target_dir: &Path) -> io::Result<u64>;
}

/// Linux ve Windows üzerinde `fs4::available_space` kullanan çapraz platform denetleyici.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemDiskSpaceChecker;

impl DiskSpaceChecker for SystemDiskSpaceChecker {
    fn available_bytes(&self, target_dir: &Path) -> io::Result<u64> {
        let probe_path = nearest_existing_ancestor(target_dir);
        fs4::available_space(&probe_path)
    }
}

fn nearest_existing_ancestor(path: &Path) -> PathBuf {
    let mut current = path.to_path_buf();
    while !current.exists() {
        match current.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => {
                current = parent.to_path_buf();
            }
            _ => break,
        }
    }
    current
}

/// Tokio worker thread'ini bloklamadan hedef diskte en az `min_bytes` boş alan olduğunu doğrular.
pub async fn ensure_sufficient_disk_space(
    checker: Arc<dyn DiskSpaceChecker>,
    target_dir: PathBuf,
    min_bytes: u64,
) -> Result<u64, DiskSpaceError> {
    let path_for_err = target_dir.clone();
    let available = tokio::task::spawn_blocking(move || checker.available_bytes(&target_dir))
        .await?
        .map_err(|source| DiskSpaceError::QueryFailed {
            path: path_for_err,
            source,
        })?;

    if available < min_bytes {
        return Err(DiskSpaceError::Insufficient {
            available_bytes: available,
            required_bytes: min_bytes,
        });
    }

    Ok(available)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FixedDiskChecker(u64);

    impl DiskSpaceChecker for FixedDiskChecker {
        fn available_bytes(&self, _target_dir: &Path) -> io::Result<u64> {
            Ok(self.0)
        }
    }

    #[tokio::test]
    async fn rejects_when_free_space_below_200mb_and_allows_at_or_above() {
        let tmp = tempfile::tempdir().expect("tempdir");

        let below = ensure_sufficient_disk_space(
            Arc::new(FixedDiskChecker(MIN_FREE_DISK_BYTES - 1)),
            tmp.path().to_path_buf(),
            MIN_FREE_DISK_BYTES,
        )
        .await;
        assert!(matches!(below, Err(DiskSpaceError::Insufficient { .. })));

        let exact = ensure_sufficient_disk_space(
            Arc::new(FixedDiskChecker(MIN_FREE_DISK_BYTES)),
            tmp.path().to_path_buf(),
            MIN_FREE_DISK_BYTES,
        )
        .await;
        assert_eq!(exact.expect("tam 200MB geçmeli"), MIN_FREE_DISK_BYTES);
    }

    #[tokio::test]
    async fn system_disk_checker_works_even_for_nonexistent_nested_dir() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let nested = tmp.path().join("not-created-yet").join("deep");
        let checker = Arc::new(SystemDiskSpaceChecker);
        let free = ensure_sufficient_disk_space(checker, nested, 1)
            .await
            .expect("gerçek disk alanı okunabilmeli");
        assert!(free >= 1);
    }
}
