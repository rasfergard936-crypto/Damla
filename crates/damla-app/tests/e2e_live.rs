#![forbid(unsafe_code)]
#![cfg(unix)]

//! Faz A4 — Gerçek Linux uçtan uca (E2E) doğrulama paketi.
//!
//! Tüm testler `#[ignore]` işaretlidir; çevrimdışı `cargo test --workspace` koşusunu etkilemez.
//! Canlı doğrulama için:
//! `cargo test -p damla-app --test e2e_live -- --ignored --nocapture --test-threads=1`

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command as StdCommand;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use damla_app_lib::db::Database;
use damla_app_lib::engine::disk::{MIN_FREE_DISK_BYTES, SystemDiskSpaceChecker};
use damla_app_lib::engine::{
    DownloadOrchestrator, MAX_CONCURRENT_DOWNLOADS, OrchestratorEvent, ToolPaths,
};
use damla_app_lib::logging::AppLogger;
use damla_app_lib::paths::AppPaths;
use damla_app_lib::platform_process::ProcessRegistry;
use damla_app_lib::tools::ToolManager;
use damla_shared::{
    AppSettings, DownloadJob, DownloadStatus, EnqueueRequest, MediaFormat, SpeedLimit,
    SubtitleMode, ThemeMode, UserErrorCode, VideoQuality, user_friendly_message,
};

const FORBIDDEN_JARGON: &[&str] = &[
    "HLS",
    "DASH",
    "MKV",
    "M3U8",
    "MPD",
    "FFmpeg",
    "yt-dlp",
    "Deno",
    "N_m3u8DL-RE",
    "Muxing",
    "Sidecar",
    "HTTP 206",
    "stderr",
    "exit code",
    "RPS",
];

fn e2e_artifacts_root() -> PathBuf {
    std::env::var_os("DAMLA_E2E_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp/damla-e2e-verify"))
}

async fn ensure_real_tools() -> (AppPaths, ToolPaths) {
    let real_paths = AppPaths::resolve().expect("AppPaths::resolve");
    real_paths.ensure_dirs().expect("ensure_dirs");
    let processes = ProcessRegistry::new();
    let tools = ToolManager::new(real_paths.clone(), processes).expect("ToolManager::new");
    let db = Database::open(&real_paths.db_path)
        .await
        .expect("real db open");
    tools
        .ensure_all_tools(Some(&db))
        .await
        .expect("4 harici araç SHA-256 ile indirilip doğrulanmalı");
    assert!(tools.all_tools_present().await);
    let tool_paths = ToolPaths::from_tool_manager(&tools);
    (real_paths, tool_paths)
}

async fn setup_scenario_env(
    scenario_name: &str,
    tool_paths: ToolPaths,
    speed_limit: SpeedLimit,
) -> (
    PathBuf,
    AppPaths,
    Database,
    ProcessRegistry,
    DownloadOrchestrator,
) {
    let root = e2e_artifacts_root().join(scenario_name);
    let _ = fs::remove_dir_all(&root);
    let data_dir = root.join("data");
    let dl_dir = root.join("downloads");
    let paths = AppPaths::from_root(data_dir, dl_dir.clone());
    paths.ensure_dirs().expect("scenario ensure_dirs");

    let db = Database::open(&paths.db_path).await.expect("scenario db");
    db.save_settings(AppSettings {
        theme: ThemeMode::System,
        download_dir: dl_dir.to_string_lossy().into_owned(),
        speed_limit,
        subtitle_mode: SubtitleMode::Off,
    })
    .await
    .expect("save settings");

    let processes = ProcessRegistry::new();
    let logger = AppLogger::new(paths.log_path.clone());
    let orch = DownloadOrchestrator::with_dependencies(
        db.clone(),
        paths.clone(),
        processes.clone(),
        tool_paths,
        Arc::new(SystemDiskSpaceChecker),
        logger,
        MAX_CONCURRENT_DOWNLOADS,
        MIN_FREE_DISK_BYTES,
    );
    (root, paths, db, processes, orch)
}

async fn wait_for_terminal(
    orch: &DownloadOrchestrator,
    job_id: &str,
    timeout: Duration,
) -> DownloadJob {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(job) = orch.get_job(job_id).await.expect("get_job")
            && matches!(
                job.status,
                DownloadStatus::Completed | DownloadStatus::Failed
            )
        {
            return job;
        }
        assert!(
            Instant::now() < deadline,
            "zaman aşımı: iş {job_id} bitmedi (son durum: {:?})",
            orch.get_job(job_id).await.ok().flatten()
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

fn spawn_progress_counter(
    orch: &DownloadOrchestrator,
) -> (Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
    let counter = Arc::new(AtomicUsize::new(0));
    let counter_clone = Arc::clone(&counter);
    let mut rx = orch.subscribe();
    let handle = tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(OrchestratorEvent::Progress(_)) => {
                    counter_clone.fetch_add(1, Ordering::Relaxed);
                }
                Ok(_) => {}
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
    (counter, handle)
}

fn run_ffprobe_summary(ffprobe: &Path, file: &Path) -> serde_json::Value {
    let out = StdCommand::new(ffprobe)
        .args([
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
        ])
        .arg(file)
        .output()
        .expect("ffprobe run");
    assert!(
        out.status.success(),
        "ffprobe başarısız: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("ffprobe json")
}

fn print_ffprobe_evidence(label: &str, file: &Path, probe: &serde_json::Value) {
    let size = fs::metadata(file).map(|m| m.len()).unwrap_or(0);
    let fmt = probe["format"]["format_name"].as_str().unwrap_or("?");
    let dur = probe["format"]["duration"].as_str().unwrap_or("?");
    let streams = probe["streams"].as_array().cloned().unwrap_or_default();
    println!(
        "=== [{label}] OUTPUT: {} ({size} bytes) ===",
        file.display()
    );
    println!("  format={fmt}, duration={dur}s");
    for s in streams {
        let ct = s["codec_type"].as_str().unwrap_or("?");
        let cn = s["codec_name"].as_str().unwrap_or("?");
        let w = s["width"].as_u64();
        let h = s["height"].as_u64();
        let sr = s["sample_rate"].as_str();
        let br = s["bit_rate"].as_str();
        println!(
            "  stream: type={ct} codec={cn} res={w:?}x{h:?} sample_rate={sr:?} bit_rate={br:?}"
        );
    }
}

fn assert_no_jargon(msg: &str) {
    let lower = msg.to_lowercase();
    for term in FORBIDDEN_JARGON {
        assert!(
            !lower.contains(&term.to_lowercase()),
            "Kullanıcı mesajında yasaklı teknik terim bulundu ({term}): {msg}"
        );
    }
}

fn list_damla_child_processes() -> String {
    let out = StdCommand::new("ps")
        .args(["-eo", "pid,ppid,pgid,stat,comm,args"])
        .output()
        .expect("ps run");
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines()
        .filter(|line| {
            let l = line.to_ascii_lowercase();
            (l.contains("yt-dlp")
                || l.contains("n_m3u8dl-re")
                || l.contains("/damla/bin/ffmpeg")
                || l.contains("/damla/bin/ffprobe")
                || l.contains("/damla/bin/deno"))
                && !l.contains("ps -eo")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
#[ignore = "Gerçek Linux E2E: 4 yönetilen aracı SHA-256 doğrulamasıyla kurar"]
async fn e2e_00_bootstrap_all_four_tools() {
    let (paths, tool_paths) = ensure_real_tools().await;
    println!("Bootstrap tamamlandı: bin_dir={}", paths.bin_dir.display());
    for (name, path, flag) in [
        ("yt-dlp", &tool_paths.yt_dlp, "--version"),
        ("deno", &tool_paths.deno, "--version"),
        ("N_m3u8DL-RE", &tool_paths.nm3u8dl, "--version"),
        ("ffmpeg", &tool_paths.ffmpeg, "-version"),
        ("ffprobe", &tool_paths.ffprobe, "-version"),
    ] {
        let out = StdCommand::new(path).arg(flag).output().expect(name);
        assert!(out.status.success(), "{name} çalışmalı");
        let first_line = String::from_utf8_lossy(&out.stdout)
            .lines()
            .next()
            .unwrap_or("")
            .to_owned();
        println!("  {name}: {} -> {first_line}", path.display());
    }
}

#[tokio::test]
#[ignore = "Gerçek Linux E2E Senaryo 1: YouTube Video (MP4) 1080p + deno + META"]
async fn e2e_01_youtube_mp4_1080p() {
    let (_real_paths, tool_paths) = ensure_real_tools().await;
    let (_root, paths, _db, _proc, orch) = setup_scenario_env(
        "01_youtube_mp4_1080p",
        tool_paths.clone(),
        SpeedLimit::Unlimited,
    )
    .await;

    let url = std::env::var("DAMLA_YT_1080_URL")
        .unwrap_or_else(|_| "https://www.youtube.com/watch?v=K4TOrB7at0Y".to_owned());

    let (progress_events, progress_task) = spawn_progress_counter(&orch);

    let job = orch
        .enqueue(EnqueueRequest::simple(
            &url,
            MediaFormat::VideoMp4,
            VideoQuality::P1080,
        ))
        .await
        .expect("enqueue");

    let done = wait_for_terminal(&orch, &job.id, Duration::from_secs(180)).await;
    progress_task.abort();

    let log_text = fs::read_to_string(&paths.log_path).unwrap_or_default();
    println!("app.log:\n{log_text}");
    println!(
        "  live progress events: {}",
        progress_events.load(Ordering::Relaxed)
    );
    assert_eq!(
        done.status,
        DownloadStatus::Completed,
        "YouTube 1080p MP4 tamamlanmalı; hata={:?}",
        done.error_message
    );
    assert!(
        done.title.as_deref().is_some_and(|t| !t.trim().is_empty()),
        "Başlık META|'dan gelmeli: {done:?}"
    );
    assert!(
        done.thumbnail_url
            .as_deref()
            .is_some_and(|t| t.starts_with("http")),
        "Küçük resim URL'si META|'dan gelmeli: {done:?}"
    );
    println!(
        "  META: title={:?}, thumb={:?}, duration={:?}",
        done.title, done.thumbnail_url, done.duration_secs
    );
    assert!(
        log_text.contains("--js-runtimes deno:"),
        "deno runtime komutta yer almalı"
    );

    let out_path = PathBuf::from(done.output_path.as_deref().expect("output_path"));
    assert!(out_path.is_file());
    assert_eq!(out_path.extension().and_then(|e| e.to_str()), Some("mp4"));
    let probe = run_ffprobe_summary(&tool_paths.ffprobe, &out_path);
    print_ffprobe_evidence("01_youtube_mp4_1080p", &out_path, &probe);
    let streams = probe["streams"].as_array().expect("streams");
    assert!(streams.iter().any(|s| s["codec_type"] == "video"));
    assert!(streams.iter().any(|s| s["codec_type"] == "audio"));
    let video_h = streams
        .iter()
        .find(|s| s["codec_type"] == "video")
        .and_then(|s| s["height"].as_u64())
        .unwrap_or(0);
    assert_eq!(video_h, 1080, "1080p akış indirilmiş olmalı");
    assert!(!Path::new(&done.work_dir).exists(), "work_dir temizlenmeli");
}

#[tokio::test]
#[ignore = "Gerçek Linux E2E Senaryo 2: YouTube Sadece Ses (MP3)"]
async fn e2e_02_youtube_audio_mp3() {
    let (_real_paths, tool_paths) = ensure_real_tools().await;
    let (_root, paths, _db, _proc, orch) =
        setup_scenario_env("02_youtube_mp3", tool_paths.clone(), SpeedLimit::Unlimited).await;

    let url = std::env::var("DAMLA_YT_MP3_URL")
        .unwrap_or_else(|_| "https://www.youtube.com/watch?v=jNQXAC9IVRw".to_owned());

    let job = orch
        .enqueue(EnqueueRequest::simple(
            &url,
            MediaFormat::AudioMp3,
            VideoQuality::Best,
        ))
        .await
        .expect("enqueue");

    let done = wait_for_terminal(&orch, &job.id, Duration::from_secs(120)).await;
    let log_text = fs::read_to_string(&paths.log_path).unwrap_or_default();
    println!("app.log:\n{log_text}");
    assert_eq!(
        done.status,
        DownloadStatus::Completed,
        "YouTube MP3 tamamlanmalı; hata={:?}",
        done.error_message
    );
    let out_path = PathBuf::from(done.output_path.as_deref().expect("output_path"));
    assert!(out_path.is_file());
    assert_eq!(out_path.extension().and_then(|e| e.to_str()), Some("mp3"));
    let probe = run_ffprobe_summary(&tool_paths.ffprobe, &out_path);
    print_ffprobe_evidence("02_youtube_mp3", &out_path, &probe);
    let streams = probe["streams"].as_array().expect("streams");
    assert!(
        streams
            .iter()
            .any(|s| s["codec_type"] == "audio" && s["codec_name"] == "mp3")
    );
    assert!(!streams.iter().any(|s| {
        s["codec_type"] == "video" && s["disposition"]["attached_pic"].as_i64() != Some(1)
    }));
}

#[tokio::test]
#[ignore = "Gerçek Linux E2E Senaryo 3: Doğrudan .mp4 bağlantısı"]
async fn e2e_03_direct_mp4() {
    let (_real_paths, tool_paths) = ensure_real_tools().await;
    let (_root, paths, _db, _proc, orch) =
        setup_scenario_env("03_direct_mp4", tool_paths.clone(), SpeedLimit::Unlimited).await;

    let url = "https://media.w3.org/2010/05/sintel/trailer.mp4";
    let job = orch
        .enqueue(EnqueueRequest::simple(
            url,
            MediaFormat::VideoMp4,
            VideoQuality::Best,
        ))
        .await
        .expect("enqueue");

    let done = wait_for_terminal(&orch, &job.id, Duration::from_secs(120)).await;
    let log_text = fs::read_to_string(&paths.log_path).unwrap_or_default();
    println!("app.log:\n{log_text}");
    assert_eq!(
        done.status,
        DownloadStatus::Completed,
        "Doğrudan MP4 tamamlanmalı; hata={:?}",
        done.error_message
    );
    let out_path = PathBuf::from(done.output_path.as_deref().expect("output_path"));
    assert!(out_path.is_file());
    let probe = run_ffprobe_summary(&tool_paths.ffprobe, &out_path);
    print_ffprobe_evidence("03_direct_mp4", &out_path, &probe);
    let streams = probe["streams"].as_array().expect("streams");
    assert!(streams.iter().any(|s| s["codec_type"] == "video"));
    assert!(streams.iter().any(|s| s["codec_type"] == "audio"));
}

#[tokio::test]
#[ignore = "Gerçek Linux E2E Senaryo 4: Ham .m3u8 (Video MP4 + ayrı ses MP3 + tek parçalı muxed MP3 + AES-128) -> N_m3u8DL-RE"]
async fn e2e_04_raw_m3u8_video_muxed_mp3_and_aes128() {
    let (_real_paths, tool_paths) = ensure_real_tools().await;
    let (_root, paths, _db, _proc, orch) =
        setup_scenario_env("04_raw_m3u8", tool_paths.clone(), SpeedLimit::Unlimited).await;
    let (progress_events, progress_task) = spawn_progress_counter(&orch);

    // 4a) Master .m3u8 (ayrı video + ayrı ses) -> Video MP4 via N_m3u8DL-RE
    let mut req_vid = EnqueueRequest::simple(
        "https://storage.googleapis.com/shaka-demo-assets/angel-one-hls/hls.m3u8",
        MediaFormat::VideoMp4,
        VideoQuality::P480,
    );
    req_vid.title = Some("HLS Master Video".to_owned());
    let j_vid = orch.enqueue(req_vid).await.expect("enqueue 4a");
    let d_vid = wait_for_terminal(&orch, &j_vid.id, Duration::from_secs(120)).await;
    assert_eq!(
        d_vid.status,
        DownloadStatus::Completed,
        "4a HLS MP4 tamamlanmalı; err={:?}",
        d_vid.error_message
    );
    let p_vid = PathBuf::from(d_vid.output_path.as_deref().expect("4a out"));
    let pr_vid = run_ffprobe_summary(&tool_paths.ffprobe, &p_vid);
    print_ffprobe_evidence("04a_hls_master_mp4", &p_vid, &pr_vid);
    assert_eq!(
        p_vid.file_name().and_then(|n| n.to_str()),
        Some("HLS Master Video.mp4")
    );

    // 4b-1) Master .m3u8 (ayrı ses akışlı) -> Sadece Ses (MP3) via N_m3u8DL-RE (`-dv .* -sa best` + ffmpeg)
    let mut req_sep_mp3 = EnqueueRequest::simple(
        "https://storage.googleapis.com/shaka-demo-assets/angel-one-hls/hls.m3u8",
        MediaFormat::AudioMp3,
        VideoQuality::Best,
    );
    req_sep_mp3.title = Some("HLS Separate Audio MP3".to_owned());
    let j_sep = orch.enqueue(req_sep_mp3).await.expect("enqueue 4b-1");
    let d_sep = wait_for_terminal(&orch, &j_sep.id, Duration::from_secs(120)).await;
    assert_eq!(
        d_sep.status,
        DownloadStatus::Completed,
        "4b-1 ayrı ses HLS MP3 tamamlanmalı; err={:?}",
        d_sep.error_message
    );
    let p_sep = PathBuf::from(d_sep.output_path.as_deref().expect("4b-1 out"));
    let pr_sep = run_ffprobe_summary(&tool_paths.ffprobe, &p_sep);
    print_ffprobe_evidence("04b1_hls_separate_audio_mp3", &p_sep, &pr_sep);
    assert!(
        pr_sep["streams"]
            .as_array()
            .expect("streams")
            .iter()
            .any(|s| s["codec_type"] == "audio" && s["codec_name"] == "mp3")
    );

    // 4b-2) Tek parçalı muxed .m3u8 -> Sadece Ses (MP3) via N_m3u8DL-RE (`--auto-select` + ffmpeg)
    let mut req_mux_mp3 = EnqueueRequest::simple(
        "https://test-streams.mux.dev/x36xhzz/url_2/193039199_mp4_h264_aac_ld_7.m3u8",
        MediaFormat::AudioMp3,
        VideoQuality::Best,
    );
    req_mux_mp3.title = Some("HLS Muxed MP3".to_owned());
    let j_mux = orch.enqueue(req_mux_mp3).await.expect("enqueue 4b-2");
    let d_mux = wait_for_terminal(&orch, &j_mux.id, Duration::from_secs(180)).await;
    assert_eq!(
        d_mux.status,
        DownloadStatus::Completed,
        "4b-2 Muxed HLS MP3 tamamlanmalı; err={:?}",
        d_mux.error_message
    );
    let p_mux = PathBuf::from(d_mux.output_path.as_deref().expect("4b-2 out"));
    let pr_mux = run_ffprobe_summary(&tool_paths.ffprobe, &p_mux);
    print_ffprobe_evidence("04b2_hls_muxed_mp3", &p_mux, &pr_mux);
    assert!(
        pr_mux["streams"]
            .as_array()
            .expect("streams")
            .iter()
            .any(|s| s["codec_type"] == "audio" && s["codec_name"] == "mp3")
    );

    // 4c) Gerçek açık AES-128 şifreli .m3u8 (Unified Streaming Tears of Steel AES-128) via N_m3u8DL-RE
    let mut req_aes = EnqueueRequest::simple(
        "https://demo.unified-streaming.com/k8s/features/stable/video/tears-of-steel/tears-of-steel-aes.ism/.m3u8",
        MediaFormat::VideoMp4,
        VideoQuality::P480,
    );
    req_aes.title = Some("HLS AES-128 Video".to_owned());
    let j_aes = orch.enqueue(req_aes).await.expect("enqueue 4c");
    let d_aes = wait_for_terminal(&orch, &j_aes.id, Duration::from_secs(180)).await;
    progress_task.abort();

    let log_text = fs::read_to_string(&paths.log_path).unwrap_or_default();
    let seen_progress = progress_events.load(Ordering::Relaxed);
    println!("app.log:\n{log_text}");
    println!("  N_m3u8DL-RE live progress events: {seen_progress}");
    assert_eq!(
        d_aes.status,
        DownloadStatus::Completed,
        "4c AES-128 HLS MP4 tamamlanmalı; err={:?}",
        d_aes.error_message
    );
    let p_aes = PathBuf::from(d_aes.output_path.as_deref().expect("4c out"));
    let pr_aes = run_ffprobe_summary(&tool_paths.ffprobe, &p_aes);
    print_ffprobe_evidence("04c_hls_aes128_mp4", &p_aes, &pr_aes);
    assert_eq!(
        p_aes.file_name().and_then(|n| n.to_str()),
        Some("HLS AES-128 Video.mp4")
    );

    assert!(
        seen_progress > 0,
        "N_m3u8DL-RE canlı progress olayları yayınlanmalı"
    );
    assert!(log_text.contains("N_m3u8DL-RE"));
    assert!(
        !log_text.contains("Rota 2 fallback deneniyor"),
        "Ham .m3u8 testlerinin tamamı doğrudan N_m3u8DL-RE ile geçmeli, yt-dlp fallback olmamalı!"
    );
}

#[tokio::test]
#[ignore = "Gerçek Linux E2E Senaryo 5: Ham .mpd (DASH) -> N_m3u8DL-RE"]
async fn e2e_05_raw_mpd_dash() {
    let (_real_paths, tool_paths) = ensure_real_tools().await;
    let (_root, paths, _db, _proc, orch) =
        setup_scenario_env("05_raw_mpd", tool_paths.clone(), SpeedLimit::Unlimited).await;
    let (progress_events, progress_task) = spawn_progress_counter(&orch);

    let mut req = EnqueueRequest::simple(
        "https://storage.googleapis.com/shaka-demo-assets/angel-one/dash.mpd",
        MediaFormat::VideoMp4,
        VideoQuality::Best,
    );
    req.title = Some("DASH Angel One".to_owned());
    let job = orch.enqueue(req).await.expect("enqueue");
    let done = wait_for_terminal(&orch, &job.id, Duration::from_secs(120)).await;
    progress_task.abort();

    let log_text = fs::read_to_string(&paths.log_path).unwrap_or_default();
    let seen_progress = progress_events.load(Ordering::Relaxed);
    println!("app.log:\n{log_text}");
    println!("  DASH live progress events: {seen_progress}");
    assert_eq!(
        done.status,
        DownloadStatus::Completed,
        "DASH MPD tamamlanmalı; err={:?}",
        done.error_message
    );
    assert!(
        seen_progress > 0,
        "DASH indirmesinde canlı progress olayları gelmeli"
    );
    assert!(log_text.contains("N_m3u8DL-RE"));
    assert!(
        !log_text.contains("Rota 2 fallback deneniyor"),
        "DASH .mpd doğrudan N_m3u8DL-RE ile tamamlanmalı!"
    );
    let out_path = PathBuf::from(done.output_path.as_deref().expect("out"));
    let probe = run_ffprobe_summary(&tool_paths.ffprobe, &out_path);
    print_ffprobe_evidence("05_raw_mpd_dash", &out_path, &probe);
    let streams = probe["streams"].as_array().expect("streams");
    assert!(streams.iter().any(|s| s["codec_type"] == "video"));
    assert!(streams.iter().any(|s| s["codec_type"] == "audio"));
}

#[tokio::test]
#[ignore = "Gerçek Linux E2E Senaryo 6: Akışta olmayan yüksek çözünürlük seçimi (max <=720p akışta 1080p)"]
async fn e2e_06_higher_resolution_fallback() {
    let (_real_paths, tool_paths) = ensure_real_tools().await;
    let (_root, paths, _db, _proc, orch) = setup_scenario_env(
        "06_resolution_fallback",
        tool_paths.clone(),
        SpeedLimit::Unlimited,
    )
    .await;

    // 6a) Rota 1 (N_m3u8DL-RE): max 576p olan HLS akışta 1080p seçilmesi -> en yakın 768x576
    let mut req_r1 = EnqueueRequest::simple(
        "https://storage.googleapis.com/shaka-demo-assets/angel-one-hls/hls.m3u8",
        MediaFormat::VideoMp4,
        VideoQuality::P1080,
    );
    req_r1.title = Some("Max576p Select 1080p HLS".to_owned());
    let j1 = orch.enqueue(req_r1).await.expect("enqueue 6a");
    let d1 = wait_for_terminal(&orch, &j1.id, Duration::from_secs(120)).await;
    assert_eq!(
        d1.status,
        DownloadStatus::Completed,
        "6a HLS max-576p + 1080p seçimi hatasız tamamlanmalı; err={:?}",
        d1.error_message
    );
    let p1 = PathBuf::from(d1.output_path.as_deref().expect("6a out"));
    let pr1 = run_ffprobe_summary(&tool_paths.ffprobe, &p1);
    print_ffprobe_evidence("06a_hls_max576p_req1080p", &p1, &pr1);

    // 6b) Rota 1 (N_m3u8DL-RE): max 576p olan DASH .mpd akışta 1080p seçilmesi -> en yakın 720x576
    let mut req_r1_dash = EnqueueRequest::simple(
        "https://storage.googleapis.com/shaka-demo-assets/angel-one/dash.mpd",
        MediaFormat::VideoMp4,
        VideoQuality::P1080,
    );
    req_r1_dash.title = Some("Max576p Select 1080p DASH".to_owned());
    let j2 = orch.enqueue(req_r1_dash).await.expect("enqueue 6b");
    let d2 = wait_for_terminal(&orch, &j2.id, Duration::from_secs(120)).await;
    assert_eq!(
        d2.status,
        DownloadStatus::Completed,
        "6b DASH max-576p + 1080p seçimi hatasız tamamlanmalı; err={:?}",
        d2.error_message
    );
    let p2 = PathBuf::from(d2.output_path.as_deref().expect("6b out"));
    let pr2 = run_ffprobe_summary(&tool_paths.ffprobe, &p2);
    print_ffprobe_evidence("06b_dash_max576p_req1080p", &p2, &pr2);

    // 6c) Rota 2 (yt-dlp): max 720p olan gerçek YouTube videosunda 1080p seçilmesi -> 1280x720
    let yt_720_url = std::env::var("DAMLA_YT_LOWRES_URL")
        .unwrap_or_else(|_| "https://www.youtube.com/watch?v=EngW7tLk6R8".to_owned());
    let j3 = orch
        .enqueue(EnqueueRequest::simple(
            &yt_720_url,
            MediaFormat::VideoMp4,
            VideoQuality::P1080,
        ))
        .await
        .expect("enqueue 6c");
    let d3 = wait_for_terminal(&orch, &j3.id, Duration::from_secs(120)).await;

    let log_text = fs::read_to_string(&paths.log_path).unwrap_or_default();
    println!("app.log:\n{log_text}");
    assert_eq!(
        d3.status,
        DownloadStatus::Completed,
        "6c YouTube max-720p + 1080p seçimi hatasız tamamlanmalı; err={:?}",
        d3.error_message
    );
    assert!(
        !log_text.contains("Rota 2 fallback deneniyor"),
        "6a ve 6b doğrudan N_m3u8DL-RE üzerinden tamamlanmalı!"
    );
    let p3 = PathBuf::from(d3.output_path.as_deref().expect("6c out"));
    let pr3 = run_ffprobe_summary(&tool_paths.ffprobe, &p3);
    print_ffprobe_evidence("06c_yt_max720p_req1080p", &p3, &pr3);
    let yt_h = pr3["streams"]
        .as_array()
        .expect("streams")
        .iter()
        .find(|s| s["codec_type"] == "video")
        .and_then(|s| s["height"].as_u64())
        .unwrap_or(0);
    assert_eq!(yt_h, 720, "max 720p akışta 1080p seçilince 720p inmeli");
}

#[tokio::test]
#[ignore = "Gerçek Linux E2E Senaryo 7: Duraklat -> Devam Et (Rota 2 + Rota 1 + Uygulama Yeniden Başlatma Kurtarması)"]
async fn e2e_07_pause_and_resume() {
    let (_real_paths, tool_paths) = ensure_real_tools().await;
    let (_root, paths, _db, _proc, orch) =
        setup_scenario_env("07_pause_resume", tool_paths.clone(), SpeedLimit::Mbps2).await;

    // 7a) Rota 2 (`yt-dlp`) gerçek 30 MB MP4 @ 2 MB/s -> Duraklat -> Devam Et
    let url = "https://test-videos.co.uk/vids/bigbuckbunny/mp4/h264/1080/Big_Buck_Bunny_1080_10s_30MB.mp4";
    let mut req = EnqueueRequest::simple(url, MediaFormat::VideoMp4, VideoQuality::Best);
    req.title = Some("Pause Resume Real MP4".to_owned());
    let job = orch.enqueue(req).await.expect("enqueue 7a");

    let deadline = Instant::now() + Duration::from_secs(60);
    let mid = loop {
        let j = orch.get_job(&job.id).await.expect("get").expect("exists");
        assert_ne!(
            j.status,
            DownloadStatus::Failed,
            "indirme duraklatma öncesi hata verdi: {:?}",
            j.error_message
        );
        if j.status == DownloadStatus::Downloading && j.progress_percent >= 15.0 {
            break j;
        }
        assert!(Instant::now() < deadline, "indirme %15'e ulaşmadı: {j:?}");
        tokio::time::sleep(Duration::from_millis(150)).await;
    };
    println!(
        "7a Duraklatılıyor: percent={:.2}%, downloaded={} B, total={:?}",
        mid.progress_percent, mid.downloaded_bytes, mid.total_bytes
    );

    let paused = orch.pause_job(&job.id).await.expect("pause_job 7a");
    assert_eq!(paused.status, DownloadStatus::Paused);
    let work_dir = PathBuf::from(&paused.work_dir);
    assert!(work_dir.is_dir(), "work_dir duraklatmada korunmalı");

    let partial_entries: Vec<(String, u64)> = fs::read_dir(work_dir.join("out"))
        .expect("out dir")
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            Some((
                e.file_name().to_string_lossy().into_owned(),
                e.metadata().ok()?.len(),
            ))
        })
        .collect();
    println!("7a Duraklatma anında work_dir/out: {partial_entries:?}");
    let partial_size_before: u64 = partial_entries.iter().map(|(_, s)| *s).sum();
    assert!(
        partial_size_before > 1_000_000,
        "en az 1 MB kısmi veri diskte olmalı"
    );

    let ps_paused = list_damla_child_processes();
    assert!(
        ps_paused.is_empty(),
        "duraklatmada yetim süreç kaldı:\n{ps_paused}"
    );

    let resumed = orch.resume_job(&job.id).await.expect("resume_job 7a");
    println!(
        "7a Devam ettirildi: status={:?}, progress={:.2}%, downloaded={} B",
        resumed.status, resumed.progress_percent, resumed.downloaded_bytes
    );
    assert!(resumed.downloaded_bytes >= mid.downloaded_bytes);

    let done = wait_for_terminal(&orch, &job.id, Duration::from_secs(120)).await;
    assert_eq!(
        done.status,
        DownloadStatus::Completed,
        "7a Devam sonrası tamamlanmalı; err={:?}",
        done.error_message
    );
    let out_path = PathBuf::from(done.output_path.as_deref().expect("7a out"));
    let probe = run_ffprobe_summary(&tool_paths.ffprobe, &out_path);
    print_ffprobe_evidence("07a_pause_resume_ytdlp_mp4", &out_path, &probe);
    assert!(!work_dir.exists());

    // 7b) Rota 1 (`N_m3u8DL-RE`) + Uygulama Yeniden Başlatma Kurtarması (`open_and_recover`)
    let mut req_r1 = EnqueueRequest::simple(
        "https://demo.unified-streaming.com/k8s/features/stable/video/tears-of-steel/tears-of-steel-aes.ism/.m3u8",
        MediaFormat::VideoMp4,
        VideoQuality::P480,
    );
    req_r1.title = Some("Restart Recovery HLS".to_owned());
    let j_r1 = orch.enqueue(req_r1).await.expect("enqueue 7b");

    let r1_deadline = Instant::now() + Duration::from_secs(60);
    let r1_mid = loop {
        let j = orch
            .get_job(&j_r1.id)
            .await
            .expect("get r1")
            .expect("exists");
        assert_ne!(
            j.status,
            DownloadStatus::Failed,
            "7b hata verdi: {:?}",
            j.error_message
        );
        if j.status == DownloadStatus::Downloading && j.progress_percent >= 5.0 {
            break j;
        }
        assert!(Instant::now() < r1_deadline, "7b ilerleme başlamadı: {j:?}");
        tokio::time::sleep(Duration::from_millis(150)).await;
    };
    println!(
        "7b Uygulama kapanışı simüle ediliyor (Rota 1 AES-128 @ {:.2}%)",
        r1_mid.progress_percent
    );

    // Kapanış akışı: begin_shutdown + alt süreçleri temizle, ardından veritabanını yeniden aç + open_and_recover!
    orch.begin_shutdown();
    let _ = _proc.terminate_all_async().await;
    orch.shutdown_and_pause_all(Duration::from_secs(5)).await;
    // Ani çökme kurtarmasını da test etmek için durumu geçici olarak `downloading` yazıp `open_and_recover` çağır.
    _db.update_job_status(j_r1.id.clone(), DownloadStatus::Downloading, None)
        .await
        .expect("simulate crash state");
    let ps_closed = list_damla_child_processes();
    assert!(
        ps_closed.is_empty(),
        "kapanış sonrası yetim süreç kaldı:\n{ps_closed}"
    );

    let (reopened_db, recovered_count) = Database::open_and_recover(&paths.db_path)
        .await
        .expect("open_and_recover");
    assert_eq!(
        recovered_count, 1,
        "1 yarım kalan iş Duraklatıldı yapılmalı"
    );
    let recovered_job = reopened_db
        .get_job(j_r1.id.clone())
        .await
        .expect("get recovered")
        .expect("exists");
    assert_eq!(recovered_job.status, DownloadStatus::Paused);
    let r1_work_dir = PathBuf::from(&recovered_job.work_dir);
    assert!(
        r1_work_dir.join("tmp").is_dir(),
        "Rota 1 tmp segmentleri korunmalı"
    );

    // Hız sınırını kaldırıp yeni orkestratör örneğiyle kaldığı yerden sürdür ve tamamla!
    reopened_db
        .save_settings(AppSettings {
            theme: ThemeMode::System,
            download_dir: paths.default_download_dir.to_string_lossy().into_owned(),
            speed_limit: SpeedLimit::Unlimited,
            subtitle_mode: SubtitleMode::Off,
        })
        .await
        .expect("unlimited");
    let new_orch = DownloadOrchestrator::with_dependencies(
        reopened_db,
        paths.clone(),
        ProcessRegistry::new(),
        tool_paths.clone(),
        Arc::new(SystemDiskSpaceChecker),
        AppLogger::new(paths.log_path.clone()),
        MAX_CONCURRENT_DOWNLOADS,
        MIN_FREE_DISK_BYTES,
    );
    new_orch.resume_job(&j_r1.id).await.expect("resume 7b");
    let r1_done = wait_for_terminal(&new_orch, &j_r1.id, Duration::from_secs(180)).await;
    assert_eq!(
        r1_done.status,
        DownloadStatus::Completed,
        "7b Yeniden başlatma sonrası devam eden Rota 1 işi tamamlanmalı; err={:?}",
        r1_done.error_message
    );
    let p_r1 = PathBuf::from(r1_done.output_path.as_deref().expect("7b out"));
    let pr_r1 = run_ffprobe_summary(&tool_paths.ffprobe, &p_r1);
    print_ffprobe_evidence("07b_restart_recovery_nm3u8dl_aes128", &p_r1, &pr_r1);
    assert!(!r1_work_dir.exists());

    let log_text = fs::read_to_string(&paths.log_path).unwrap_or_default();
    assert!(!log_text.contains("Rota 2 fallback deneniyor"));
}

#[tokio::test]
#[ignore = "Gerçek Linux E2E Senaryo 8: İptal -> alt süreç grubu kapanır (ps kanıtı) ve work_dir silinir"]
async fn e2e_08_cancel_kills_process_group_and_deletes_work_dir() {
    let (_real_paths, tool_paths) = ensure_real_tools().await;
    let (_root, paths, _db, processes, orch) =
        setup_scenario_env("08_cancel_orphan", tool_paths.clone(), SpeedLimit::Mbps2).await;

    // 8a) Rota 2 (yt-dlp) iptal + ps yetim süreç kanıtı
    let url = "https://test-videos.co.uk/vids/bigbuckbunny/mp4/h264/1080/Big_Buck_Bunny_1080_10s_30MB.mp4";
    let mut req = EnqueueRequest::simple(url, MediaFormat::VideoMp4, VideoQuality::Best);
    req.title = Some("Cancel Orphan Check Route2".to_owned());
    let job = orch.enqueue(req).await.expect("enqueue 8a");

    let deadline = Instant::now() + Duration::from_secs(30);
    let ps_during = loop {
        let snap = list_damla_child_processes();
        let j = orch.get_job(&job.id).await.expect("get").expect("exists");
        if !snap.is_empty() && j.status == DownloadStatus::Downloading {
            break snap;
        }
        assert!(
            Instant::now() < deadline,
            "8a indirme süreci başlamadı: {j:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    println!("8a İptal öncesi canlı yt-dlp süreç grubu (ps):\n{ps_during}");
    let work_dir = PathBuf::from(&job.work_dir);
    assert!(work_dir.is_dir());

    let cancelled = orch.cancel_job(&job.id).await.expect("cancel_job 8a");
    assert_eq!(cancelled.status, DownloadStatus::Failed);
    assert_eq!(
        cancelled.error_message.as_deref(),
        Some(user_friendly_message(UserErrorCode::Cancelled))
    );
    assert_no_jargon(cancelled.error_message.as_deref().unwrap_or(""));

    tokio::time::sleep(Duration::from_millis(200)).await;
    let ps_after_r2 = list_damla_child_processes();
    println!("8a İptal sonrası ps taraması (boş olmalı): '{ps_after_r2}'");
    assert!(
        ps_after_r2.is_empty(),
        "8a İptal sonrası yetim süreç kaldı:\n{ps_after_r2}"
    );
    assert_eq!(processes.active_count(), 0);
    assert!(!work_dir.exists(), "8a İptal sonrası work_dir silinmeli");

    // 8b) Rota 1 (N_m3u8DL-RE) iptal + ps yetim süreç kanıtı
    let mut req_r1 = EnqueueRequest::simple(
        "https://demo.unified-streaming.com/k8s/features/stable/video/tears-of-steel/tears-of-steel-aes.ism/.m3u8",
        MediaFormat::VideoMp4,
        VideoQuality::P480,
    );
    req_r1.title = Some("Cancel Orphan Check Route1".to_owned());
    let job_r1 = orch.enqueue(req_r1).await.expect("enqueue 8b");

    let r1_deadline = Instant::now() + Duration::from_secs(30);
    let ps_during_r1 = loop {
        let snap = list_damla_child_processes();
        let j = orch
            .get_job(&job_r1.id)
            .await
            .expect("get r1")
            .expect("exists");
        if snap.contains("N_m3u8DL-RE") && j.status == DownloadStatus::Downloading {
            break snap;
        }
        assert!(
            Instant::now() < r1_deadline,
            "8b N_m3u8DL-RE başlamadı: {j:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    println!("8b İptal öncesi canlı N_m3u8DL-RE süreç grubu (ps):\n{ps_during_r1}");
    let work_dir_r1 = PathBuf::from(&job_r1.work_dir);
    assert!(work_dir_r1.is_dir());

    let cancelled_r1 = orch.cancel_job(&job_r1.id).await.expect("cancel_job 8b");
    assert_eq!(cancelled_r1.status, DownloadStatus::Failed);
    assert_eq!(
        cancelled_r1.error_message.as_deref(),
        Some(user_friendly_message(UserErrorCode::Cancelled))
    );

    tokio::time::sleep(Duration::from_millis(200)).await;
    let ps_after_r1 = list_damla_child_processes();
    println!("8b İptal sonrası ps taraması (boş olmalı): '{ps_after_r1}'");
    assert!(
        ps_after_r1.is_empty(),
        "8b İptal sonrası yetim süreç kaldı:\n{ps_after_r1}"
    );
    assert_eq!(processes.active_count(), 0);
    assert!(!work_dir_r1.exists(), "8b İptal sonrası work_dir silinmeli");

    let dl_files: Vec<_> = fs::read_dir(&paths.default_download_dir)
        .expect("dl dir")
        .collect();
    assert!(
        dl_files.is_empty(),
        "İptal sonrası hedef klasör boş kalmalı"
    );
}

#[tokio::test]
#[ignore = "Gerçek Linux E2E Senaryo 9: Geçersiz link ve ulaşılamayan adres -> sade Türkçe hata, yarım dosya yok"]
async fn e2e_09_invalid_and_unreachable_urls() {
    let (_real_paths, tool_paths) = ensure_real_tools().await;
    let (_root, paths, _db, _proc, orch) = setup_scenario_env(
        "09_invalid_unreachable",
        tool_paths.clone(),
        SpeedLimit::Unlimited,
    )
    .await;

    // 9a) Geçersiz bağlantılar -> enqueue aşamasında sade Türkçe hata
    for bad in ["", "merhaba-dunya", "ftp://example.com/video.mp4"] {
        let err = orch
            .enqueue(EnqueueRequest::simple(
                bad,
                MediaFormat::VideoMp4,
                VideoQuality::Best,
            ))
            .await
            .expect_err("geçersiz URL reddedilmeli");
        let msg = err.to_string();
        println!("9a invalid '{bad}' -> '{msg}'");
        assert_eq!(msg, user_friendly_message(UserErrorCode::InvalidUrl));
        assert_no_jargon(&msg);
    }

    // 9b) Ulaşılamayan DNS adresi -> NetworkDisconnected
    let j_dns = orch
        .enqueue(EnqueueRequest::simple(
            "https://damla-unreachable-host.invalid/video.mp4",
            MediaFormat::VideoMp4,
            VideoQuality::Best,
        ))
        .await
        .expect("enqueue dns");
    let f_dns = wait_for_terminal(&orch, &j_dns.id, Duration::from_secs(60)).await;
    assert_eq!(f_dns.status, DownloadStatus::Failed);
    let dns_msg = f_dns.error_message.as_deref().expect("dns err msg");
    println!("9b unreachable DNS -> '{dns_msg}'");
    assert_eq!(
        dns_msg,
        user_friendly_message(UserErrorCode::NetworkDisconnected)
    );
    assert_no_jargon(dns_msg);
    assert!(f_dns.output_path.is_none());

    // 9c) Reddedilen yerel port (.m3u8) -> NetworkDisconnected
    let j_port = orch
        .enqueue(EnqueueRequest::simple(
            "http://127.0.0.1:1/nonexistent.m3u8",
            MediaFormat::VideoMp4,
            VideoQuality::Best,
        ))
        .await
        .expect("enqueue port");
    let f_port = wait_for_terminal(&orch, &j_port.id, Duration::from_secs(60)).await;
    assert_eq!(f_port.status, DownloadStatus::Failed);
    let port_msg = f_port.error_message.as_deref().expect("port err msg");
    println!("9c connection refused (.m3u8) -> '{port_msg}'");
    assert_eq!(
        port_msg,
        user_friendly_message(UserErrorCode::NetworkDisconnected)
    );
    assert_no_jargon(port_msg);
    assert!(f_port.output_path.is_none());

    // 9d) HTTP 404 bulunamayan medya adresi -> UnsupportedSource (ağ kopması değil!)
    let j_404 = orch
        .enqueue(EnqueueRequest::simple(
            "https://media.w3.org/2010/05/sintel/does-not-exist-404.mp4",
            MediaFormat::VideoMp4,
            VideoQuality::Best,
        ))
        .await
        .expect("enqueue 404");
    let f_404 = wait_for_terminal(&orch, &j_404.id, Duration::from_secs(60)).await;
    assert_eq!(f_404.status, DownloadStatus::Failed);
    let msg_404 = f_404.error_message.as_deref().expect("404 err msg");
    println!("9d HTTP 404 -> '{msg_404}'");
    assert_eq!(
        msg_404,
        user_friendly_message(UserErrorCode::UnsupportedSource)
    );
    assert_no_jargon(msg_404);
    assert!(f_404.output_path.is_none());

    // Hedef klasörde kesinlikle yarım/bozuk dosya olmamalı
    let dl_entries: Vec<_> = fs::read_dir(&paths.default_download_dir)
        .expect("read dl dir")
        .filter_map(|e| e.ok())
        .collect();
    assert!(
        dl_entries.is_empty(),
        "Hatalı indirmelerde hedef klasörde yarım/bozuk dosya kalmamalı: {dl_entries:?}"
    );
}
