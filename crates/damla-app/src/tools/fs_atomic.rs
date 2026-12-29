#![forbid(unsafe_code)]

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

const RENAME_BACKOFF_MS: [u64; 5] = [50, 100, 200, 400, 800];

/// Geçici dosyayı hedef yola atomik olarak taşır.
/// Windows'ta antivirüs/dizinleyici kilitlerine karşı üstel geri çekilmeli yeniden deneme yapar.
pub fn atomic_rename_with_retry(src: &Path, dst: &Path) -> io::Result<()> {
    let mut last_err: Option<io::Error> = None;

    for (attempt, delay_ms) in std::iter::once(0u64)
        .chain(RENAME_BACKOFF_MS.iter().copied())
        .enumerate()
    {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(delay_ms));
        }

        match try_replace_file(src, dst) {
            Ok(()) => return Ok(()),
            Err(err) if is_retryable_lock_error(&err) => {
                last_err = Some(err);
            }
            Err(err) => return Err(err),
        }
    }

    Err(last_err.unwrap_or_else(|| io::Error::other("dosya yeniden adlandırılamadı")))
}

fn try_replace_file(src: &Path, dst: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        fs::rename(src, dst)
    }

    #[cfg(windows)]
    {
        // Windows'ta `fs::rename` hedef dosya mevcutsa bazen hata verebilir;
        // önce doğrudan rename dene, hedef varsa kaldırıp tekrar rename et.
        match fs::rename(src, dst) {
            Ok(()) => Ok(()),
            Err(err) if dst.exists() => {
                if fs::remove_file(dst).is_ok() {
                    fs::rename(src, dst)
                } else {
                    Err(err)
                }
            }
            Err(err) => Err(err),
        }
    }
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

/// Unix sistemlerde çalıştırılabilir ikili izinlerini `0o755` olarak ayarlar.
pub fn set_executable_permissions(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = fs::Permissions::from_mode(0o755);
        fs::set_permissions(path, perms)
    }

    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
}

/// Mevcut çalışan ikiliyi `.bak` olarak yedekler, yeni `.tmp` ikiliyi atomik olarak
/// yerine geçirir ve `post_swap_check` başarısız olursa `.bak`'tan otomatik rollback yapar.
pub fn swap_with_bak_rollback<F, E>(
    target: &Path,
    staged_new: &Path,
    post_swap_check: F,
) -> Result<(), E>
where
    F: FnOnce(&Path) -> Result<(), E>,
    E: From<io::Error>,
{
    let bak_path = backup_path_for(target);
    let had_existing = target.exists();

    if had_existing {
        let _ = fs::remove_file(&bak_path);
        atomic_rename_with_retry(target, &bak_path)?;
    }

    if let Err(err) = atomic_rename_with_retry(staged_new, target) {
        if had_existing && bak_path.exists() {
            let _ = atomic_rename_with_retry(&bak_path, target);
        }
        let _ = fs::remove_file(staged_new);
        return Err(err.into());
    }

    if let Err(err) = post_swap_check(target) {
        // Yeni dosya başarısız: mevcut hedefi kaldırıp `.bak`'ı geri yükle.
        let _ = fs::remove_file(target);
        if had_existing && bak_path.exists() {
            let _ = atomic_rename_with_retry(&bak_path, target);
        }
        return Err(err);
    }

    if had_existing {
        let _ = fs::remove_file(&bak_path);
    }

    Ok(())
}

pub fn backup_path_for(target: &Path) -> PathBuf {
    let mut os = target.as_os_str().to_os_string();
    os.push(".bak");
    PathBuf::from(os)
}

pub fn temp_path_for(target: &Path) -> PathBuf {
    let mut os = target.as_os_str().to_os_string();
    os.push(".tmp");
    PathBuf::from(os)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_rename_and_executable_permissions_work() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let staged = tmp.path().join("tool.tmp");
        let target = tmp.path().join("tool");
        fs::write(&staged, b"binary-v1").expect("write");

        set_executable_permissions(&staged).expect("chmod");
        atomic_rename_with_retry(&staged, &target).expect("rename");

        assert!(!staged.exists());
        assert_eq!(fs::read(&target).expect("read"), b"binary-v1");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&target).expect("meta").permissions().mode() & 0o777;
            assert_eq!(mode, 0o755);
        }
    }

    #[test]
    fn swap_with_bak_rollback_restores_previous_binary_on_failure() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let target = tmp.path().join("yt-dlp");
        let staged = temp_path_for(&target);
        let bak = backup_path_for(&target);

        fs::write(&target, b"working-old-binary").expect("old");
        fs::write(&staged, b"broken-new-binary").expect("new");

        let res: Result<(), io::Error> = swap_with_bak_rollback(&target, &staged, |_| {
            Err(io::Error::other("duman testi başarısız"))
        });

        assert!(res.is_err());
        assert_eq!(
            fs::read(&target).expect("rollback read"),
            b"working-old-binary"
        );
        assert!(!bak.exists(), ".bak geri taşındıktan sonra kalmamalı");
        assert!(!staged.exists(), ".tmp silinmiş/taşınmış olmalı");
    }

    #[test]
    fn swap_with_bak_rollback_commits_and_removes_bak_on_success() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let target = tmp.path().join("yt-dlp");
        let staged = temp_path_for(&target);
        let bak = backup_path_for(&target);

        fs::write(&target, b"old-binary").expect("old");
        fs::write(&staged, b"new-binary").expect("new");

        let res: Result<(), io::Error> = swap_with_bak_rollback(&target, &staged, |path| {
            assert_eq!(fs::read(path)?, b"new-binary");
            Ok(())
        });

        assert!(res.is_ok());
        assert_eq!(fs::read(&target).expect("read"), b"new-binary");
        assert!(!bak.exists(), "başarılı geçişte .bak temizlenmeli");
        assert!(!staged.exists());
    }
}
