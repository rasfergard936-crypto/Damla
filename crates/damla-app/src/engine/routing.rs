#![forbid(unsafe_code)]

use damla_shared::{DownloadRoute, InlineManifest, UserErrorCode};
use reqwest::Url;

/// Gelen bağlantı ve isteğe bağlı inline manifest bilgisine göre Rota 1 (`StreamManifest`)
/// veya Rota 2 (`WebMedia`) kararını verir.
pub fn select_route(
    raw_url: &str,
    inline_manifest: Option<&InlineManifest>,
) -> Result<DownloadRoute, UserErrorCode> {
    if inline_manifest.is_some() {
        return Ok(DownloadRoute::StreamManifest);
    }

    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return Err(UserErrorCode::InvalidUrl);
    }

    if is_blob_url(trimmed) {
        return Ok(DownloadRoute::StreamManifest);
    }

    let parsed = Url::parse(trimmed).map_err(|_| UserErrorCode::InvalidUrl)?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err(UserErrorCode::InvalidUrl);
    }

    if is_stream_manifest_path(parsed.path()) {
        Ok(DownloadRoute::StreamManifest)
    } else {
        Ok(DownloadRoute::WebMedia)
    }
}

/// URL'nin geçerli bir `http://` veya `https://` adresi olup olmadığını doğrular.
pub fn is_valid_http_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    let Ok(parsed) = Url::parse(trimmed) else {
        return false;
    };
    matches!(parsed.scheme(), "http" | "https") && parsed.host_str().is_some()
}

pub fn is_blob_url(raw: &str) -> bool {
    raw.trim().to_ascii_lowercase().starts_with("blob:")
}

/// Rota 1 (`N_m3u8DL-RE`) başarısız olduğunda (DRM hariç) Rota 2 (`yt-dlp`) için
/// yalnızca geçerli bir `http(s)://` URL (`source_url` veya `page_url`) seçer.
///
/// Saf yerel `blob:` girdileri için `None` döndürür; `blob:` asla `yt-dlp`'ye yollanmaz.
pub fn resolve_route2_fallback_url(source_url: &str, page_url: Option<&str>) -> Option<String> {
    if is_valid_http_url(source_url) {
        return Some(source_url.trim().to_owned());
    }
    if let Some(page) = page_url
        && is_valid_http_url(page)
    {
        return Some(page.trim().to_owned());
    }
    None
}

fn is_stream_manifest_path(path: &str) -> bool {
    let lower = path.trim_end_matches('/').to_ascii_lowercase();
    lower.ends_with(".m3u8")
        || lower.ends_with(".mpd")
        || lower.ends_with(".ism")
        || lower.ends_with(".ism/manifest")
        || lower.ends_with(".isml/manifest")
}

#[cfg(test)]
mod tests {
    use super::*;
    use damla_shared::ManifestKind;

    #[test]
    fn route_selection_distinguishes_stream_manifests_blob_and_web_urls() {
        assert_eq!(
            select_route("https://cdn.example.com/live/master.m3u8?token=abc", None),
            Ok(DownloadRoute::StreamManifest)
        );
        assert_eq!(
            select_route("https://cdn.example.com/dash/video.MPD", None),
            Ok(DownloadRoute::StreamManifest)
        );
        assert_eq!(
            select_route("https://cdn.example.com/smooth/video.ism/Manifest", None),
            Ok(DownloadRoute::StreamManifest)
        );
        assert_eq!(
            select_route("blob:https://site.example/550e8400-e29b", None),
            Ok(DownloadRoute::StreamManifest)
        );
        assert_eq!(
            select_route(
                "https://example.com/watch?v=123",
                Some(&InlineManifest {
                    content: "#EXTM3U\n".to_owned(),
                    kind: ManifestKind::M3u8,
                    base_url: None,
                })
            ),
            Ok(DownloadRoute::StreamManifest)
        );
        assert_eq!(
            select_route("https://www.youtube.com/watch?v=dQw4w9WgXcQ", None),
            Ok(DownloadRoute::WebMedia)
        );
        assert_eq!(
            select_route("https://cdn.example.com/files/clip.mp4", None),
            Ok(DownloadRoute::WebMedia)
        );
        assert_eq!(
            select_route("ftp://example.com/file.mp4", None),
            Err(UserErrorCode::InvalidUrl)
        );
        assert_eq!(select_route("", None), Err(UserErrorCode::InvalidUrl));
    }

    #[test]
    fn route2_fallback_url_never_passes_pure_blob_to_yt_dlp() {
        // Saf yerel blob (page_url yok) -> None
        assert_eq!(
            resolve_route2_fallback_url("blob:https://example.com/abc", None),
            None
        );
        // Saf yerel blob + geçersiz page_url -> None
        assert_eq!(
            resolve_route2_fallback_url("blob:null/123", Some("file:///tmp/x.m3u8")),
            None
        );
        // blob + geçerli https page_url -> page_url kullanılır
        assert_eq!(
            resolve_route2_fallback_url(
                "blob:https://example.com/abc",
                Some("https://example.com/watch/123")
            ),
            Some("https://example.com/watch/123".to_owned())
        );
        // http(s) m3u8 kaynağı -> source_url öncelikli
        assert_eq!(
            resolve_route2_fallback_url(
                "https://cdn.example.com/master.m3u8",
                Some("https://example.com/watch/123")
            ),
            Some("https://cdn.example.com/master.m3u8".to_owned())
        );
    }
}
