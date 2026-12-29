#![forbid(unsafe_code)]

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Write};
use std::path::{Component, Path, PathBuf};

use flate2::read::GzDecoder;
use tar::Archive as TarArchive;
use xz2::read::XzDecoder;
use zip::ZipArchive;

use super::ToolError;
use super::fs_atomic::{atomic_rename_with_retry, set_executable_permissions, temp_path_for};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveKind {
    Zip,
    TarGz,
    TarXz,
}

/// Arşiv içindeki bir girdi yolunun güvenli (path traversal ve mutlak yol içermeyen)
/// olduğunu doğrular.
pub fn validate_archive_entry_path(raw_name: &str) -> Result<(), ToolError> {
    if raw_name.is_empty() || raw_name.contains('\0') {
        return Err(ToolError::UnsafeArchivePath(raw_name.to_owned()));
    }

    // Windows ters eğik çizgilerini de kontrol et (Linux'ta Path::components `\` ayırmaz).
    let normalized = raw_name.replace('\\', "/");
    if normalized.starts_with('/') {
        return Err(ToolError::UnsafeArchivePath(raw_name.to_owned()));
    }

    // Sürücü öneki (ör. `C:/...` veya `C:...`).
    let bytes = normalized.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(ToolError::UnsafeArchivePath(raw_name.to_owned()));
    }

    for segment in normalized.split('/') {
        if segment == ".." {
            return Err(ToolError::UnsafeArchivePath(raw_name.to_owned()));
        }
    }

    for comp in Path::new(&normalized).components() {
        match comp {
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(ToolError::UnsafeArchivePath(raw_name.to_owned()));
            }
            Component::CurDir | Component::Normal(_) => {}
        }
    }

    Ok(())
}

/// Arşiv (`.zip`, `.tar.gz`, `.tar.xz`) içindeki tüm girişleri path traversal'a karşı
/// tarar; istenen ikili dosyaları sabit klasör adına bağlı kalmadan **dosya adına göre
/// özyinelemeli** bularak `dest_dir` altına `.tmp` → `chmod 0o755` → atomik rename ile kurar.
pub fn extract_binaries_by_name(
    archive_path: &Path,
    kind: ArchiveKind,
    target_names: &[&str],
    dest_dir: &Path,
) -> Result<HashMap<String, PathBuf>, ToolError> {
    fs::create_dir_all(dest_dir)?;

    let wanted: HashSet<String> = target_names.iter().map(|s| (*s).to_owned()).collect();
    let mut staged_files: Vec<(String, PathBuf, PathBuf)> = Vec::new();

    let extract_result = match kind {
        ArchiveKind::Zip => extract_from_zip(archive_path, &wanted, dest_dir, &mut staged_files),
        ArchiveKind::TarGz => {
            let file = File::open(archive_path)?;
            let decoder = GzDecoder::new(BufReader::new(file));
            extract_from_tar(decoder, &wanted, dest_dir, &mut staged_files)
        }
        ArchiveKind::TarXz => {
            let file = File::open(archive_path)?;
            let decoder = XzDecoder::new(BufReader::new(file));
            extract_from_tar(decoder, &wanted, dest_dir, &mut staged_files)
        }
    };

    if let Err(err) = extract_result {
        cleanup_staged(&staged_files);
        return Err(err);
    }

    // İstenen tüm ikililerin bulunduğunu doğrula.
    let found_names: HashSet<&str> = staged_files.iter().map(|(n, _, _)| n.as_str()).collect();
    for expected in target_names {
        if !found_names.contains(*expected) {
            cleanup_staged(&staged_files);
            return Err(ToolError::BinaryNotFoundInArchive {
                binary: (*expected).to_owned(),
            });
        }
    }

    // Her çıkarılan ikiliye Unix'te `0o755` verip atomik olarak son adına taşı.
    let mut installed = HashMap::with_capacity(staged_files.len());
    for (name, tmp_path, final_path) in &staged_files {
        if let Err(err) = set_executable_permissions(tmp_path)
            .and_then(|()| atomic_rename_with_retry(tmp_path, final_path))
        {
            cleanup_staged(&staged_files);
            return Err(ToolError::Io(err));
        }
        installed.insert(name.clone(), final_path.clone());
    }

    Ok(installed)
}

fn extract_from_zip(
    archive_path: &Path,
    wanted: &HashSet<String>,
    dest_dir: &Path,
    staged_files: &mut Vec<(String, PathBuf, PathBuf)>,
) -> Result<(), ToolError> {
    let file = File::open(archive_path)?;
    let mut archive = ZipArchive::new(BufReader::new(file))
        .map_err(|e| ToolError::Archive(format!("zip açılamadı: {e}")))?;

    let mut matched_indices: Vec<(usize, String)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    // İlk geçiş: TÜM girişleri path traversal'a karşı denetle.
    for idx in 0..archive.len() {
        let entry = archive
            .by_index(idx)
            .map_err(|e| ToolError::Archive(format!("zip girişi okunamadı: {e}")))?;
        let raw_name = entry
            .name()
            .map_err(|e| ToolError::Archive(format!("zip dosya adı okunamadı: {e}")))?
            .into_owned();
        validate_archive_entry_path(&raw_name)?;
        if entry.enclosed_name().is_none() {
            return Err(ToolError::UnsafeArchivePath(raw_name));
        }

        if entry.is_dir() || entry.is_symlink() {
            continue;
        }

        if let Some(base) = file_name_from_archive_path(&raw_name)
            && wanted.contains(base)
            && seen.insert(base.to_owned())
        {
            matched_indices.push((idx, base.to_owned()));
        }
    }

    // İkinci geçiş: Güvenliği onaylanan arşivin eşleşen dosyalarını `.tmp` olarak çıkar.
    for (idx, binary_name) in matched_indices {
        let mut entry = archive
            .by_index(idx)
            .map_err(|e| ToolError::Archive(format!("zip girişi çıkarılamadı: {e}")))?;
        let final_path = dest_dir.join(&binary_name);
        let tmp_path = temp_path_for(&final_path);
        write_reader_to_file(&mut entry, &tmp_path)?;
        staged_files.push((binary_name, tmp_path, final_path));
    }

    Ok(())
}

fn extract_from_tar<R: Read>(
    reader: R,
    wanted: &HashSet<String>,
    dest_dir: &Path,
    staged_files: &mut Vec<(String, PathBuf, PathBuf)>,
) -> Result<(), ToolError> {
    let mut archive = TarArchive::new(reader);
    let entries = archive
        .entries()
        .map_err(|e| ToolError::Archive(format!("tar girişleri okunamadı: {e}")))?;

    let mut seen: HashSet<String> = HashSet::new();

    for entry_res in entries {
        let mut entry =
            entry_res.map_err(|e| ToolError::Archive(format!("tar girişi bozuk: {e}")))?;

        let raw_path = entry
            .path()
            .map_err(|e| ToolError::Archive(format!("tar yolu okunamadı: {e}")))?;
        let raw_str = raw_path.to_string_lossy().into_owned();
        validate_archive_entry_path(&raw_str)?;

        let entry_type = entry.header().entry_type();
        if !entry_type.is_file() {
            continue;
        }

        if let Some(base) = file_name_from_archive_path(&raw_str)
            && wanted.contains(base)
            && seen.insert(base.to_owned())
        {
            let final_path = dest_dir.join(base);
            let tmp_path = temp_path_for(&final_path);
            write_reader_to_file(&mut entry, &tmp_path)?;
            staged_files.push((base.to_owned(), tmp_path, final_path));
        }
    }

    Ok(())
}

fn file_name_from_archive_path(raw: &str) -> Option<&str> {
    let normalized = raw.trim_end_matches(['/', '\\']);
    let name = normalized.rsplit(['/', '\\']).next()?;
    if name.is_empty() || name == "." || name == ".." {
        None
    } else {
        Some(name)
    }
}

fn write_reader_to_file<R: Read>(reader: &mut R, dst: &Path) -> Result<(), ToolError> {
    let mut out = File::create(dst)?;
    io::copy(reader, &mut out)?;
    out.flush()?;
    out.sync_all()?;
    Ok(())
}

fn cleanup_staged(staged_files: &[(String, PathBuf, PathBuf)]) {
    for (_, tmp_path, _) in staged_files {
        let _ = fs::remove_file(tmp_path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use tar::Builder as TarBuilder;
    use xz2::write::XzEncoder;
    use zip::write::SimpleFileOptions;

    fn make_tar_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut tar_buf = Vec::new();
        {
            let mut builder = TarBuilder::new(&mut tar_buf);
            for (path, data) in entries {
                let mut header = tar::Header::new_gnu();
                header.set_size(data.len() as u64);
                header.set_mode(0o644);
                header.set_cksum();
                builder
                    .append_data(&mut header, *path, *data)
                    .expect("tar append");
            }
            builder.finish().expect("tar finish");
        }
        tar_buf
    }

    #[test]
    fn path_traversal_entries_are_rejected() {
        assert!(validate_archive_entry_path("../evil").is_err());
        assert!(validate_archive_entry_path("a/b/../../evil").is_err());
        assert!(validate_archive_entry_path("/etc/passwd").is_err());
        assert!(validate_archive_entry_path("..\\evil.exe").is_err());
        assert!(validate_archive_entry_path("C:\\Windows\\system32\\cmd.exe").is_err());
        assert!(validate_archive_entry_path("ffmpeg-latest/bin/ffmpeg").is_ok());
    }

    #[test]
    fn zip_recursive_extraction_and_path_traversal_rejection() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let zip_path = tmp.path().join("deno.zip");
        {
            let f = File::create(&zip_path).expect("zip create");
            let mut writer = zip::ZipWriter::new(f);
            writer
                .start_file("nested/deep/dir/deno", SimpleFileOptions::default())
                .expect("start_file");
            writer.write_all(b"deno-binary-bytes").expect("write");
            writer.finish().expect("finish");
        }

        let dest = tmp.path().join("bin");
        let installed = extract_binaries_by_name(&zip_path, ArchiveKind::Zip, &["deno"], &dest)
            .expect("zip özyinelemeli çıkarma başarılı olmalı");
        assert_eq!(
            fs::read(&installed["deno"]).expect("read"),
            b"deno-binary-bytes"
        );

        // Path traversal içeren zip kesinlikle reddedilmeli ve hedef dizinde dosya kalmamalı.
        let evil_zip = tmp.path().join("evil.zip");
        {
            let f = File::create(&evil_zip).expect("evil zip create");
            let mut writer = zip::ZipWriter::new(f);
            writer
                .start_file("nested/deno", SimpleFileOptions::default())
                .expect("start");
            writer.write_all(b"ok").expect("write");
            writer
                .start_file("../../escape.sh", SimpleFileOptions::default())
                .expect("start evil");
            writer.write_all(b"bad").expect("write");
            writer.finish().expect("finish");
        }
        let evil_dest = tmp.path().join("evil_bin");
        let err = extract_binaries_by_name(&evil_zip, ArchiveKind::Zip, &["deno"], &evil_dest)
            .expect_err("path traversal içeren zip reddedilmeli");
        assert!(matches!(err, ToolError::UnsafeArchivePath(_)));
        assert!(!evil_dest.join("deno").exists());
    }

    #[test]
    fn tar_gz_and_tar_xz_recursive_extraction_work() {
        let tmp = tempfile::tempdir().expect("tempdir");

        // .tar.gz (N_m3u8DL-RE)
        let gz_path = tmp.path().join("re.tar.gz");
        {
            let tar_bytes = make_tar_bytes(&[("N_m3u8DL-RE_v0.6.0/N_m3u8DL-RE", b"re-binary")]);
            let f = File::create(&gz_path).expect("gz create");
            let mut enc = GzEncoder::new(f, Compression::default());
            enc.write_all(&tar_bytes).expect("write");
            enc.finish().expect("finish");
        }
        let dest_gz = tmp.path().join("bin_gz");
        let res_gz =
            extract_binaries_by_name(&gz_path, ArchiveKind::TarGz, &["N_m3u8DL-RE"], &dest_gz)
                .expect("tar.gz çıkarılmalı");
        assert_eq!(
            fs::read(&res_gz["N_m3u8DL-RE"]).expect("read"),
            b"re-binary"
        );

        // .tar.xz (ffmpeg + ffprobe)
        let xz_path = tmp.path().join("ffmpeg.tar.xz");
        {
            let tar_bytes = make_tar_bytes(&[
                ("ffmpeg-master-latest-linux64-gpl/bin/ffmpeg", b"ffmpeg-bin"),
                (
                    "ffmpeg-master-latest-linux64-gpl/bin/ffprobe",
                    b"ffprobe-bin",
                ),
            ]);
            let f = File::create(&xz_path).expect("xz create");
            let mut enc = XzEncoder::new(f, 1);
            enc.write_all(&tar_bytes).expect("write");
            enc.finish().expect("finish");
        }
        let dest_xz = tmp.path().join("bin_xz");
        let res_xz = extract_binaries_by_name(
            &xz_path,
            ArchiveKind::TarXz,
            &["ffmpeg", "ffprobe"],
            &dest_xz,
        )
        .expect("tar.xz çıkarılmalı");
        assert_eq!(fs::read(&res_xz["ffmpeg"]).expect("read"), b"ffmpeg-bin");
        assert_eq!(fs::read(&res_xz["ffprobe"]).expect("read"), b"ffprobe-bin");

        // .tar.gz path traversal reddi
        let evil_gz = tmp.path().join("evil.tar.gz");
        {
            let mut tar_buf = Vec::new();
            {
                let mut builder = TarBuilder::new(&mut tar_buf);
                let data = b"evil";
                let mut header = tar::Header::new_gnu();
                header.set_size(data.len() as u64);
                header.set_mode(0o644);
                // Ham path traversal yolunu doğrudan başlığa yaz.
                header.as_gnu_mut().expect("gnu header").name[..10].copy_from_slice(b"../evil.sh");
                header.set_cksum();
                builder.append(&header, &data[..]).expect("append evil tar");
                builder.finish().expect("finish");
            }
            let f = File::create(&evil_gz).expect("evil gz create");
            let mut enc = GzEncoder::new(f, Compression::default());
            enc.write_all(&tar_buf).expect("write");
            enc.finish().expect("finish");
        }
        let evil_dest = tmp.path().join("evil_gz_bin");
        let err =
            extract_binaries_by_name(&evil_gz, ArchiveKind::TarGz, &["N_m3u8DL-RE"], &evil_dest)
                .expect_err("path traversal içeren tar.gz reddedilmeli");
        assert!(matches!(err, ToolError::UnsafeArchivePath(_)));
    }
}
