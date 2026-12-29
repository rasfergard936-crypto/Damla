#![forbid(unsafe_code)]

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use sha2::{Digest, Sha256};

use super::ToolError;

/// Verilen dizgenin tam olarak 64 ASCII onaltılık karakter olduğunu doğrular
/// ve küçük harfe normalize eder.
pub fn validate_sha256_hex(raw: &str) -> Result<String, ToolError> {
    let trimmed = raw.trim().trim_start_matches('\u{feff}');
    if trimmed.len() != 64 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(ToolError::InvalidChecksumFormat(format!(
            "geçersiz SHA-256 özeti (uzunluk: {})",
            trimmed.len()
        )));
    }
    Ok(trimmed.to_ascii_lowercase())
}

/// Dosyanın SHA-256 özetini düşük bellek tüketimli akış okuyucuyla hesaplar.
pub fn sha256_file(path: &Path) -> Result<String, ToolError> {
    let file = File::open(path)?;
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];

    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }

    Ok(hex::encode(hasher.finalize()))
}

/// Dosyanın SHA-256 özetini beklenen 64-hex değerle karşılaştırır.
pub fn verify_file_sha256(path: &Path, expected_hex: &str) -> Result<String, ToolError> {
    let expected = validate_sha256_hex(expected_hex)?;
    let actual = sha256_file(path)?;
    if actual != expected {
        return Err(ToolError::ChecksumMismatch {
            file: path.to_path_buf(),
            expected,
            actual,
        });
    }
    Ok(actual)
}

/// Çok satırlı Unix `SHA2-256SUMS` / `checksums.sha256` dosyasından hedef dosya adına
/// karşılık gelen SHA-256 özetini ayrıştırır (`<64-hex>  <dosya>` veya `<64-hex> *<dosya>`).
pub fn parse_sha256sums_for_file(
    content: &str,
    target_filename: &str,
) -> Result<String, ToolError> {
    let cleaned = content.trim_start_matches('\u{feff}');
    for line in cleaned.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }

        let mut parts = trimmed.splitn(2, char::is_whitespace);
        let Some(hash_part) = parts.next() else {
            continue;
        };
        let Some(rest) = parts.next() else {
            continue;
        };

        let file_part = rest.trim().trim_start_matches('*');
        let normalized = normalize_checksum_filename(file_part);
        if normalized == target_filename {
            return validate_sha256_hex(hash_part);
        }
    }

    Err(ToolError::ChecksumEntryNotFound {
        filename: target_filename.to_owned(),
    })
}

/// Deno `.zip.sha256sum` dosyalarını ayrıştırır.
/// Hem Unix formatını (`<64-hex>  <dosya>` veya `<64-hex> *<dosya>`),
/// hem de Windows PowerShell `Get-FileHash` çıktısını (`Hash : <64-hex>`) destekler.
pub fn parse_deno_checksum(
    content: &str,
    expected_filename: Option<&str>,
) -> Result<String, ToolError> {
    let cleaned = content.trim_start_matches('\u{feff}');

    // 1) Windows PowerShell `Get-FileHash` çıktısı:
    //    Algorithm : SHA256
    //    Hash      : A450F28D...
    //    Path      : C:\...\deno-x86_64-pc-windows-msvc.zip
    let mut ps_algorithm: Option<String> = None;
    let mut ps_hash: Option<String> = None;
    let mut ps_path: Option<String> = None;
    let mut in_ps_path = false;

    for line in cleaned.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            in_ps_path = false;
            continue;
        }
        // PowerShell `Format-List`, 80 sütunu aşan `Path` değerlerini girintili devam satırına sarabilir.
        if in_ps_path && line.starts_with(char::is_whitespace) && !trimmed.contains(':') {
            if let Some(path_buf) = ps_path.as_mut() {
                path_buf.push_str(trimmed);
            }
            continue;
        }
        if let Some((key, value)) = trimmed.split_once(':') {
            let key_lower = key.trim().to_ascii_lowercase();
            let val = value.trim();
            in_ps_path = false;
            match key_lower.as_str() {
                "algorithm" => ps_algorithm = Some(val.to_ascii_uppercase()),
                "hash" => ps_hash = Some(val.to_owned()),
                "path" => {
                    ps_path = Some(val.to_owned());
                    in_ps_path = true;
                }
                _ => {}
            }
        } else {
            in_ps_path = false;
        }
    }

    if let Some(hash_val) = ps_hash {
        if let Some(alg) = ps_algorithm
            && alg != "SHA256"
        {
            return Err(ToolError::InvalidChecksumFormat(format!(
                "beklenmeyen hash algoritması: {alg}"
            )));
        }
        if let (Some(expected), Some(path_val)) = (expected_filename, ps_path.as_deref()) {
            let file_name = normalize_checksum_filename(path_val);
            if !file_name.eq_ignore_ascii_case(expected) {
                return Err(ToolError::ChecksumEntryNotFound {
                    filename: expected.to_owned(),
                });
            }
        }
        return validate_sha256_hex(&hash_val);
    }

    // 2) Unix `sha256sum` çıktısı (`<64-hex>  <dosya>` / `<64-hex> *<dosya>` / salt `<64-hex>`).
    for line in cleaned.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }

        let mut parts = trimmed.splitn(2, char::is_whitespace);
        let Some(hash_part) = parts.next() else {
            continue;
        };

        if let Some(rest) = parts.next() {
            let file_part = rest.trim().trim_start_matches('*');
            if let Some(expected) = expected_filename {
                let normalized = normalize_checksum_filename(file_part);
                if !normalized.eq_ignore_ascii_case(expected) {
                    continue;
                }
            }
            return validate_sha256_hex(hash_part);
        } else {
            return validate_sha256_hex(hash_part);
        }
    }

    Err(ToolError::InvalidChecksumFormat(
        "geçerli Deno SHA-256 özeti bulunamadı".to_owned(),
    ))
}

/// GitHub Releases API asset `digest` alanını (`sha256:<64-hex>`) ayrıştırır.
pub fn parse_github_digest(digest: Option<&str>) -> Result<String, ToolError> {
    let raw = digest
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            ToolError::InvalidChecksumFormat("GitHub asset digest alanı eksik".to_owned())
        })?;

    let (prefix, hex_part) = raw.split_once(':').ok_or_else(|| {
        ToolError::InvalidChecksumFormat(format!("geçersiz GitHub digest biçimi: {raw}"))
    })?;

    if !prefix.eq_ignore_ascii_case("sha256") {
        return Err(ToolError::InvalidChecksumFormat(format!(
            "desteklenmeyen GitHub digest algoritması: {prefix}"
        )));
    }

    validate_sha256_hex(hex_part)
}

fn normalize_checksum_filename(raw: &str) -> &str {
    let stripped = raw
        .trim()
        .trim_start_matches("./")
        .trim_start_matches(".\\");
    stripped.rsplit(['/', '\\']).next().unwrap_or(stripped)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_HEX_LOWER: &str =
        "8ce63c0f2940d01c56d01c24669876398f2308ace98791f0648e882e09cb2b63";
    const SAMPLE_HEX_UPPER: &str =
        "A450F28DE01BCAD49005EB4A1963883E871C19A0A1F642292882E5D079F3482D";

    #[test]
    fn deno_parser_supports_unix_two_space_and_asterisk_formats() {
        let unix_standard = format!("{SAMPLE_HEX_LOWER}  deno-x86_64-unknown-linux-gnu.zip\n");
        let parsed = parse_deno_checksum(&unix_standard, Some("deno-x86_64-unknown-linux-gnu.zip"))
            .expect("Unix sha256sum ayrıştırılmalı");
        assert_eq!(parsed, SAMPLE_HEX_LOWER);

        let unix_binary_flag = format!("{SAMPLE_HEX_UPPER} *deno-x86_64-unknown-linux-gnu.zip\n");
        let parsed_bin =
            parse_deno_checksum(&unix_binary_flag, Some("deno-x86_64-unknown-linux-gnu.zip"))
                .expect("Unix binary (*) sha256sum ayrıştırılmalı");
        assert_eq!(parsed_bin, SAMPLE_HEX_UPPER.to_ascii_lowercase());
    }

    #[test]
    fn deno_parser_supports_windows_powershell_get_filehash_format() {
        let ps_output = format!(
            "\u{feff}\r\nAlgorithm : SHA256\r\nHash      : {SAMPLE_HEX_UPPER}\r\nPath      : C:\\a\\deno\\deno\\target\\release\\deno-x86_64-pc-windows-msvc.zip\r\n\r\n"
        );
        let parsed = parse_deno_checksum(&ps_output, Some("deno-x86_64-pc-windows-msvc.zip"))
            .expect("Windows PowerShell Get-FileHash çıktısı ayrıştırılmalı");
        assert_eq!(parsed, SAMPLE_HEX_UPPER.to_ascii_lowercase());

        // Küçük harf ve düzensiz boşluk toleransı.
        let ps_loose = format!("  hash  :   {SAMPLE_HEX_LOWER}   \n");
        let parsed_loose = parse_deno_checksum(&ps_loose, None).expect("gevşek Hash satırı");
        assert_eq!(parsed_loose, SAMPLE_HEX_LOWER);

        // PowerShell 80 sütun sarmalı uzun Path satırı.
        let ps_wrapped = format!(
            "Algorithm : SHA256\r\nHash      : {SAMPLE_HEX_UPPER}\r\nPath      : C:\\very\\long\\runner\\path\\deno-x86_64-\r\n            pc-windows-msvc.zip\r\n"
        );
        let parsed_wrapped =
            parse_deno_checksum(&ps_wrapped, Some("deno-x86_64-pc-windows-msvc.zip"))
                .expect("sarmalı PowerShell Path çıktısı ayrıştırılmalı");
        assert_eq!(parsed_wrapped, SAMPLE_HEX_UPPER.to_ascii_lowercase());
    }

    #[test]
    fn deno_parser_rejects_short_long_non_hex_and_wrong_algorithm() {
        // 63 karakter (kısa)
        assert!(parse_deno_checksum(&format!("{}  deno.zip", "a".repeat(63)), None).is_err());
        // 65 karakter (uzun)
        assert!(parse_deno_checksum(&format!("{}  deno.zip", "a".repeat(65)), None).is_err());
        // Hex dışı karakter ('z')
        assert!(parse_deno_checksum(&format!("{}z  deno.zip", "a".repeat(63)), None).is_err());
        // Boş girdi
        assert!(parse_deno_checksum("   \r\n  ", None).is_err());
        // Yanlış algoritma (SHA1)
        let wrong_alg = format!("Algorithm : SHA1\r\nHash : {SAMPLE_HEX_LOWER}\r\n");
        assert!(parse_deno_checksum(&wrong_alg, None).is_err());
        // Yanlış dosya adı
        let wrong_path = format!(
            "Algorithm : SHA256\r\nHash : {SAMPLE_HEX_UPPER}\r\nPath : C:\\denort-x86_64-pc-windows-msvc.zip\r\n"
        );
        assert!(parse_deno_checksum(&wrong_path, Some("deno-x86_64-pc-windows-msvc.zip")).is_err());
    }

    #[test]
    fn sha256sums_finds_exact_target_entry() {
        let sums = format!(
            "64dc23fcd1838b1c085d20b4e60c63add7d8847f93348f58f28dc91ddf9a07cf  yt-dlp\n\
             {SAMPLE_HEX_LOWER}  yt-dlp_linux\n\
             {SAMPLE_HEX_UPPER}  yt-dlp.exe\n"
        );
        assert_eq!(
            parse_sha256sums_for_file(&sums, "yt-dlp_linux").expect("linux hash"),
            SAMPLE_HEX_LOWER
        );
        assert_eq!(
            parse_sha256sums_for_file(&sums, "yt-dlp.exe").expect("win hash"),
            SAMPLE_HEX_UPPER.to_ascii_lowercase()
        );
        assert!(parse_sha256sums_for_file(&sums, "missing.bin").is_err());
    }

    #[test]
    fn github_digest_validation() {
        let valid = format!("sha256:{SAMPLE_HEX_UPPER}");
        assert_eq!(
            parse_github_digest(Some(&valid)).expect("geçerli digest"),
            SAMPLE_HEX_UPPER.to_ascii_lowercase()
        );
        assert!(parse_github_digest(None).is_err());
        assert!(parse_github_digest(Some("")).is_err());
        assert!(parse_github_digest(Some("md5:d41d8cd98f00b204e9800998ecf8427e")).is_err());
        assert!(parse_github_digest(Some("sha256:1234")).is_err());
    }
}
