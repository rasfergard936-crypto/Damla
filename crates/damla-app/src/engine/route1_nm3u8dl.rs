#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};

use damla_shared::{
    EngineErrorClassification, MediaFormat, ParsedProgress, SpeedLimit, SubtitleMode,
    UserErrorCode, VideoQuality, classify_engine_error, is_merging_status_line,
    is_valid_http_header_name, is_valid_http_header_value, parse_nm3u8dl_progress_line,
};
use serde::Deserialize;
use tokio::sync::{mpsc, watch};

use crate::engine::media::JobControlSignal;
use crate::engine::stream_runner::{
    StreamCommandSpec, StreamFraming, StreamRunOutcome, run_streaming_command,
};
use crate::logging::AppLogger;
use crate::platform_process::ProcessRegistry;

/// `N_m3u8DL-RE` (v0.6.0-beta / Spectre.Console) borulanmış stdout üzerinde `TERM=dumb` veya
/// eksik `LINES`/`COLUMNS` ile çalıştığında `LiveRenderable.RemoveRange` (`SIGABRT`) hatasıyla
/// çöker. Sabit sanal konsol boyutları hem Linux hem Windows'ta güvenli çalışma sağlar.
const NM3U8DL_CONSOLE_ENV: &[(&str, &str)] = &[
    ("TERM", "xterm-256color"),
    ("LINES", "40"),
    ("COLUMNS", "160"),
];

/// Canlı akış olayları (orkestratör progress ve durum takibi için).
#[derive(Debug, Clone)]
pub enum RouteLiveEvent {
    Meta(damla_shared::MediaMeta),
    Progress(ParsedProgress),
    Merging,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoTrackInfo {
    pub width: u32,
    pub height: u32,
    pub bandwidth: Option<u64>,
    pub codecs: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamManifestAnalysis {
    pub video_tracks: Vec<VideoTrackInfo>,
    pub has_separate_audio: bool,
    pub has_subtitles: bool,
    pub has_drm_encryption: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoResolutionChoice {
    Exact { width: u32, height: u32 },
    BestFallback,
}

impl VideoResolutionChoice {
    pub fn to_select_video_arg(self) -> String {
        match self {
            Self::Exact { width, height } => format!("res=\"{width}x{height}\":for=best"),
            Self::BestFallback => "best".to_owned(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mp3StreamStrategy {
    /// Ayrı ses akışı mevcut: `-dv ".*" -sa best` ile yalnızca en iyi sesi indir.
    SeparateAudioOnly,
    /// Tek parçalı birleşik (muxed) `.m3u8`: `--auto-select` ile indir, ardından `ffmpeg` ile MP3'e çıkar.
    MuxedAutoSelect,
}

#[derive(Debug, Clone)]
pub struct Route1Params<'a> {
    pub job_id: &'a str,
    pub nm3u8dl_path: &'a Path,
    pub ffmpeg_path: &'a Path,
    pub input: &'a str,
    pub base_url: Option<&'a str>,
    pub headers: &'a [(String, String)],
    pub format: MediaFormat,
    pub quality: VideoQuality,
    pub speed_limit: SpeedLimit,
    pub subtitle_mode: SubtitleMode,
    pub work_dir: &'a Path,
}

#[derive(Debug)]
pub enum Route1Outcome {
    Downloaded {
        output_file: PathBuf,
        needs_mp3_extract: bool,
    },
    Interrupted(JobControlSignal),
    Failed {
        classification: EngineErrorClassification,
        details: String,
    },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RawMetaEntry {
    media_type: Option<String>,
    resolution: Option<String>,
    bandwidth: Option<u64>,
    codecs: Option<String>,
    playlist: Option<RawPlaylist>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RawPlaylist {
    media_init: Option<RawMediaSegment>,
    #[serde(default)]
    media_parts: Vec<RawMediaPart>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RawMediaPart {
    #[serde(default)]
    media_segments: Vec<RawMediaSegment>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RawMediaSegment {
    encrypt_info: Option<RawEncryptInfo>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RawEncryptInfo {
    method: Option<String>,
}

/// `N_m3u8DL-RE` tarafından üretilen `meta.json` dosyasını (UTF-8 BOM temizleyerek) ayrıştırır.
pub fn parse_nm3u8dl_meta_json(raw: &str) -> Result<StreamManifestAnalysis, serde_json::Error> {
    let cleaned = raw.trim_start_matches('\u{feff}').trim();
    let entries: Vec<RawMetaEntry> = serde_json::from_str(cleaned)?;

    let mut video_tracks = Vec::new();
    let mut has_separate_audio = false;
    let mut has_subtitles = false;
    let mut has_drm_encryption = false;

    for entry in entries {
        if let Some(playlist) = &entry.playlist {
            if let Some(method) = playlist
                .media_init
                .as_ref()
                .and_then(|init| init.encrypt_info.as_ref())
                .and_then(|info| info.method.as_deref())
                && is_drm_encryption_method(method)
            {
                has_drm_encryption = true;
            }
            for part in &playlist.media_parts {
                for seg in &part.media_segments {
                    if let Some(method) = seg
                        .encrypt_info
                        .as_ref()
                        .and_then(|info| info.method.as_deref())
                        && is_drm_encryption_method(method)
                    {
                        has_drm_encryption = true;
                    }
                }
            }
        }

        let media_type_upper = entry
            .media_type
            .as_deref()
            .map(|s| s.trim().to_ascii_uppercase())
            .unwrap_or_default();

        match media_type_upper.as_str() {
            "AUDIO" => {
                has_separate_audio = true;
            }
            "SUBTITLES" | "CLOSED-CAPTIONS" => {
                has_subtitles = true;
            }
            "" | "VIDEO" => {
                if let Some(res_str) = entry.resolution.as_deref()
                    && let Some((width, height)) = parse_resolution_pair(res_str)
                {
                    video_tracks.push(VideoTrackInfo {
                        width,
                        height,
                        bandwidth: entry.bandwidth,
                        codecs: entry.codecs,
                    });
                }
            }
            _ => {}
        }
    }

    Ok(StreamManifestAnalysis {
        video_tracks,
        has_separate_audio,
        has_subtitles,
        has_drm_encryption,
    })
}

/// `meta.json` içindeki video akışlarından `height <= target_height` koşulunu sağlayan
/// en yüksek mevcut çözünürlüğü seçer; uygun akış yoksa `BestFallback` (`best`) döndürür.
pub fn select_video_resolution(
    analysis: &StreamManifestAnalysis,
    target_height: u32,
) -> VideoResolutionChoice {
    let best_fit = analysis
        .video_tracks
        .iter()
        .filter(|t| t.height > 0 && t.height <= target_height)
        .max_by_key(|t| (t.height, t.width, t.bandwidth.unwrap_or(0)));

    match best_fit {
        Some(track) => VideoResolutionChoice::Exact {
            width: track.width,
            height: track.height,
        },
        None => VideoResolutionChoice::BestFallback,
    }
}

/// Ses (MP3) modunda `meta.json` analizine göre ayrı ses vs. muxed `.m3u8` stratejisini belirler.
pub fn plan_mp3_strategy(analysis: &StreamManifestAnalysis) -> Mp3StreamStrategy {
    if analysis.has_separate_audio {
        Mp3StreamStrategy::SeparateAudioOnly
    } else {
        Mp3StreamStrategy::MuxedAutoSelect
    }
}

/// `docs/VERIFIED_FLAGS.md` ile doğrulanmış `N_m3u8DL-RE` meta keşif argümanlarını oluşturur.
///
/// Not: `N_m3u8DL-RE` v0.6.0-beta `--no-config` bayrağını desteklemediği (`EXIT=1`) için
/// `docs/VERIFIED_FLAGS.md` sözleşmesine uygun olarak kesinlikle gönderilmez.
pub fn build_meta_discovery_args(params: &Route1Params<'_>) -> Vec<String> {
    let mut args = build_common_args(params);
    args.push("--skip-download".to_owned());
    args.push("--write-meta-json".to_owned());
    args.push("true".to_owned());
    args.push("--auto-select".to_owned());
    args
}

/// `docs/VERIFIED_FLAGS.md` ile doğrulanmış `N_m3u8DL-RE` indirme argümanlarını oluşturur.
pub fn build_download_args(
    params: &Route1Params<'_>,
    resolution_choice: Option<VideoResolutionChoice>,
    mp3_strategy: Option<Mp3StreamStrategy>,
) -> Vec<String> {
    let mut args = build_common_args(params);
    args.push("--check-segments-count".to_owned());
    args.push("-mt".to_owned());

    if let Some(rate) = params.speed_limit.cli_rate_arg() {
        args.push("-R".to_owned());
        args.push(rate.to_owned());
    }

    match params.format {
        MediaFormat::AudioMp3 => {
            match mp3_strategy.unwrap_or(Mp3StreamStrategy::MuxedAutoSelect) {
                Mp3StreamStrategy::SeparateAudioOnly => {
                    args.push("-dv".to_owned());
                    args.push(".*".to_owned());
                    args.push("-sa".to_owned());
                    args.push("best".to_owned());
                }
                Mp3StreamStrategy::MuxedAutoSelect => {
                    args.push("--auto-select".to_owned());
                }
            }
            args.push("--drop-subtitle".to_owned());
            args.push("all".to_owned());
        }
        MediaFormat::VideoMp4 => {
            let sv_expr = resolution_choice
                .unwrap_or(VideoResolutionChoice::BestFallback)
                .to_select_video_arg();
            args.push("-sv".to_owned());
            args.push(sv_expr);
            args.push("-sa".to_owned());
            args.push("best".to_owned());

            match params.subtitle_mode {
                SubtitleMode::Off => {
                    args.push("--drop-subtitle".to_owned());
                    args.push("all".to_owned());
                }
                SubtitleMode::AutoTrEn => {
                    args.push("-ss".to_owned());
                    args.push("lang=\"tr|en\":for=all".to_owned());
                }
            }

            args.push("-M".to_owned());
            args.push("format=mp4:muxer=ffmpeg".to_owned());
        }
    }

    args
}

fn build_common_args(params: &Route1Params<'_>) -> Vec<String> {
    let tmp_dir = params.work_dir.join("tmp");
    let save_dir = params.work_dir.join("out");

    let mut args = vec![
        params.input.to_owned(),
        "--no-ansi-color".to_owned(),
        "--ui-language".to_owned(),
        "en-US".to_owned(),
        "--disable-update-check".to_owned(),
        "--no-log".to_owned(),
        "--ffmpeg-binary-path".to_owned(),
        params.ffmpeg_path.to_string_lossy().into_owned(),
        "--tmp-dir".to_owned(),
        tmp_dir.to_string_lossy().into_owned(),
        "--save-dir".to_owned(),
        save_dir.to_string_lossy().into_owned(),
        "--save-name".to_owned(),
        "media".to_owned(),
    ];

    if let Some(base) = params.base_url.filter(|s| !s.trim().is_empty()) {
        args.push("--base-url".to_owned());
        args.push(base.trim().to_owned());
    }

    for (name, value) in params.headers {
        let trimmed_name = name.trim();
        let trimmed_value = value.trim();
        if is_valid_http_header_name(trimmed_name) && is_valid_http_header_value(trimmed_value) {
            args.push("-H".to_owned());
            args.push(format!("{trimmed_name}: {trimmed_value}"));
        }
    }

    args
}

/// Rota 1 (`N_m3u8DL-RE`) uçtan uca indirme yürütücüsü.
pub async fn execute_route1(
    processes: &ProcessRegistry,
    params: &Route1Params<'_>,
    logger: &AppLogger,
    live_tx: &mpsc::UnboundedSender<RouteLiveEvent>,
    control_rx: &mut watch::Receiver<JobControlSignal>,
) -> Route1Outcome {
    let tmp_dir = params.work_dir.join("tmp");
    let out_dir = params.work_dir.join("out");
    if let Err(err) = tokio::fs::create_dir_all(&tmp_dir).await {
        return Route1Outcome::Failed {
            classification: classify_engine_error(&err.to_string()),
            details: format!("tmp dizini oluşturulamadı: {err}"),
        };
    }

    // Yerel bir manifest dosyası (blob/inline) verilmişse, indirme başlatmadan önce
    // DRM şifreleme etiketlerini doğrudan kontrol et.
    if !params.input.starts_with("http://")
        && !params.input.starts_with("https://")
        && let Ok(manifest_text) = tokio::fs::read_to_string(params.input).await
        && manifest_text_contains_drm(&manifest_text)
    {
        let details =
            "Yerel akış manifestinde DRM/CENC/SAMPLE-AES koruması tespit edildi".to_owned();
        logger.error(Some(params.job_id), &details).await;
        return Route1Outcome::Failed {
            classification: drm_classification(),
            details,
        };
    }

    // Önceki yarım kalmış birleştirme (Merging anında Duraklat veya bozuk çıktı) kalıntılarının
    // yeni çıktı seçimini bozmaması için `out_dir` sıfırlanır (`tmp_dir` segmentleri korunur).
    if tokio::fs::try_exists(&out_dir).await.unwrap_or(false) {
        let _ = tokio::fs::remove_dir_all(&out_dir).await;
    }
    if let Err(err) = tokio::fs::create_dir_all(&out_dir).await {
        return Route1Outcome::Failed {
            classification: classify_engine_error(&err.to_string()),
            details: format!("out dizini oluşturulamadı: {err}"),
        };
    }

    let needs_meta_probe =
        params.format == MediaFormat::AudioMp3 || params.quality.max_height().is_some();

    let mut resolution_choice: Option<VideoResolutionChoice> = None;
    let mut mp3_strategy: Option<Mp3StreamStrategy> = None;

    if needs_meta_probe {
        let meta_args = build_meta_discovery_args(params);
        let mut saw_drm_in_meta = false;
        let meta_run = run_streaming_command(
            processes,
            StreamCommandSpec {
                program: params.nm3u8dl_path,
                args: &meta_args,
                env: NM3U8DL_CONSOLE_ENV,
                framing: StreamFraming::LineOrConsoleFrames,
                work_dir: params.work_dir,
                job_id: params.job_id,
            },
            logger,
            control_rx,
            |line| {
                if classify_engine_error(&line.text).is_drm {
                    saw_drm_in_meta = true;
                }
            },
        )
        .await;

        match meta_run {
            Ok(StreamRunOutcome::Interrupted(sig)) => return Route1Outcome::Interrupted(sig),
            Ok(StreamRunOutcome::Exited {
                status,
                combined_tail,
            }) => {
                if !status.success() {
                    let mut classification = classify_engine_error(&combined_tail);
                    if saw_drm_in_meta {
                        classification.code = UserErrorCode::DrmProtected;
                        classification.is_drm = true;
                    }
                    logger
                        .error(
                            Some(params.job_id),
                            format!("N_m3u8DL-RE meta probe failed ({status}): {combined_tail}"),
                        )
                        .await;
                    return Route1Outcome::Failed {
                        classification,
                        details: combined_tail,
                    };
                }
            }
            Err(err) => {
                let details = format!("N_m3u8DL-RE meta keşfi başlatılamadı: {err}");
                logger.error(Some(params.job_id), &details).await;
                return Route1Outcome::Failed {
                    classification: EngineErrorClassification {
                        code: UserErrorCode::ToolSetupFailed,
                        is_drm: false,
                        is_waf_or_403: false,
                        is_network: false,
                    },
                    details,
                };
            }
        }

        if let Some(meta_raw) = read_meta_json_from_work_dir(params.work_dir).await {
            match parse_nm3u8dl_meta_json(&meta_raw) {
                Ok(analysis) => {
                    if analysis.has_drm_encryption {
                        let details =
                            "Akış manifestinde DRM/CENC/SAMPLE_AES şifrelemesi tespit edildi"
                                .to_owned();
                        logger.error(Some(params.job_id), &details).await;
                        return Route1Outcome::Failed {
                            classification: EngineErrorClassification {
                                code: UserErrorCode::DrmProtected,
                                is_drm: true,
                                is_waf_or_403: false,
                                is_network: false,
                            },
                            details,
                        };
                    }

                    if params.format == MediaFormat::AudioMp3 {
                        mp3_strategy = Some(plan_mp3_strategy(&analysis));
                    } else if let Some(max_h) = params.quality.max_height() {
                        resolution_choice = Some(select_video_resolution(&analysis, max_h));
                    }
                }
                Err(err) => {
                    logger
                        .warn(
                            Some(params.job_id),
                            format!(
                                "meta.json ayrıştırılamadı, güvenli varsayılan seçime geçiliyor: {err}"
                            ),
                        )
                        .await;
                }
            }
        }
    }

    let dl_args = build_download_args(params, resolution_choice, mp3_strategy);
    let live_tx_ref = live_tx.clone();
    let mut saw_drm_in_output = false;

    // DRM tespit edildiğinde şifreli segmentleri boşa indirmeden alt süreci anında durdurmak için
    // harici kontrol sinyalini yerel bir `watch` kanalıyla birleştir.
    let (local_ctrl_tx, mut local_ctrl_rx) = watch::channel(*control_rx.borrow());
    let mut ext_ctrl_rx = control_rx.clone();
    let forward_tx = local_ctrl_tx.clone();
    let ctrl_forward_task = tokio::spawn(async move {
        while ext_ctrl_rx.changed().await.is_ok() {
            let sig = *ext_ctrl_rx.borrow();
            let _ = forward_tx.send(sig);
            if sig != JobControlSignal::Running {
                break;
            }
        }
    });

    let drm_abort_tx = local_ctrl_tx.clone();
    let dl_run = run_streaming_command(
        processes,
        StreamCommandSpec {
            program: params.nm3u8dl_path,
            args: &dl_args,
            env: NM3U8DL_CONSOLE_ENV,
            framing: StreamFraming::LineOrConsoleFrames,
            work_dir: params.work_dir,
            job_id: params.job_id,
        },
        logger,
        &mut local_ctrl_rx,
        |line| {
            if is_nm3u8dl_drm_log_line(&line.text) {
                saw_drm_in_output = true;
                let _ = drm_abort_tx.send(JobControlSignal::Cancel);
                return;
            }
            if is_merging_status_line(&line.text) {
                let _ = live_tx_ref.send(RouteLiveEvent::Merging);
            }
            if let Some(progress) = parse_nm3u8dl_progress_line(&line.text) {
                let _ = live_tx_ref.send(RouteLiveEvent::Progress(progress));
            }
        },
    )
    .await;
    ctrl_forward_task.abort();

    match dl_run {
        Ok(StreamRunOutcome::Interrupted(sig)) => {
            if saw_drm_in_output && *control_rx.borrow() == JobControlSignal::Running {
                let _ = tokio::fs::remove_dir_all(&out_dir).await;
                let details =
                    "N_m3u8DL-RE çıktısında DRM/CENC/SAMPLE_AES şifrelemesi tespit edilip indirme durduruldu"
                        .to_owned();
                logger.error(Some(params.job_id), &details).await;
                return Route1Outcome::Failed {
                    classification: drm_classification(),
                    details,
                };
            }
            return Route1Outcome::Interrupted(sig);
        }
        Ok(StreamRunOutcome::Exited {
            status,
            combined_tail,
        }) => {
            if saw_drm_in_output {
                let _ = tokio::fs::remove_dir_all(&out_dir).await;
                let details = format!(
                    "N_m3u8DL-RE DRM/CENC korumalı içerik algıladı ({status}): {combined_tail}"
                );
                logger.error(Some(params.job_id), &details).await;
                return Route1Outcome::Failed {
                    classification: drm_classification(),
                    details,
                };
            }
            if !status.success() {
                let classification = classify_engine_error(&combined_tail);
                logger
                    .error(
                        Some(params.job_id),
                        format!("N_m3u8DL-RE failed ({status}): {combined_tail}"),
                    )
                    .await;
                return Route1Outcome::Failed {
                    classification,
                    details: combined_tail,
                };
            }
        }
        Err(err) => {
            let details = format!("N_m3u8DL-RE başlatılamadı: {err}");
            logger.error(Some(params.job_id), &details).await;
            return Route1Outcome::Failed {
                classification: EngineErrorClassification {
                    code: UserErrorCode::ToolSetupFailed,
                    is_drm: false,
                    is_waf_or_403: false,
                    is_network: false,
                },
                details,
            };
        }
    }

    match find_primary_output_file(&out_dir, params.format).await {
        Some(output_file) => Route1Outcome::Downloaded {
            output_file,
            needs_mp3_extract: params.format == MediaFormat::AudioMp3,
        },
        None => {
            let details = format!(
                "N_m3u8DL-RE başarıyla çıktı ancak {} altında çıktı dosyası bulunamadı",
                out_dir.display()
            );
            logger.error(Some(params.job_id), &details).await;
            Route1Outcome::Failed {
                classification: EngineErrorClassification {
                    code: UserErrorCode::OutputVerificationFailed,
                    is_drm: false,
                    is_waf_or_403: false,
                    is_network: false,
                },
                details,
            }
        }
    }
}

async fn read_meta_json_from_work_dir(work_dir: &Path) -> Option<String> {
    let candidates = [
        work_dir.join("tmp").join("media").join("meta.json"),
        work_dir
            .join("tmp")
            .join("media")
            .join("meta_selected.json"),
        work_dir.join("meta.json"),
        work_dir.join("meta_selected.json"),
        work_dir.join("out").join("meta.json"),
    ];
    for candidate in candidates {
        if let Ok(content) = tokio::fs::read_to_string(&candidate).await {
            return Some(content);
        }
    }
    None
}

fn drm_classification() -> EngineErrorClassification {
    EngineErrorClassification {
        code: UserErrorCode::DrmProtected,
        is_drm: true,
        is_waf_or_403: false,
        is_network: false,
    }
}

/// `N_m3u8DL-RE` konsol satırında gerçek DRM/CENC/SAMPLE_AES çıktısını tespit eder;
/// URL veya dosya yolu içeren satırlarda yanlış pozitif vermemek için bunları hariç tutar.
pub fn is_nm3u8dl_drm_log_line(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    if lower.contains("loading url:") || lower.contains("save path:") {
        return false;
    }
    [
        "*cenc",
        "cenc encryption",
        "method: cenc",
        "sample_aes",
        "sample-aes",
        "mp4decrypt",
        "shaka-packager",
        "decryption key",
        "key is required",
        "widevine",
        "playready",
        "fairplay",
        "content protection",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

/// Yerel HLS/DASH manifest metninde doğrudan DRM/CENC/SAMPLE-AES göstergelerini tespit eder.
pub fn manifest_text_contains_drm(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    [
        "method=sample-aes",
        "edef8ba9-79d6-4ace-a3c8-27dcd51d21ed",
        "9a04f079-9840-4286-ab92-e65be0885f95",
        "com.apple.streamingkeydelivery",
        "cenc:pssh",
        "mspr:pro",
        "cenc:default_kid",
        "urn:mpeg:dash:mp4protection:2011",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

pub async fn find_primary_output_file(out_dir: &Path, format: MediaFormat) -> Option<PathBuf> {
    let preferred_ext = format.file_extension();
    let preferred = out_dir.join(format!("media.{preferred_ext}"));
    if let Ok(meta) = tokio::fs::metadata(&preferred).await
        && meta.is_file()
        && meta.len() > 0
    {
        return Some(preferred);
    }

    let mut entries = tokio::fs::read_dir(out_dir).await.ok()?;
    let mut best_candidate: Option<(u64, PathBuf)> = None;

    while let Ok(Some(entry)) = entries.next_entry().await {
        let path = entry.path();
        let Ok(meta) = entry.metadata().await else {
            continue;
        };
        if !meta.is_file() || meta.len() == 0 {
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        if matches!(
            ext.as_str(),
            "tmp" | "part" | "ytdl" | "json" | "txt" | "srt" | "vtt" | "ass" | "lrc"
        ) {
            continue;
        }
        let score = meta.len();
        if best_candidate
            .as_ref()
            .is_none_or(|(best_size, _)| score > *best_size)
        {
            best_candidate = Some((score, path));
        }
    }

    best_candidate.map(|(_, path)| path)
}

fn parse_resolution_pair(raw: &str) -> Option<(u32, u32)> {
    let normalized = raw.trim().replace('×', "x");
    let (w_str, h_str) = normalized
        .split_once('x')
        .or_else(|| normalized.split_once('X'))?;
    let w = w_str.trim().parse::<u32>().ok()?;
    let h = h_str.trim().parse::<u32>().ok()?;
    (w > 0 && h > 0).then_some((w, h))
}

fn is_drm_encryption_method(method: &str) -> bool {
    let upper = method.trim().to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CENC"
            | "SAMPLE_AES"
            | "SAMPLE-AES"
            | "SAMPLE_AES_CTR"
            | "WIDEVINE"
            | "PLAYREADY"
            | "FAIRPLAY"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_MASTER_META_WITH_BOM: &str = "\u{feff}[
      {
        \"Bandwidth\": 5000000,
        \"Codecs\": \"avc1.640028\",
        \"Resolution\": \"1920x1080\",
        \"AudioId\": \"aud\",
        \"SubtitleId\": \"subs\"
      },
      {
        \"Bandwidth\": 2500000,
        \"Codecs\": \"avc1.4d401f\",
        \"Resolution\": \"1280x720\",
        \"AudioId\": \"aud\",
        \"SubtitleId\": \"subs\"
      },
      {
        \"Bandwidth\": 1200000,
        \"Codecs\": \"avc1.4d401e\",
        \"Resolution\": \"854x480\",
        \"AudioId\": \"aud\"
      },
      {
        \"MediaType\": \"AUDIO\",
        \"GroupId\": \"aud\",
        \"Language\": \"tr\",
        \"Name\": \"Turkish\"
      },
      {
        \"MediaType\": \"SUBTITLES\",
        \"GroupId\": \"subs\",
        \"Language\": \"tr\"
      }
    ]";

    const SAMPLE_MUXED_META: &str = "\u{feff}[
      {
        \"Extension\": \"ts\",
        \"Url\": \"https://cdn.example.com/muxed.m3u8\",
        \"SegmentsCount\": 5
      }
    ]";

    #[test]
    fn meta_json_strips_bom_and_selects_highest_resolution_le_target_or_best() {
        let analysis = parse_nm3u8dl_meta_json(SAMPLE_MASTER_META_WITH_BOM).expect("meta parse");
        assert!(analysis.has_separate_audio);
        assert!(analysis.has_subtitles);
        assert!(!analysis.has_drm_encryption);
        assert_eq!(analysis.video_tracks.len(), 3);

        // 1080p -> 1920x1080
        assert_eq!(
            select_video_resolution(&analysis, 1080),
            VideoResolutionChoice::Exact {
                width: 1920,
                height: 1080
            }
        );
        // 720p -> 1280x720
        assert_eq!(
            select_video_resolution(&analysis, 720),
            VideoResolutionChoice::Exact {
                width: 1280,
                height: 720
            }
        );
        // 360p mevcut değil (en düşük 480p) -> BestFallback (`best`)
        assert_eq!(
            select_video_resolution(&analysis, 360),
            VideoResolutionChoice::BestFallback
        );
    }

    #[test]
    fn mp3_strategy_distinguishes_separate_audio_vs_muxed_m3u8() {
        let master = parse_nm3u8dl_meta_json(SAMPLE_MASTER_META_WITH_BOM).expect("master");
        assert_eq!(
            plan_mp3_strategy(&master),
            Mp3StreamStrategy::SeparateAudioOnly
        );

        let muxed = parse_nm3u8dl_meta_json(SAMPLE_MUXED_META).expect("muxed");
        assert!(!muxed.has_separate_audio);
        assert_eq!(
            plan_mp3_strategy(&muxed),
            Mp3StreamStrategy::MuxedAutoSelect
        );
    }

    #[test]
    fn meta_json_detects_cenc_and_sample_aes_drm() {
        let drm_json = r#"[
          {
            "Resolution": "1920x1080",
            "Playlist": {
              "MediaParts": [{
                "MediaSegments": [{
                  "EncryptInfo": { "Method": "CENC" }
                }]
              }]
            }
          }
        ]"#;
        let analysis = parse_nm3u8dl_meta_json(drm_json).expect("drm parse");
        assert!(analysis.has_drm_encryption);
    }

    #[test]
    fn built_nm3u8dl_args_only_use_verified_flags_and_never_no_config() {
        let work = Path::new("/tmp/work/job1");
        let params = Route1Params {
            job_id: "job1",
            nm3u8dl_path: Path::new("/bin/N_m3u8DL-RE"),
            ffmpeg_path: Path::new("/bin/ffmpeg"),
            input: "/tmp/work/job1/input.m3u8",
            base_url: Some("https://cdn.example.com/hls/"),
            headers: &[("Referer".to_owned(), "https://example.com".to_owned())],
            format: MediaFormat::VideoMp4,
            quality: VideoQuality::P720,
            speed_limit: SpeedLimit::Mbps5,
            subtitle_mode: SubtitleMode::Off,
            work_dir: work,
        };

        let meta_args = build_meta_discovery_args(&params);
        assert!(!meta_args.iter().any(|a| a == "--no-config"));
        assert!(meta_args.contains(&"--ffmpeg-binary-path".to_owned()));
        assert!(meta_args.contains(&"--skip-download".to_owned()));
        assert!(meta_args.contains(&"--write-meta-json".to_owned()));
        assert!(meta_args.contains(&"--base-url".to_owned()));

        let dl_args = build_download_args(
            &params,
            Some(VideoResolutionChoice::Exact {
                width: 1280,
                height: 720,
            }),
            None,
        );
        assert!(!dl_args.iter().any(|a| a == "--no-config"));
        assert!(dl_args.contains(&"--no-ansi-color".to_owned()));
        assert!(dl_args.contains(&"--ui-language".to_owned()));
        assert!(dl_args.contains(&"en-US".to_owned()));
        assert!(dl_args.contains(&"--disable-update-check".to_owned()));
        assert!(dl_args.contains(&"--no-log".to_owned()));
        assert!(dl_args.contains(&"--check-segments-count".to_owned()));
        assert!(dl_args.contains(&"-mt".to_owned()));
        assert!(dl_args.contains(&"--drop-subtitle".to_owned()));
        assert!(dl_args.contains(&"res=\"1280x720\":for=best".to_owned()));
        assert!(dl_args.contains(&"-R".to_owned()));
        assert!(dl_args.contains(&"5M".to_owned()));

        // Ayrı ses MP3
        let mut mp3_params = params.clone();
        mp3_params.format = MediaFormat::AudioMp3;
        let sep_args = build_download_args(
            &mp3_params,
            None,
            Some(Mp3StreamStrategy::SeparateAudioOnly),
        );
        assert!(sep_args.windows(2).any(|w| w == ["-dv", ".*"]));
        assert!(sep_args.windows(2).any(|w| w == ["-sa", "best"]));

        // Tek parçalı muxed MP3
        let mux_args =
            build_download_args(&mp3_params, None, Some(Mp3StreamStrategy::MuxedAutoSelect));
        assert!(mux_args.contains(&"--auto-select".to_owned()));
        assert!(!mux_args.contains(&"-dv".to_owned()));

        // DRM satır ve yerel manifest tespiti (URL yanlış pozitif koruması dahil)
        assert!(is_nm3u8dl_drm_log_line(
            "WARN : When CENC encryption is detected, binary merging is automatically enabled"
        ));
        assert!(is_nm3u8dl_drm_log_line(
            "16:00:00.000 INFO : Vid*CENC 1920x1080 | 5000 Kbps"
        ));
        assert!(!is_nm3u8dl_drm_log_line(
            "16:00:00.000 INFO : Loading URL: https://example.com/no-drm-test/master.m3u8"
        ));
        assert!(manifest_text_contains_drm(
            "#EXTM3U\n#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"skd://x\"\n"
        ));
        assert!(!manifest_text_contains_drm(
            "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"https://cdn/k.bin\"\n"
        ));

        // MediaInit EncryptInfo CENC tespiti
        let init_drm_json = r#"[{"Resolution":"1920x1080","Playlist":{"MediaInit":{"EncryptInfo":{"Method":"CENC"}}}}]"#;
        let init_analysis = parse_nm3u8dl_meta_json(init_drm_json).expect("init drm parse");
        assert!(init_analysis.has_drm_encryption);
    }
}
