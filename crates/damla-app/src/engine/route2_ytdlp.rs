#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};

use damla_shared::{
    EngineErrorClassification, MediaFormat, SpeedLimit, SubtitleMode, UserErrorCode, VideoQuality,
    classify_engine_error, is_merging_status_line, parse_meta_line, parse_yt_dlp_progress_line,
};
use tokio::sync::{mpsc, watch};

use crate::engine::media::JobControlSignal;
use crate::engine::route1_nm3u8dl::{RouteLiveEvent, find_primary_output_file};
use crate::engine::stream_runner::{
    StreamCommandSpec, StreamFraming, StreamRunOutcome, run_streaming_command,
};
use crate::logging::AppLogger;
use crate::platform_process::ProcessRegistry;

pub const FINAL_PATH_FILENAME: &str = "final_path.txt";
pub const META_PRINT_TEMPLATE: &str = "before_dl:META|%(title)s|%(thumbnail)s|%(duration)s";
pub const PROGRESS_PRINT_TEMPLATE: &str = "download:PROG|%(progress.status)s|%(progress.downloaded_bytes)s|%(progress.total_bytes)s|%(progress.total_bytes_estimate)s|%(progress.speed)s|%(progress.eta)s";

#[derive(Debug, Clone)]
pub struct Route2Params<'a> {
    pub job_id: &'a str,
    pub yt_dlp_path: &'a Path,
    pub deno_path: &'a Path,
    pub bin_dir: &'a Path,
    pub url: &'a str,
    pub headers: &'a [(String, String)],
    pub format: MediaFormat,
    pub quality: VideoQuality,
    pub speed_limit: SpeedLimit,
    pub subtitle_mode: SubtitleMode,
    pub work_dir: &'a Path,
}

#[derive(Debug)]
pub enum Route2Outcome {
    Downloaded {
        output_file: PathBuf,
        used_impersonate: bool,
    },
    Interrupted(JobControlSignal),
    Failed {
        classification: EngineErrorClassification,
        details: String,
    },
}

/// Her `yt-dlp` çalıştırması öncesinde bayat yol okunmasını önlemek için
/// `<work_dir>/final_path.txt` dosyasını mutlaka siler.
pub async fn remove_stale_final_path_file(work_dir: &Path) -> std::io::Result<()> {
    let path = work_dir.join(FINAL_PATH_FILENAME);
    match tokio::fs::remove_file(&path).await {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

/// `docs/VERIFIED_FLAGS.md` ile doğrulanmış `yt-dlp` CLI argümanlarını oluşturur.
///
/// Yasaklı bayraklar (`-U`, `--update`, `--cookies-from-browser`) kesinlikle eklenmez.
pub fn build_yt_dlp_args(params: &Route2Params<'_>, impersonate_chrome: bool) -> Vec<String> {
    let final_path_file = params.work_dir.join(FINAL_PATH_FILENAME);
    let output_template = params.work_dir.join("out").join("media.%(ext)s");
    let deno_runtime = format!("deno:{}", params.deno_path.to_string_lossy());

    let mut args = vec![
        "--ignore-config".to_owned(),
        "--js-runtimes".to_owned(),
        deno_runtime,
        "--ffmpeg-location".to_owned(),
        params.bin_dir.to_string_lossy().into_owned(),
        "--continue".to_owned(),
        "--newline".to_owned(),
        "--progress".to_owned(),
        "--no-simulate".to_owned(),
        "--no-playlist".to_owned(),
        "--windows-filenames".to_owned(),
        "--no-overwrites".to_owned(),
        "--progress-delta".to_owned(),
        "0.2".to_owned(),
        "--print".to_owned(),
        META_PRINT_TEMPLATE.to_owned(),
        "--progress-template".to_owned(),
        PROGRESS_PRINT_TEMPLATE.to_owned(),
        "--print-to-file".to_owned(),
        "after_move:filepath".to_owned(),
        final_path_file.to_string_lossy().into_owned(),
        "-o".to_owned(),
        output_template.to_string_lossy().into_owned(),
    ];

    match params.format {
        MediaFormat::VideoMp4 => {
            let format_expr = match params.quality {
                VideoQuality::Best => "bv*+ba/b",
                VideoQuality::P1080 => "bv*[height<=1080]+ba/b[height<=1080]/bv*+ba/b",
                VideoQuality::P720 => "bv*[height<=720]+ba/b[height<=720]/bv*+ba/b",
                VideoQuality::P480 => "bv*[height<=480]+ba/b[height<=480]/bv*+ba/b",
            };
            args.push("-f".to_owned());
            args.push(format_expr.to_owned());
            args.push("--merge-output-format".to_owned());
            args.push("mp4".to_owned());

            if params.subtitle_mode == SubtitleMode::AutoTrEn {
                args.push("--write-subs".to_owned());
                args.push("--write-auto-subs".to_owned());
                args.push("--sub-langs".to_owned());
                args.push("tr.*,en.*".to_owned());
                args.push("--embed-subs".to_owned());
            }
        }
        MediaFormat::AudioMp3 => {
            args.push("-f".to_owned());
            args.push("ba/b".to_owned());
            args.push("-x".to_owned());
            args.push("--audio-format".to_owned());
            args.push("mp3".to_owned());
            args.push("--audio-quality".to_owned());
            args.push("2".to_owned());
        }
    }

    if let Some(rate) = params.speed_limit.cli_rate_arg() {
        args.push("-r".to_owned());
        args.push(rate.to_owned());
    }

    for (name, value) in params.headers {
        let trimmed_name = name.trim();
        let trimmed_value = value.trim();
        if !trimmed_name.is_empty()
            && !trimmed_name.contains(['\r', '\n', '\0', ':'])
            && !trimmed_value.contains(['\r', '\n', '\0'])
        {
            args.push("--add-headers".to_owned());
            args.push(format!("{trimmed_name}:{trimmed_value}"));
        }
    }

    if impersonate_chrome {
        args.push("--impersonate".to_owned());
        args.push("chrome".to_owned());
    }

    args.push(params.url.to_owned());
    args
}

/// Rota 2 (`yt-dlp`) yürütücüsü:
/// - Her çalıştırma öncesi `<work_dir>/final_path.txt` dosyasını mutlaka siler.
/// - 403 / WAF / bot engeli tespit edildiğinde sessizce `--impersonate chrome` ile tekrar dener.
pub async fn execute_route2(
    processes: &ProcessRegistry,
    params: &Route2Params<'_>,
    logger: &AppLogger,
    live_tx: &mpsc::UnboundedSender<RouteLiveEvent>,
    control_rx: &mut watch::Receiver<JobControlSignal>,
) -> Route2Outcome {
    let out_dir = params.work_dir.join("out");
    if let Err(err) = tokio::fs::create_dir_all(&out_dir).await {
        return Route2Outcome::Failed {
            classification: classify_engine_error(&err.to_string()),
            details: format!("out dizini oluşturulamadı: {err}"),
        };
    }

    match run_single_yt_dlp_attempt(processes, params, false, logger, live_tx, control_rx).await {
        AttemptResult::Success(output_file) => Route2Outcome::Downloaded {
            output_file,
            used_impersonate: false,
        },
        AttemptResult::Interrupted(sig) => Route2Outcome::Interrupted(sig),
        AttemptResult::Failed {
            classification,
            details,
        } => {
            if classification.is_waf_or_403 && !classification.is_drm {
                logger
                    .warn(
                        Some(params.job_id),
                        "403/WAF/bot engeli algılandı; sessizce --impersonate chrome ile tekrar deneniyor",
                    )
                    .await;
                match run_single_yt_dlp_attempt(
                    processes, params, true, logger, live_tx, control_rx,
                )
                .await
                {
                    AttemptResult::Success(output_file) => Route2Outcome::Downloaded {
                        output_file,
                        used_impersonate: true,
                    },
                    AttemptResult::Interrupted(sig) => Route2Outcome::Interrupted(sig),
                    AttemptResult::Failed {
                        classification: retry_class,
                        details: retry_details,
                    } => Route2Outcome::Failed {
                        classification: retry_class,
                        details: retry_details,
                    },
                }
            } else {
                Route2Outcome::Failed {
                    classification,
                    details,
                }
            }
        }
    }
}

enum AttemptResult {
    Success(PathBuf),
    Interrupted(JobControlSignal),
    Failed {
        classification: EngineErrorClassification,
        details: String,
    },
}

async fn run_single_yt_dlp_attempt(
    processes: &ProcessRegistry,
    params: &Route2Params<'_>,
    impersonate_chrome: bool,
    logger: &AppLogger,
    live_tx: &mpsc::UnboundedSender<RouteLiveEvent>,
    control_rx: &mut watch::Receiver<JobControlSignal>,
) -> AttemptResult {
    // Zorunlu ön temizlik: önceki çalışmadan bayat `final_path.txt` asla okunamaz.
    if let Err(err) = remove_stale_final_path_file(params.work_dir).await {
        let details = format!("eski final_path.txt silinemedi: {err}");
        logger.error(Some(params.job_id), &details).await;
        return AttemptResult::Failed {
            classification: classify_engine_error(&err.to_string()),
            details,
        };
    }

    let args = build_yt_dlp_args(params, impersonate_chrome);
    let live_tx_ref = live_tx.clone();
    let run = run_streaming_command(
        processes,
        StreamCommandSpec {
            program: params.yt_dlp_path,
            args: &args,
            env: &[],
            framing: StreamFraming::LineDelimited,
            work_dir: params.work_dir,
            job_id: params.job_id,
        },
        logger,
        control_rx,
        move |line| {
            if let Some(meta) = parse_meta_line(&line.text) {
                let _ = live_tx_ref.send(RouteLiveEvent::Meta(meta));
                return;
            }
            if let Some(progress) = parse_yt_dlp_progress_line(&line.text) {
                let _ = live_tx_ref.send(RouteLiveEvent::Progress(progress));
                return;
            }
            if is_merging_status_line(&line.text) {
                let _ = live_tx_ref.send(RouteLiveEvent::Merging);
            }
        },
    )
    .await;

    match run {
        Ok(StreamRunOutcome::Interrupted(sig)) => return AttemptResult::Interrupted(sig),
        Ok(StreamRunOutcome::Exited {
            status,
            combined_tail,
        }) => {
            if !status.success() {
                let classification = classify_engine_error(&combined_tail);
                logger
                    .error(
                        Some(params.job_id),
                        format!(
                            "yt-dlp failed (impersonate={impersonate_chrome}, {status}): {combined_tail}"
                        ),
                    )
                    .await;
                return AttemptResult::Failed {
                    classification,
                    details: combined_tail,
                };
            }
        }
        Err(err) => {
            let details = format!("yt-dlp başlatılamadı: {err}");
            logger.error(Some(params.job_id), &details).await;
            return AttemptResult::Failed {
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

    if let Some(path) = read_final_path_file(params.work_dir).await {
        return AttemptResult::Success(path);
    }

    let out_dir = params.work_dir.join("out");
    if let Some(path) = find_primary_output_file(&out_dir, params.format).await {
        return AttemptResult::Success(path);
    }

    let details = "yt-dlp başarıyla bitti ancak çıktı dosyası bulunamadı".to_owned();
    logger.error(Some(params.job_id), &details).await;
    AttemptResult::Failed {
        classification: EngineErrorClassification {
            code: UserErrorCode::OutputVerificationFailed,
            is_drm: false,
            is_waf_or_403: false,
            is_network: false,
        },
        details,
    }
}

async fn read_final_path_file(work_dir: &Path) -> Option<PathBuf> {
    let file_path = work_dir.join(FINAL_PATH_FILENAME);
    let content = tokio::fs::read_to_string(&file_path).await.ok()?;
    for line in content.lines().rev() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let candidate = PathBuf::from(trimmed);
        let resolved = if candidate.is_absolute() {
            candidate
        } else {
            work_dir.join(candidate)
        };
        if let Ok(meta) = tokio::fs::metadata(&resolved).await
            && meta.is_file()
            && meta.len() > 0
        {
            return Some(resolved);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yt_dlp_args_contain_all_verified_flags_and_no_forbidden_flags() {
        let work = Path::new("/tmp/work/job2");
        let params = Route2Params {
            job_id: "job2",
            yt_dlp_path: Path::new("/bin/yt-dlp"),
            deno_path: Path::new("/bin/deno"),
            bin_dir: Path::new("/bin"),
            url: "https://example.com/watch?v=123",
            headers: &[("Referer".to_owned(), "https://example.com".to_owned())],
            format: MediaFormat::VideoMp4,
            quality: VideoQuality::P1080,
            speed_limit: SpeedLimit::Mbps2,
            subtitle_mode: SubtitleMode::AutoTrEn,
            work_dir: work,
        };

        let normal = build_yt_dlp_args(&params, false);
        assert!(normal.contains(&"--ignore-config".to_owned()));
        assert!(
            normal
                .windows(2)
                .any(|w| w == ["--js-runtimes", "deno:/bin/deno"])
        );
        assert!(
            normal
                .windows(2)
                .any(|w| w == ["--ffmpeg-location", "/bin"])
        );
        assert!(normal.contains(&"--continue".to_owned()));
        assert!(normal.contains(&"--newline".to_owned()));
        assert!(normal.contains(&"--progress".to_owned()));
        assert!(normal.contains(&"--no-simulate".to_owned()));
        assert!(normal.contains(&"--no-playlist".to_owned()));
        assert!(normal.contains(&"--windows-filenames".to_owned()));
        assert!(normal.contains(&"--no-overwrites".to_owned()));
        assert!(normal.windows(2).any(|w| w == ["--progress-delta", "0.2"]));
        assert!(
            normal
                .windows(2)
                .any(|w| w == ["--print", META_PRINT_TEMPLATE])
        );
        assert!(
            normal
                .windows(2)
                .any(|w| w == ["--progress-template", PROGRESS_PRINT_TEMPLATE])
        );
        assert!(normal.windows(3).any(|w| {
            w[0] == "--print-to-file"
                && w[1] == "after_move:filepath"
                && w[2].ends_with("final_path.txt")
        }));
        assert!(
            normal
                .windows(2)
                .any(|w| w[0] == "-o" && w[1].ends_with("media.%(ext)s"))
        );
        assert!(!normal.contains(&"--impersonate".to_owned()));

        // Yasaklı bayrak kontrolü
        for forbidden in ["-U", "--update", "--cookies-from-browser"] {
            assert!(
                !normal
                    .iter()
                    .any(|a| a == forbidden || a.starts_with(forbidden)),
                "yasaklı bayrak bulundu: {forbidden}"
            );
        }

        // Impersonate retry bayrağı
        let imp = build_yt_dlp_args(&params, true);
        assert!(imp.windows(2).any(|w| w == ["--impersonate", "chrome"]));
        assert!(!imp.iter().any(|a| a.starts_with("--cookies-from-browser")));
    }

    #[tokio::test]
    async fn stale_final_path_file_is_removed_before_run() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let fp = tmp.path().join(FINAL_PATH_FILENAME);
        tokio::fs::write(&fp, "/stale/old.mp4\n")
            .await
            .expect("write stale");
        assert!(fp.exists());

        remove_stale_final_path_file(tmp.path())
            .await
            .expect("remove stale");
        assert!(!fp.exists());

        // Dosya yokken tekrar çağrılınca hata vermemeli
        remove_stale_final_path_file(tmp.path())
            .await
            .expect("idempotent remove");
    }
}
