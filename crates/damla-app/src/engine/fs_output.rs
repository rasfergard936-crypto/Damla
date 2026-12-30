#![forbid(unsafe_code)]

use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use uuid::Uuid;

use crate::tools::fs_atomic::atomic_rename_with_retry;

const MAX_NUMERIC_SUFFIX: u32 = 9_999;
const MAX_STEM_CHARS: usize = 140;
/// Linux `NAME_MAX` (255 bayt) altında ` (9999).mp4` / ` ({uuid}).mp4` son eki için
/// en az 75 bayt güvenli pay bırakır (CJK/Kiril/Arapça/emoji başlıklar için `ENAMETOOLONG` önler).
const MAX_STEM_BYTES: usize = 180;

const WINDOWS_RESERVED_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Hedef indirme klasöründe `OpenOptions::create_new(true)` ile yarış koşulsuz
/// ayrılmış benzersiz dosya yolu tutacağı.
///
/// Teslim (`commit_from`) tamamlanmadan düşürülürse boş yer tutucu dosya otomatik temizlenir.
#[derive(Debug)]
pub struct ReservedOutputFile {
    path: PathBuf,
    committed: bool,
}

impl ReservedOutputFile {
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Kaynak çıktı dosyasını ayrılmış benzersiz yola atomik olarak taşır.
    /// Aynı dosya sisteminde `atomic_rename_with_retry`, farklı disk bölümlerinde
    /// güvenli kopya + rename stratejisi uygular.
    pub fn commit_from(mut self, src: &Path) -> io::Result<PathBuf> {
        deliver_file_to_reserved_path(src, &self.path)?;
        self.committed = true;
        Ok(self.path.clone())
    }
}

impl Drop for ReservedOutputFile {
    fn drop(&mut self) {
        if !self.committed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Çapraz platform (Linux + Windows) güvenli dosya adı gövdesi üretir.
pub fn sanitize_filename_stem(raw: &str, fallback: &str) -> String {
    let mut cleaned = String::with_capacity(raw.len());
    let mut prev_space = false;

    for ch in raw.chars() {
        let forbidden = ch.is_control()
            || matches!(
                ch,
                '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' | '\0'
            );
        if forbidden {
            if !prev_space && !cleaned.is_empty() {
                cleaned.push(' ');
                prev_space = true;
            }
            continue;
        }
        if ch.is_whitespace() {
            if !prev_space && !cleaned.is_empty() {
                cleaned.push(' ');
                prev_space = true;
            }
            continue;
        }
        cleaned.push(ch);
        prev_space = false;
    }

    let trimmed = cleaned.trim_matches(|c: char| c == ' ' || c == '.');
    let mut truncated = String::with_capacity(trimmed.len().min(MAX_STEM_BYTES));
    for (char_count, ch) in trimmed.chars().enumerate() {
        if char_count >= MAX_STEM_CHARS || truncated.len() + ch.len_utf8() > MAX_STEM_BYTES {
            break;
        }
        truncated.push(ch);
    }
    truncated = truncated
        .trim_matches(|c: char| c == ' ' || c == '.')
        .to_owned();

    if truncated.is_empty() {
        return fallback.to_owned();
    }

    let upper = truncated.to_ascii_uppercase();
    let base_token = upper.split('.').next().unwrap_or("");
    if WINDOWS_RESERVED_NAMES.contains(&base_token) {
        return format!("_{truncated}");
    }

    truncated
}

/// Hedef klasörde çakışmayan benzersiz bir dosya yolunu `OpenOptions::create_new(true)` ile
/// atomik olarak rezerve eder (`Başlık.mp4`, `Başlık (2).mp4`, `Başlık (3).mp4`, ...).
pub fn reserve_unique_output_path(
    dir: &Path,
    raw_stem: &str,
    ext: &str,
    fallback_stem: &str,
) -> io::Result<ReservedOutputFile> {
    fs::create_dir_all(dir)?;
    let stem = sanitize_filename_stem(raw_stem, fallback_stem);
    let clean_ext = ext.trim_start_matches('.');

    let first = dir.join(format!("{stem}.{clean_ext}"));
    if try_reserve_path(&first)? {
        return Ok(ReservedOutputFile {
            path: first,
            committed: false,
        });
    }

    for n in 2..=MAX_NUMERIC_SUFFIX {
        let candidate = dir.join(format!("{stem} ({n}).{clean_ext}"));
        if try_reserve_path(&candidate)? {
            return Ok(ReservedOutputFile {
                path: candidate,
                committed: false,
            });
        }
    }

    let fallback_path = dir.join(format!("{stem} ({}).{clean_ext}", Uuid::new_v4()));
    let _file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&fallback_path)?;
    Ok(ReservedOutputFile {
        path: fallback_path,
        committed: false,
    })
}

fn try_reserve_path(path: &Path) -> io::Result<bool> {
    match OpenOptions::new().write(true).create_new(true).open(path) {
        Ok(_file) => Ok(true),
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(err) => Err(err),
    }
}

fn deliver_file_to_reserved_path(src: &Path, reserved_dst: &Path) -> io::Result<()> {
    match atomic_rename_with_retry(src, reserved_dst) {
        Ok(()) => Ok(()),
        Err(err) if is_cross_device_error(&err) => copy_and_replace_reserved(src, reserved_dst),
        Err(err) => Err(err),
    }
}

fn copy_and_replace_reserved(src: &Path, reserved_dst: &Path) -> io::Result<()> {
    let parent = reserved_dst.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "hedef dosya yolunun üst klasörü yok",
        )
    })?;
    let staging = parent.join(format!(".damla-move-{}.tmp", Uuid::new_v4()));
    if let Err(copy_err) = copy_and_sync(src, &staging) {
        let _ = fs::remove_file(&staging);
        return Err(copy_err);
    }
    if let Err(rename_err) = atomic_rename_with_retry(&staging, reserved_dst) {
        let _ = fs::remove_file(&staging);
        return Err(rename_err);
    }
    let _ = fs::remove_file(src);
    Ok(())
}

fn copy_and_sync(src: &Path, dst: &Path) -> io::Result<()> {
    let mut reader = fs::File::open(src)?;
    let mut writer = OpenOptions::new().write(true).create_new(true).open(dst)?;
    io::copy(&mut reader, &mut writer)?;
    writer.sync_all()?;
    Ok(())
}

fn is_cross_device_error(err: &io::Error) -> bool {
    if err.kind() == io::ErrorKind::CrossesDevices {
        return true;
    }

    #[cfg(unix)]
    if err.raw_os_error() == Some(libc::EXDEV) {
        return true;
    }

    #[cfg(windows)]
    if err.raw_os_error() == Some(17) {
        // ERROR_NOT_SAME_DEVICE
        return true;
    }

    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::sync::{Arc, Barrier};

    #[test]
    fn sanitize_filename_handles_illegal_chars_and_windows_reserved_names() {
        assert_eq!(
            sanitize_filename_stem("Konser: Bölüm 1 / 2?*", "video"),
            "Konser Bölüm 1 2"
        );
        assert_eq!(sanitize_filename_stem("CON", "video"), "_CON");
        assert_eq!(sanitize_filename_stem("CON.2026", "video"), "_CON.2026");
        assert_eq!(sanitize_filename_stem("aux.1", "video"), "_aux.1");
        assert_eq!(
            sanitize_filename_stem("   ...   ", "Damla Video"),
            "Damla Video"
        );
        assert_eq!(
            sanitize_filename_stem("Türkçe Başlık — 2026", "video"),
            "Türkçe Başlık — 2026"
        );

        // 100 karakterlik CJK başlığı (300 UTF-8 bayt) Linux 255 bayt sınırının altında kesilmeli.
        let cjk_100 = "動画".repeat(50);
        let safe_cjk = sanitize_filename_stem(&cjk_100, "video");
        assert!(
            safe_cjk.len() <= MAX_STEM_BYTES,
            "CJK dosya gövdesi 180 baytı aşmamalı: {}",
            safe_cjk.len()
        );
        assert!(!safe_cjk.is_empty());
    }

    #[test]
    fn reserve_unique_output_path_generates_sequential_names_and_cleans_up_uncommitted() {
        let tmp = tempfile::tempdir().expect("tempdir");

        let r1 = reserve_unique_output_path(tmp.path(), "Belgesel", "mp4", "video").expect("r1");
        let r2 = reserve_unique_output_path(tmp.path(), "Belgesel", "mp4", "video").expect("r2");
        let r3 = reserve_unique_output_path(tmp.path(), "Belgesel", "mp4", "video").expect("r3");

        assert_eq!(r1.path(), tmp.path().join("Belgesel.mp4"));
        assert_eq!(r2.path(), tmp.path().join("Belgesel (2).mp4"));
        assert_eq!(r3.path(), tmp.path().join("Belgesel (3).mp4"));

        let src = tmp.path().join("source.mp4");
        fs::write(&src, b"real-mp4-data").expect("write src");
        let committed_path = r1.commit_from(&src).expect("commit r1");
        assert_eq!(committed_path, tmp.path().join("Belgesel.mp4"));
        assert_eq!(fs::read(&committed_path).expect("read"), b"real-mp4-data");
        assert!(!src.exists());

        // r2 ve r3 commit edilmeden düşürülünce boş yer tutucular silinmeli
        let p2 = r2.path().to_path_buf();
        let p3 = r3.path().to_path_buf();
        drop(r2);
        drop(r3);
        assert!(!p2.exists());
        assert!(!p3.exists());
        assert!(committed_path.exists());
    }

    #[test]
    fn concurrent_reservations_never_collide() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = Arc::new(tmp.path().to_path_buf());
        let barrier = Arc::new(Barrier::new(8));

        let mut handles = Vec::new();
        for _ in 0..8 {
            let d = Arc::clone(&dir);
            let b = Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                b.wait();
                let res =
                    reserve_unique_output_path(&d, "AyniBaslik", "mp4", "video").expect("reserve");
                let p = res.path().to_path_buf();
                // Commit with unique payload so drop doesn't delete it before assertions
                let src = d.join(format!("tmp-{}.bin", Uuid::new_v4()));
                fs::write(&src, b"ok").expect("src");
                res.commit_from(&src).expect("commit");
                p
            }));
        }

        let paths: HashSet<PathBuf> = handles
            .into_iter()
            .map(|h| h.join().expect("thread"))
            .collect();
        assert_eq!(paths.len(), 8);
    }

    #[test]
    fn cross_device_copy_and_replace_keeps_reservation_intact_without_toctou() {
        let src_dir = tempfile::tempdir().expect("src tmp");
        let dst_dir = tempfile::tempdir().expect("dst tmp");

        let src = src_dir.path().join("media.mp4");
        fs::write(&src, b"cross-device-payload").expect("write src");

        let reserved =
            reserve_unique_output_path(dst_dir.path(), "Video", "mp4", "video").expect("reserve");
        let reserved_path = reserved.path().to_path_buf();
        assert!(reserved_path.is_file());

        // İkinci rezervasyon kesinlikle `(2)` almalı.
        let second =
            reserve_unique_output_path(dst_dir.path(), "Video", "mp4", "video").expect("reserve2");
        assert_eq!(second.path(), dst_dir.path().join("Video (2).mp4"));

        // Çapraz-disk kopyala + atomik değiştirme yolu rezerve edilmiş hedefi güvenle doldurmalı.
        copy_and_replace_reserved(&src, &reserved_path).expect("copy_and_replace");
        // Drop'un silmemesi için `reserved` nesnesini unutmak yerine ikinci hedefle çakışmadığını ve içeriği doğrula.
        let mut committed = reserved;
        committed.committed = true;
        assert_eq!(
            fs::read(&reserved_path).expect("read"),
            b"cross-device-payload"
        );
        assert!(!src.exists());
        drop(second);
    }
}
