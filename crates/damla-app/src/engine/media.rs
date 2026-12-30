#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::Deserialize;
use thiserror::Error;
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::sync::watch;

use crate::logging::AppLogger;
use crate::platform_process::{ProcessError, ProcessRegistry};

const FFPROBE_TIMEOUT: Duration = Duration::from_secs(30);

/// Çalışan indirme işine dışarıdan gönderilebilen kontrol sinyali.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobControlSignal {
    Running,
    Pause,
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaExpectation {
    VideoMp4,
    AudioMp3,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MediaProbeResult {
    pub size_bytes: u64,
    pub duration_secs: Option<f64>,
    pub has_video: bool,
    pub has_audio: bool,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub format_name: Option<String>,
}

#[derive(Debug, Error)]
pub enum MediaError {
    #[error("dosya bulunamadı veya boş: {0}")]
    EmptyOrMissingFile(PathBuf),
    #[error("alt süreç hatası: {0}")]
    Process(#[from] ProcessError),
    #[error("dosya sistemi hatası: {0}")]
    Io(#[from] std::io::Error),
    #[error("medya doğrulaması başarısız oldu: {0}")]
    VerificationFailed(String),
    #[error("medya dönüştürme başarısız oldu: {0}")]
    TranscodeFailed(String),
    #[error("işlem kullanıcı tarafından kesildi: {0:?}")]
    Interrupted(JobControlSignal),
}

#[derive(Debug, Deserialize)]
struct FfprobeJson {
    #[serde(default)]
    streams: Vec<FfprobeStream>,
    format: Option<FfprobeFormat>,
}

#[derive(Debug, Deserialize)]
struct FfprobeStream {
    codec_type: Option<String>,
    codec_name: Option<String>,
    disposition: Option<FfprobeDisposition>,
}

#[derive(Debug, Deserialize)]
struct FfprobeDisposition {
    #[serde(default)]
    attached_pic: i32,
}

#[derive(Debug, Deserialize)]
struct FfprobeFormat {
    format_name: Option<String>,
    duration: Option<String>,
}

/// Tamamlanan medya çıktısını `ffprobe` ile zorunlu olarak doğrular.
/// Doğrulamadan geçmeyen dosya kesinlikle `Tamamlandı` sayılmaz.
pub async fn verify_output_with_ffprobe(
    processes: &ProcessRegistry,
    ffprobe_path: &Path,
    file_path: &Path,
    expectation: MediaExpectation,
    logger: &AppLogger,
    job_id: &str,
) -> Result<MediaProbeResult, MediaError> {
    let meta = tokio::fs::metadata(file_path)
        .await
        .map_err(|_| MediaError::EmptyOrMissingFile(file_path.to_path_buf()))?;
    if !meta.is_file() || meta.len() == 0 {
        return Err(MediaError::EmptyOrMissingFile(file_path.to_path_buf()));
    }
    let size_bytes = meta.len();

    let args = vec![
        "-v".to_owned(),
        "error".to_owned(),
        "-print_format".to_owned(),
        "json".to_owned(),
        "-show_format".to_owned(),
        "-show_streams".to_owned(),
        file_path.to_string_lossy().into_owned(),
    ];
    logger.command(job_id, ffprobe_path, &args).await;

    let mut cmd = Command::new(ffprobe_path);
    cmd.args(&args);
    let output = processes.run_capture(cmd, FFPROBE_TIMEOUT).await?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        logger
            .error(
                Some(job_id),
                format!("ffprobe exited with {}: {stderr}", output.status),
            )
            .await;
        return Err(MediaError::VerificationFailed(format!(
            "ffprobe çıkış kodu {}: {}",
            output.status,
            stderr.trim()
        )));
    }

    let parsed: FfprobeJson = serde_json::from_slice(&output.stdout).map_err(|err| {
        MediaError::VerificationFailed(format!("ffprobe JSON ayrıştırılamadı: {err}"))
    })?;

    let mut has_video = false;
    let mut has_audio = false;
    let mut video_codec = None;
    let mut audio_codec = None;

    for stream in &parsed.streams {
        let attached_pic = stream
            .disposition
            .as_ref()
            .is_some_and(|d| d.attached_pic == 1);
        match stream.codec_type.as_deref() {
            Some("video") if !attached_pic => {
                has_video = true;
                if video_codec.is_none() {
                    video_codec = stream.codec_name.clone();
                }
            }
            Some("audio") => {
                has_audio = true;
                if audio_codec.is_none() {
                    audio_codec = stream.codec_name.clone();
                }
            }
            _ => {}
        }
    }

    let duration_secs = parsed
        .format
        .as_ref()
        .and_then(|f| f.duration.as_deref())
        .and_then(|d| d.trim().parse::<f64>().ok())
        .filter(|d| d.is_finite() && *d >= 0.0);
    let format_name = parsed.format.and_then(|f| f.format_name);

    match expectation {
        MediaExpectation::VideoMp4 if !has_video => {
            let reason = "beklenen video akışı bulunamadı".to_owned();
            logger
                .error(Some(job_id), format!("ffprobe failed: {reason}"))
                .await;
            return Err(MediaError::VerificationFailed(reason));
        }
        MediaExpectation::AudioMp3 if !has_audio => {
            let reason = "beklenen ses akışı bulunamadı".to_owned();
            logger
                .error(Some(job_id), format!("ffprobe failed: {reason}"))
                .await;
            return Err(MediaError::VerificationFailed(reason));
        }
        _ => {}
    }

    Ok(MediaProbeResult {
        size_bytes,
        duration_secs,
        has_video,
        has_audio,
        video_codec,
        audio_codec,
        format_name,
    })
}

/// Video çıktısının geçerli bir MP4 olmasını garanti eder:
/// 1. Girdi zaten `.mp4` ise ve `ffprobe` ile doğrulanıyorsa doğrudan kullanır.
/// 2. Değilse önce hızlı `-c copy -movflags +faststart` dener.
/// 3. `-c copy` başarısız olursa (veya çıktı `ffprobe` geçmezse) otomatik olarak
///    uyumlu `libx264` + `aac` (`-movflags +faststart`) yeniden kodlama kurtarmasını uygular.
/// 4. Son çıktıyı mutlaka `ffprobe` ile doğrular.
#[allow(clippy::too_many_arguments)]
pub async fn ensure_valid_mp4(
    processes: &ProcessRegistry,
    ffmpeg_path: &Path,
    ffprobe_path: &Path,
    input_path: &Path,
    work_dir: &Path,
    logger: &AppLogger,
    job_id: &str,
    control_rx: &mut watch::Receiver<JobControlSignal>,
) -> Result<(PathBuf, MediaProbeResult), MediaError> {
    check_control_signal(control_rx)?;

    let is_mp4_ext = input_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("mp4"));

    if is_mp4_ext
        && let Ok(probe) = verify_output_with_ffprobe(
            processes,
            ffprobe_path,
            input_path,
            MediaExpectation::VideoMp4,
            logger,
            job_id,
        )
        .await
    {
        check_control_signal(control_rx)?;
        return Ok((input_path.to_path_buf(), probe));
    }

    check_control_signal(control_rx)?;

    // Ara FFmpeg çıktıları `<work_dir>/out` dizinini kirletmemesi için `<work_dir>/post` altında tutulur.
    let post_dir = work_dir.join("post");
    tokio::fs::create_dir_all(&post_dir).await?;

    // Adım 1: Hızlı akış kopyalama (`-c copy -movflags +faststart`)
    let copy_output = post_dir.join("remux_copy.mp4");
    let _ = tokio::fs::remove_file(&copy_output).await;

    let copy_args = build_ffmpeg_copy_args(input_path, &copy_output);
    logger.command(job_id, ffmpeg_path, &copy_args).await;

    let copy_res =
        match run_cancellable_ffmpeg(processes, ffmpeg_path, &copy_args, control_rx).await {
            Ok(res) => res,
            Err(err) => {
                let _ = tokio::fs::remove_file(&copy_output).await;
                return Err(err);
            }
        };
    if copy_res.success {
        if let Ok(probe) = verify_output_with_ffprobe(
            processes,
            ffprobe_path,
            &copy_output,
            MediaExpectation::VideoMp4,
            logger,
            job_id,
        )
        .await
        {
            check_control_signal(control_rx)?;
            return Ok((copy_output, probe));
        }
        logger
            .warn(
                Some(job_id),
                "ffmpeg -c copy produced unverified output; falling back to libx264+aac transcode",
            )
            .await;
    } else {
        logger
            .warn(
                Some(job_id),
                format!(
                    "ffmpeg -c copy failed ({}); falling back to libx264+aac transcode: {}",
                    copy_res.exit_code_desc, copy_res.stderr
                ),
            )
            .await;
    }

    let _ = tokio::fs::remove_file(&copy_output).await;
    check_control_signal(control_rx)?;

    // Adım 2: Otomatik `libx264` + `aac` (`-movflags +faststart`) kurtarma
    let recovered_output = post_dir.join("recovered.mp4");
    let _ = tokio::fs::remove_file(&recovered_output).await;

    let recovery_args = build_ffmpeg_recovery_args(input_path, &recovered_output);
    logger.command(job_id, ffmpeg_path, &recovery_args).await;

    let rec_res =
        match run_cancellable_ffmpeg(processes, ffmpeg_path, &recovery_args, control_rx).await {
            Ok(res) => res,
            Err(err) => {
                let _ = tokio::fs::remove_file(&recovered_output).await;
                return Err(err);
            }
        };
    if !rec_res.success {
        let _ = tokio::fs::remove_file(&recovered_output).await;
        logger
            .error(
                Some(job_id),
                format!(
                    "ffmpeg libx264+aac recovery failed ({}): {}",
                    rec_res.exit_code_desc, rec_res.stderr
                ),
            )
            .await;
        return Err(MediaError::TranscodeFailed(rec_res.stderr));
    }

    let probe = match verify_output_with_ffprobe(
        processes,
        ffprobe_path,
        &recovered_output,
        MediaExpectation::VideoMp4,
        logger,
        job_id,
    )
    .await
    {
        Ok(p) => p,
        Err(err) => {
            let _ = tokio::fs::remove_file(&recovered_output).await;
            return Err(err);
        }
    };

    check_control_signal(control_rx)?;
    Ok((recovered_output, probe))
}

/// Ayrı ses veya tek parçalı muxed medyayı `ffmpeg -vn -c:a libmp3lame -q:a 2` ile MP3'e dönüştürür
/// ve sonucu `ffprobe` ile doğrular.
#[allow(clippy::too_many_arguments)]
pub async fn ensure_valid_mp3(
    processes: &ProcessRegistry,
    ffmpeg_path: &Path,
    ffprobe_path: &Path,
    input_path: &Path,
    work_dir: &Path,
    logger: &AppLogger,
    job_id: &str,
    control_rx: &mut watch::Receiver<JobControlSignal>,
) -> Result<(PathBuf, MediaProbeResult), MediaError> {
    check_control_signal(control_rx)?;

    let is_mp3_ext = input_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("mp3"));

    if is_mp3_ext
        && let Ok(probe) = verify_output_with_ffprobe(
            processes,
            ffprobe_path,
            input_path,
            MediaExpectation::AudioMp3,
            logger,
            job_id,
        )
        .await
        && probe
            .audio_codec
            .as_deref()
            .is_none_or(|c| c.eq_ignore_ascii_case("mp3"))
    {
        check_control_signal(control_rx)?;
        return Ok((input_path.to_path_buf(), probe));
    }

    check_control_signal(control_rx)?;

    let post_dir = work_dir.join("post");
    tokio::fs::create_dir_all(&post_dir).await?;
    let mp3_output = post_dir.join("extracted.mp3");
    let _ = tokio::fs::remove_file(&mp3_output).await;

    let args = build_ffmpeg_mp3_args(input_path, &mp3_output);
    logger.command(job_id, ffmpeg_path, &args).await;

    let res = match run_cancellable_ffmpeg(processes, ffmpeg_path, &args, control_rx).await {
        Ok(r) => r,
        Err(err) => {
            let _ = tokio::fs::remove_file(&mp3_output).await;
            return Err(err);
        }
    };
    if !res.success {
        let _ = tokio::fs::remove_file(&mp3_output).await;
        logger
            .error(
                Some(job_id),
                format!(
                    "ffmpeg mp3 extraction failed ({}): {}",
                    res.exit_code_desc, res.stderr
                ),
            )
            .await;
        return Err(MediaError::TranscodeFailed(res.stderr));
    }

    let probe = match verify_output_with_ffprobe(
        processes,
        ffprobe_path,
        &mp3_output,
        MediaExpectation::AudioMp3,
        logger,
        job_id,
    )
    .await
    {
        Ok(p) => p,
        Err(err) => {
            let _ = tokio::fs::remove_file(&mp3_output).await;
            return Err(err);
        }
    };

    check_control_signal(control_rx)?;
    Ok((mp3_output, probe))
}

fn check_control_signal(control_rx: &watch::Receiver<JobControlSignal>) -> Result<(), MediaError> {
    let sig = *control_rx.borrow();
    if sig != JobControlSignal::Running {
        return Err(MediaError::Interrupted(sig));
    }
    Ok(())
}

pub fn build_ffmpeg_copy_args(input: &Path, output: &Path) -> Vec<String> {
    vec![
        "-y".to_owned(),
        "-nostdin".to_owned(),
        "-hide_banner".to_owned(),
        "-loglevel".to_owned(),
        "error".to_owned(),
        "-i".to_owned(),
        input.to_string_lossy().into_owned(),
        "-c".to_owned(),
        "copy".to_owned(),
        "-movflags".to_owned(),
        "+faststart".to_owned(),
        output.to_string_lossy().into_owned(),
    ]
}

pub fn build_ffmpeg_recovery_args(input: &Path, output: &Path) -> Vec<String> {
    vec![
        "-y".to_owned(),
        "-nostdin".to_owned(),
        "-hide_banner".to_owned(),
        "-loglevel".to_owned(),
        "error".to_owned(),
        "-i".to_owned(),
        input.to_string_lossy().into_owned(),
        "-vf".to_owned(),
        "scale=trunc(iw/2)*2:trunc(ih/2)*2".to_owned(),
        "-c:v".to_owned(),
        "libx264".to_owned(),
        "-preset".to_owned(),
        "medium".to_owned(),
        "-crf".to_owned(),
        "20".to_owned(),
        "-pix_fmt".to_owned(),
        "yuv420p".to_owned(),
        "-c:a".to_owned(),
        "aac".to_owned(),
        "-b:a".to_owned(),
        "192k".to_owned(),
        "-movflags".to_owned(),
        "+faststart".to_owned(),
        output.to_string_lossy().into_owned(),
    ]
}

pub fn build_ffmpeg_mp3_args(input: &Path, output: &Path) -> Vec<String> {
    vec![
        "-y".to_owned(),
        "-nostdin".to_owned(),
        "-hide_banner".to_owned(),
        "-loglevel".to_owned(),
        "error".to_owned(),
        "-i".to_owned(),
        input.to_string_lossy().into_owned(),
        "-vn".to_owned(),
        "-c:a".to_owned(),
        "libmp3lame".to_owned(),
        "-q:a".to_owned(),
        "2".to_owned(),
        output.to_string_lossy().into_owned(),
    ]
}

struct FfmpegRunResult {
    success: bool,
    exit_code_desc: String,
    stderr: String,
}

async fn run_cancellable_ffmpeg(
    processes: &ProcessRegistry,
    ffmpeg_path: &Path,
    args: &[String],
    control_rx: &mut watch::Receiver<JobControlSignal>,
) -> Result<FfmpegRunResult, MediaError> {
    let signal_now = *control_rx.borrow();
    if signal_now != JobControlSignal::Running {
        return Err(MediaError::Interrupted(signal_now));
    }

    let mut cmd = Command::new(ffmpeg_path);
    cmd.args(args).stdout(Stdio::null()).stderr(Stdio::piped());

    let mut child = processes.spawn(cmd)?;
    let mut stderr_pipe = child.take_stderr();

    let stderr_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        if let Some(mut err) = stderr_pipe.take() {
            let _ = err.read_to_end(&mut buf).await;
        }
        String::from_utf8_lossy(&buf).into_owned()
    });

    let status = loop {
        tokio::select! {
            biased;
            changed = control_rx.changed() => {
                let sig = if changed.is_ok() {
                    *control_rx.borrow()
                } else {
                    JobControlSignal::Cancel
                };
                if sig != JobControlSignal::Running {
                    child.terminate_async().await;
                    stderr_task.abort();
                    return Err(MediaError::Interrupted(sig));
                }
            }
            res = child.wait() => {
                break res.map_err(ProcessError::Spawn)?;
            }
        }
    };

    let stderr = stderr_task.await.unwrap_or_default();
    Ok(FfmpegRunResult {
        success: status.success(),
        exit_code_desc: status.to_string(),
        stderr,
    })
}
