#![forbid(unsafe_code)]

use std::path::{Component, Path};

use serde::Deserialize;

use super::checksum::parse_github_digest;
use super::{TargetPlatform, ToolError};

#[derive(Debug, Clone, Deserialize)]
pub struct GitHubRelease {
    pub tag_name: String,
    pub assets: Vec<GitHubAsset>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct GitHubAsset {
    pub name: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub digest: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectedReleaseAsset {
    pub tag_name: String,
    pub name: String,
    pub download_url: String,
    pub sha256: String,
}

/// `nilaoda/N_m3u8DL-RE` GitHub `releases/latest` yanıtından hedef platform için
/// uygun varlığı seçer ve `digest` (`sha256:<64-hex>`) alanını doğrular.
/// - Linux: `linux-x64` ve `.tar.gz` içerir; `musl`, `arm64`, `aarch64`, `android` dışlanır.
/// - Windows: `win-x64` ve `.zip` içerir; `arm64`, `aarch64`, `x86` dışlanır.
pub fn select_nm3u8dl_asset(
    release: &GitHubRelease,
    platform: TargetPlatform,
) -> Result<SelectedReleaseAsset, ToolError> {
    let matched = release.assets.iter().find(|asset| {
        let lower = asset.name.to_ascii_lowercase();
        match platform {
            TargetPlatform::LinuxX64 => {
                lower.contains("linux-x64")
                    && lower.ends_with(".tar.gz")
                    && !lower.contains("musl")
                    && !lower.contains("arm64")
                    && !lower.contains("aarch64")
                    && !lower.contains("android")
            }
            TargetPlatform::WindowsX64 => {
                lower.contains("win-x64")
                    && lower.ends_with(".zip")
                    && !lower.contains("arm64")
                    && !lower.contains("aarch64")
                    && !lower.contains("x86")
            }
        }
    });

    let asset = matched.ok_or(ToolError::ReleaseAssetNotFound {
        tool: "N_m3u8DL-RE",
        platform,
    })?;

    validate_single_asset_filename(&asset.name)?;
    let sha256 = parse_github_digest(asset.digest.as_deref())?;

    Ok(SelectedReleaseAsset {
        tag_name: release.tag_name.clone(),
        name: asset.name.clone(),
        download_url: asset.browser_download_url.clone(),
        sha256,
    })
}

fn validate_single_asset_filename(name: &str) -> Result<(), ToolError> {
    if name.is_empty()
        || name.contains('/')
        || name.contains('\\')
        || name.contains('\0')
        || name.contains("..")
    {
        return Err(ToolError::UnsafeArchivePath(name.to_owned()));
    }
    let mut components = Path::new(name).components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(_)), None) => Ok(()),
        _ => Err(ToolError::UnsafeArchivePath(name.to_owned())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINUX_HASH: &str = "2ebcd450594a08c0de0bcd502a80c5d3f89a702a0fa6604199527bb8d6eee4db";
    const WIN_HASH: &str = "3825fd42ee502f98a9378f6fdddb2f7822709f521806214f466db6935c950f1a";

    fn sample_release() -> GitHubRelease {
        GitHubRelease {
            tag_name: "v0.6.0-beta".to_owned(),
            assets: vec![
                GitHubAsset {
                    name: "N_m3u8DL-RE_v0.6.0-beta_linux-x64-musl_20260629.tar.gz".to_owned(),
                    browser_download_url: "https://example.test/musl.tar.gz".to_owned(),
                    digest: Some(format!("sha256:{}", "1".repeat(64))),
                },
                GitHubAsset {
                    name: "N_m3u8DL-RE_v0.6.0-beta_linux-musl-x64_20260629.tar.gz".to_owned(),
                    browser_download_url: "https://example.test/musl2.tar.gz".to_owned(),
                    digest: Some(format!("sha256:{}", "6".repeat(64))),
                },
                GitHubAsset {
                    name: "N_m3u8DL-RE_v0.6.0-beta_linux-arm64_20260629.tar.gz".to_owned(),
                    browser_download_url: "https://example.test/arm64.tar.gz".to_owned(),
                    digest: Some(format!("sha256:{}", "2".repeat(64))),
                },
                GitHubAsset {
                    name: "N_m3u8DL-RE_v0.6.0-beta_linux-x64-aarch64_20260629.tar.gz".to_owned(),
                    browser_download_url: "https://example.test/aarch64.tar.gz".to_owned(),
                    digest: Some(format!("sha256:{}", "7".repeat(64))),
                },
                GitHubAsset {
                    name: "N_m3u8DL-RE_v0.6.0-beta_linux-x64-android_20260629.tar.gz".to_owned(),
                    browser_download_url: "https://example.test/android.tar.gz".to_owned(),
                    digest: Some(format!("sha256:{}", "3".repeat(64))),
                },
                GitHubAsset {
                    name: "N_m3u8DL-RE_v0.6.0-beta_linux-x64_20260629.tar.gz".to_owned(),
                    browser_download_url: "https://example.test/linux-x64.tar.gz".to_owned(),
                    digest: Some(format!("sha256:{LINUX_HASH}")),
                },
                GitHubAsset {
                    name: "N_m3u8DL-RE_v0.6.0-beta_win-arm64_20260629.zip".to_owned(),
                    browser_download_url: "https://example.test/win-arm64.zip".to_owned(),
                    digest: Some(format!("sha256:{}", "4".repeat(64))),
                },
                GitHubAsset {
                    name: "N_m3u8DL-RE_v0.6.0-beta_win-NT6.0-x86_20260629.zip".to_owned(),
                    browser_download_url: "https://example.test/win-x86.zip".to_owned(),
                    digest: Some(format!("sha256:{}", "5".repeat(64))),
                },
                GitHubAsset {
                    name: "N_m3u8DL-RE_v0.6.0-beta_win-x64_20260629.zip".to_owned(),
                    browser_download_url: "https://example.test/win-x64.zip".to_owned(),
                    digest: Some(format!("sha256:{WIN_HASH}")),
                },
            ],
        }
    }

    #[test]
    fn linux_selector_excludes_musl_arm64_android_and_picks_x64_targz() {
        let release = sample_release();
        let selected = select_nm3u8dl_asset(&release, TargetPlatform::LinuxX64)
            .expect("linux-x64 varlığı seçilmeli");
        assert_eq!(
            selected.name,
            "N_m3u8DL-RE_v0.6.0-beta_linux-x64_20260629.tar.gz"
        );
        assert_eq!(selected.sha256, LINUX_HASH);
    }

    #[test]
    fn windows_selector_picks_win_x64_zip() {
        let release = sample_release();
        let selected = select_nm3u8dl_asset(&release, TargetPlatform::WindowsX64)
            .expect("win-x64 varlığı seçilmeli");
        assert_eq!(
            selected.name,
            "N_m3u8DL-RE_v0.6.0-beta_win-x64_20260629.zip"
        );
        assert_eq!(selected.sha256, WIN_HASH);
    }

    #[test]
    fn missing_or_invalid_digest_is_rejected() {
        let release = GitHubRelease {
            tag_name: "v0.6.0-beta".to_owned(),
            assets: vec![GitHubAsset {
                name: "N_m3u8DL-RE_v0.6.0-beta_linux-x64_20260629.tar.gz".to_owned(),
                browser_download_url: "https://example.test/linux-x64.tar.gz".to_owned(),
                digest: None,
            }],
        };
        assert!(select_nm3u8dl_asset(&release, TargetPlatform::LinuxX64).is_err());
    }

    #[test]
    fn path_traversal_asset_name_is_rejected() {
        let release = GitHubRelease {
            tag_name: "v0.6.0-beta".to_owned(),
            assets: vec![GitHubAsset {
                name: "../../evil_linux-x64_20260629.tar.gz".to_owned(),
                browser_download_url: "https://example.test/evil.tar.gz".to_owned(),
                digest: Some(format!("sha256:{LINUX_HASH}")),
            }],
        };
        let err = select_nm3u8dl_asset(&release, TargetPlatform::LinuxX64)
            .expect_err("path traversal içeren asset adı reddedilmeli");
        assert!(matches!(err, ToolError::UnsafeArchivePath(_)));
    }
}
