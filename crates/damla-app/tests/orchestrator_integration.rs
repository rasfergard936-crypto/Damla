#![forbid(unsafe_code)]
#![cfg(unix)]

use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use damla_app_lib::db::Database;
use damla_app_lib::engine::disk::{DiskSpaceChecker, MIN_FREE_DISK_BYTES};
use damla_app_lib::engine::route1_nm3u8dl::{
    Mp3StreamStrategy, Route1Params, VideoResolutionChoice, build_meta_discovery_args,
    parse_nm3u8dl_meta_json, plan_mp3_strategy, select_video_resolution,
};
use damla_app_lib::engine::{DownloadOrchestrator, MAX_CONCURRENT_DOWNLOADS, ToolPaths};
use damla_app_lib::logging::AppLogger;
use damla_app_lib::paths::AppPaths;
use damla_app_lib::platform_process::ProcessRegistry;
use damla_shared::{
    AppSettings, DownloadJob, DownloadStatus, EnqueueRequest, InlineManifest, ManifestKind,
    MediaFormat, SpeedLimit, SubtitleMode, ThemeMode, UserErrorCode, VideoQuality,
    user_friendly_message,
};
use tokio::process::Command;

struct FixedDiskChecker(u64);

impl DiskSpaceChecker for FixedDiskChecker {
    fn available_bytes(&self, _target_dir: &Path) -> io::Result<u64> {
        Ok(self.0)
    }
}

fn write_exec_script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, body).expect("script yazılmalı");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("chmod 0755");
    path
}

fn default_valid_ffprobe_script(dir: &Path) -> PathBuf {
    write_exec_script(
        dir,
        "ffprobe",
        r#"#!/bin/sh
FILE=""
for arg in "$@"; do
  FILE="$arg"
done
case "$FILE" in
  *.mp3)
    printf '{"streams":[{"codec_type":"audio","codec_name":"mp3"}],"format":{"format_name":"mp3","duration":"12.5"}}\n'
    ;;
  *)
    printf '{"streams":[{"codec_type":"video","codec_name":"h264"},{"codec_type":"audio","codec_name":"aac"}],"format":{"format_name":"mov,mp4,m4a,3gp,3g2,mj2","duration":"12.5"}}\n'
    ;;
esac
exit 0
"#,
    )
}

fn default_noop_ffmpeg_script(dir: &Path, log_path: &Path) -> PathBuf {
    let log = log_path.to_string_lossy();
    write_exec_script(
        dir,
        "ffmpeg",
        &format!(
            r#"#!/bin/sh
printf '%s\n' "$*" >> "{log}"
OUT=""
for arg in "$@"; do
  OUT="$arg"
done
printf 'FAKE_MEDIA_DATA_OK' > "$OUT"
exit 0
"#
        ),
    )
}

async fn wait_for_job_state<F>(
    orch: &DownloadOrchestrator,
    job_id: &str,
    timeout: Duration,
    predicate: F,
) -> DownloadJob
where
    F: Fn(&DownloadJob) -> bool,
{
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(job) = orch.get_job(job_id).await.expect("get_job")
            && predicate(&job)
        {
            return job;
        }
        assert!(
            Instant::now() < deadline,
            "zaman aşımı: iş {job_id} beklenen duruma ulaşmadı (son durum: {:?})",
            orch.get_job(job_id).await.ok().flatten()
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

async fn setup_test_env(
    disk_bytes: u64,
    tool_paths: ToolPaths,
) -> (tempfile::TempDir, AppPaths, Database, DownloadOrchestrator) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let data_dir = tmp.path().join("data");
    let dl_dir = tmp.path().join("downloads");
    let paths = AppPaths::from_root(data_dir, dl_dir.clone());
    paths.ensure_dirs().expect("ensure_dirs");

    let db = Database::open(&paths.db_path).await.expect("db open");
    db.save_settings(AppSettings {
        theme: ThemeMode::System,
        download_dir: dl_dir.to_string_lossy().into_owned(),
        speed_limit: SpeedLimit::Unlimited,
        subtitle_mode: SubtitleMode::Off,
    })
    .await
    .expect("save settings");

    let processes = ProcessRegistry::new();
    let logger = AppLogger::new(paths.log_path.clone());
    let orch = DownloadOrchestrator::with_dependencies(
        db.clone(),
        paths.clone(),
        processes,
        tool_paths,
        Arc::new(FixedDiskChecker(disk_bytes)),
        logger,
        MAX_CONCURRENT_DOWNLOADS,
        MIN_FREE_DISK_BYTES,
    );
    (tmp, paths, db, orch)
}

#[tokio::test]
async fn queue_enforces_max_two_concurrent_downloads_and_promotes_queued_jobs() {
    let bin_tmp = tempfile::tempdir().expect("bin tmp");
    let release_file = bin_tmp.path().join("release_gate");
    let active_dir = bin_tmp.path().join("active");
    let max_log = bin_tmp.path().join("max_seen.log");
    fs::create_dir_all(&active_dir).expect("active dir");

    let yt_dlp = write_exec_script(
        bin_tmp.path(),
        "yt-dlp",
        &format!(
            r#"#!/bin/sh
MARKER="{active_dir}/$$"
touch "$MARKER"
COUNT=$(ls -1 "{active_dir}" | wc -l)
echo "$COUNT" >> "{max_log}"
FINAL_FILE=""
OUT_TMPL=""
PREV=""
for arg in "$@"; do
  if [ "$PREV" = "after_move:filepath" ]; then
    FINAL_FILE="$arg"
  fi
  if [ "$PREV" = "-o" ]; then
    OUT_TMPL="$arg"
  fi
  PREV="$arg"
done
while [ ! -f "{release_file}" ]; do
  sleep 0.03
done
OUT_DIR=$(dirname "$OUT_TMPL")
mkdir -p "$OUT_DIR"
OUT_PATH="$OUT_DIR/media.mp4"
printf 'VIDEO_PAYLOAD' > "$OUT_PATH"
printf '%s\n' "$OUT_PATH" > "$FINAL_FILE"
rm -f "$MARKER"
exit 0
"#,
            active_dir = active_dir.display(),
            max_log = max_log.display(),
            release_file = release_file.display()
        ),
    );
    let ffprobe = default_valid_ffprobe_script(bin_tmp.path());
    let ffmpeg = default_noop_ffmpeg_script(bin_tmp.path(), &bin_tmp.path().join("ff.log"));
    let deno = write_exec_script(bin_tmp.path(), "deno", "#!/bin/sh\nexit 0\n");
    let nm3u8 = write_exec_script(bin_tmp.path(), "N_m3u8DL-RE", "#!/bin/sh\nexit 0\n");

    let tool_paths = ToolPaths {
        bin_dir: bin_tmp.path().to_path_buf(),
        yt_dlp,
        deno,
        nm3u8dl: nm3u8,
        ffmpeg,
        ffprobe,
    };

    let (_tmp, _paths, _db, orch) = setup_test_env(2 * 1024 * 1024 * 1024, tool_paths).await;

    let mut job_ids = Vec::new();
    for idx in 1..=4 {
        let mut req = EnqueueRequest::simple(
            format!("https://example.com/watch/{idx}"),
            MediaFormat::VideoMp4,
            VideoQuality::Best,
        );
        req.title = Some(format!("Video {idx}"));
        let job = orch.enqueue(req).await.expect("enqueue");
        job_ids.push(job.id);
    }

    // İlk 2 işin eşzamanlı aktifleşmesini bekle.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let count = fs::read_dir(&active_dir).expect("read_dir").count();
        if count == 2 {
            break;
        }
        assert!(Instant::now() < deadline, "2 aktif iş başlamadı");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    // 3. ve 4. işler kesinlikle `Sırada` (Queued) bekliyor olmalı ve aktif sayısı <= 2 olmalı.
    tokio::time::sleep(Duration::from_millis(120)).await;
    assert_eq!(orch.active_count(), 2);
    for id in &job_ids[2..] {
        let j = orch.get_job(id).await.expect("get").expect("exists");
        assert_eq!(j.status, DownloadStatus::Queued);
    }

    // Kapıyı aç: tüm 4 iş sırayla tamamlanmalı.
    fs::write(&release_file, b"go").expect("release");

    for id in &job_ids {
        let done = wait_for_job_state(&orch, id, Duration::from_secs(8), |j| {
            j.status == DownloadStatus::Completed
        })
        .await;
        assert!(Path::new(done.output_path.as_deref().expect("out")).is_file());
    }

    // Hiçbir anda eşzamanlı aktif süreç sayısı 2'yi geçmemiş olmalı.
    let seen = fs::read_to_string(&max_log).expect("max log");
    let max_concurrent_seen = seen
        .lines()
        .filter_map(|l| l.trim().parse::<usize>().ok())
        .max()
        .unwrap_or(0);
    assert!(
        max_concurrent_seen <= 2,
        "eşzamanlı sınır aşıldı: {max_concurrent_seen}"
    );
    assert_eq!(orch.list_history(None).await.expect("hist").len(), 4);
}

#[tokio::test]
async fn rejects_download_when_free_disk_space_below_200mb() {
    let bin_tmp = tempfile::tempdir().expect("bin tmp");
    let marker = bin_tmp.path().join("ytdlp_was_called");
    let yt_dlp = write_exec_script(
        bin_tmp.path(),
        "yt-dlp",
        &format!("#!/bin/sh\ntouch \"{}\"\nexit 0\n", marker.display()),
    );
    let tool_paths = ToolPaths {
        bin_dir: bin_tmp.path().to_path_buf(),
        yt_dlp,
        deno: bin_tmp.path().join("deno"),
        nm3u8dl: bin_tmp.path().join("N_m3u8DL-RE"),
        ffmpeg: bin_tmp.path().join("ffmpeg"),
        ffprobe: bin_tmp.path().join("ffprobe"),
    };

    // 199 MB (< 200 MB)
    let (_tmp, paths, _db, orch) = setup_test_env(199 * 1024 * 1024, tool_paths).await;

    let job = orch
        .enqueue(EnqueueRequest::simple(
            "https://example.com/watch/disk-full",
            MediaFormat::VideoMp4,
            VideoQuality::Best,
        ))
        .await
        .expect("enqueue");

    let failed = wait_for_job_state(&orch, &job.id, Duration::from_secs(5), |j| {
        j.status == DownloadStatus::Failed
    })
    .await;

    assert_eq!(
        failed.error_message.as_deref(),
        Some(user_friendly_message(UserErrorCode::InsufficientDiskSpace))
    );
    assert!(
        !marker.exists(),
        "disk alanı yetersizken indirme motoru başlatılmamalı"
    );
    assert!(paths.log_path.is_file(), "hata app.log dosyasına yazılmalı");
}

#[tokio::test]
async fn route1_selects_resolution_from_meta_json_and_handles_mp3_separate_vs_muxed() {
    let bin_tmp = tempfile::tempdir().expect("bin tmp");
    let args_log = bin_tmp.path().join("nm3u8dl_args.log");
    let ffmpeg_log = bin_tmp.path().join("ffmpeg_args.log");
    let mode_file = bin_tmp.path().join("meta_mode.txt");

    // Sahte N_m3u8DL-RE: `--skip-download` anında mode_file'a göre BOM'lu meta.json yazar;
    // indirme anında tüm argümanları loglar ve çıktı dosyası üretir.
    let nm3u8 = write_exec_script(
        bin_tmp.path(),
        "N_m3u8DL-RE",
        &format!(
            r#"#!/bin/sh
printf '%s\n' "$*" >> "{args_log}"
IS_SKIP=0
TMP_DIR=""
SAVE_DIR=""
IS_DROP_VIDEO=0
PREV=""
for arg in "$@"; do
  if [ "$arg" = "--skip-download" ]; then IS_SKIP=1; fi
  if [ "$arg" = "-dv" ]; then IS_DROP_VIDEO=1; fi
  if [ "$PREV" = "--tmp-dir" ]; then TMP_DIR="$arg"; fi
  if [ "$PREV" = "--save-dir" ]; then SAVE_DIR="$arg"; fi
  PREV="$arg"
done

MODE=$(cat "{mode_file}")
if [ "$IS_SKIP" = "1" ]; then
  mkdir -p "$TMP_DIR/media"
  if [ "$MODE" = "master" ]; then
    printf '\357\273\277[{{"Resolution":"1920x1080","Bandwidth":5000000}},{{"Resolution":"1280x720","Bandwidth":2500000}},{{"MediaType":"AUDIO","Language":"tr"}}]\n' > "$TMP_DIR/media/meta.json"
  elif [ "$MODE" = "only_high" ]; then
    printf '\357\273\277[{{"Resolution":"1920x1080","Bandwidth":5000000}},{{"Resolution":"1280x720","Bandwidth":2500000}}]\n' > "$TMP_DIR/media/meta.json"
  else
    printf '\357\273\277[{{"Extension":"ts","SegmentsCount":3}}]\n' > "$TMP_DIR/media/meta.json"
  fi
  exit 0
fi

mkdir -p "$SAVE_DIR"
printf 'Vid 1280x720 | 2500 Kbps ━━ 5/10 50.00%% 5.00MB/10.00MB 2.50MBps 00:00:02\n'
printf 'Vid 1280x720 | 2500 Kbps ━━ 10/10 100.00%% 10.00MB/10.00MB 2.50MBps 00:00:00\n'
if [ "$IS_DROP_VIDEO" = "1" ]; then
  printf 'RAW_AUDIO_STREAM' > "$SAVE_DIR/media.m4a"
elif [ "$MODE" = "muxed" ]; then
  printf 'RAW_MUXED_TS' > "$SAVE_DIR/media.ts"
else
  printf 'VALID_MP4_DATA' > "$SAVE_DIR/media.mp4"
fi
exit 0
"#,
            args_log = args_log.display(),
            mode_file = mode_file.display()
        ),
    );
    let ffmpeg = default_noop_ffmpeg_script(bin_tmp.path(), &ffmpeg_log);
    let ffprobe = default_valid_ffprobe_script(bin_tmp.path());
    let yt_dlp = write_exec_script(bin_tmp.path(), "yt-dlp", "#!/bin/sh\nexit 1\n");
    let deno = write_exec_script(bin_tmp.path(), "deno", "#!/bin/sh\nexit 0\n");

    let tool_paths = ToolPaths {
        bin_dir: bin_tmp.path().to_path_buf(),
        yt_dlp,
        deno,
        nm3u8dl: nm3u8,
        ffmpeg,
        ffprobe,
    };

    let (_tmp, _paths, _db, orch) = setup_test_env(5 * 1024 * 1024 * 1024, tool_paths).await;

    // 1. Özel çözünürlük (720p) -> meta.json'dan 1280x720 seçilmeli
    fs::write(&mode_file, "master").expect("mode");
    let job_720 = orch
        .enqueue(EnqueueRequest::simple(
            "https://cdn.example.com/stream/master.m3u8",
            MediaFormat::VideoMp4,
            VideoQuality::P720,
        ))
        .await
        .expect("enqueue 720p");
    wait_for_job_state(&orch, &job_720.id, Duration::from_secs(5), |j| {
        j.status == DownloadStatus::Completed
    })
    .await;

    let log1 = fs::read_to_string(&args_log).expect("log1");
    assert!(!log1.contains("--no-config"));
    assert!(log1.contains(r#"res="1280x720":for=best"#));
    assert!(log1.contains("--drop-subtitle all"));
    assert!(log1.contains("--check-segments-count"));
    assert!(log1.contains("-mt"));

    // 2. Hedef 480p yok (en düşük 720p) -> `best` fallback
    fs::write(&args_log, "").expect("clear");
    fs::write(&mode_file, "only_high").expect("mode");
    let job_480 = orch
        .enqueue(EnqueueRequest::simple(
            "https://cdn.example.com/stream/high.m3u8",
            MediaFormat::VideoMp4,
            VideoQuality::P480,
        ))
        .await
        .expect("enqueue 480p");
    wait_for_job_state(&orch, &job_480.id, Duration::from_secs(5), |j| {
        j.status == DownloadStatus::Completed
    })
    .await;
    let log2 = fs::read_to_string(&args_log).expect("log2");
    assert!(log2.contains("-sv best"));

    // 3. Ayrı ses akışı olan manifestte MP3 -> `-dv .* -sa best` + `ffmpeg -vn -c:a libmp3lame -q:a 2`
    fs::write(&args_log, "").expect("clear");
    fs::write(&ffmpeg_log, "").expect("clear");
    fs::write(&mode_file, "master").expect("mode");
    let job_mp3_sep = orch
        .enqueue(EnqueueRequest::simple(
            "https://cdn.example.com/stream/audio.m3u8",
            MediaFormat::AudioMp3,
            VideoQuality::Best,
        ))
        .await
        .expect("enqueue mp3 sep");
    let done_sep = wait_for_job_state(&orch, &job_mp3_sep.id, Duration::from_secs(5), |j| {
        j.status == DownloadStatus::Completed
    })
    .await;
    assert!(
        done_sep
            .output_path
            .as_deref()
            .expect("mp3")
            .ends_with(".mp3")
    );
    let log3 = fs::read_to_string(&args_log).expect("log3");
    assert!(log3.contains("-dv .* -sa best"));
    let ff3 = fs::read_to_string(&ffmpeg_log).expect("ff3");
    assert!(ff3.contains("-vn -c:a libmp3lame -q:a 2"));

    // 4. Tek parçalı muxed .m3u8 için MP3 -> `--auto-select` + `ffmpeg -vn -c:a libmp3lame -q:a 2`
    fs::write(&args_log, "").expect("clear");
    fs::write(&ffmpeg_log, "").expect("clear");
    fs::write(&mode_file, "muxed").expect("mode");
    let job_mp3_mux = orch
        .enqueue(EnqueueRequest::simple(
            "https://cdn.example.com/stream/muxed.m3u8",
            MediaFormat::AudioMp3,
            VideoQuality::Best,
        ))
        .await
        .expect("enqueue mp3 mux");
    let done_mux = wait_for_job_state(&orch, &job_mp3_mux.id, Duration::from_secs(5), |j| {
        j.status == DownloadStatus::Completed
    })
    .await;
    assert!(
        done_mux
            .output_path
            .as_deref()
            .expect("mp3")
            .ends_with(".mp3")
    );
    let log4 = fs::read_to_string(&args_log).expect("log4");
    assert!(log4.contains("--auto-select"));
    assert!(!log4.contains("-dv .*"));
    let ff4 = fs::read_to_string(&ffmpeg_log).expect("ff4");
    assert!(ff4.contains("-vn -c:a libmp3lame -q:a 2"));
}

#[tokio::test]
async fn route1_fallback_guards_pure_blob_and_drm_while_falling_back_valid_http() {
    let bin_tmp = tempfile::tempdir().expect("bin tmp");
    let ytdlp_called = bin_tmp.path().join("ytdlp_called.log");
    let nm3u8_err = bin_tmp.path().join("nm3u8_err.txt");

    let nm3u8 = write_exec_script(
        bin_tmp.path(),
        "N_m3u8DL-RE",
        &format!(
            r#"#!/bin/sh
cat "{nm3u8_err}" >&2
exit 1
"#,
            nm3u8_err = nm3u8_err.display()
        ),
    );
    let yt_dlp = write_exec_script(
        bin_tmp.path(),
        "yt-dlp",
        &format!(
            r#"#!/bin/sh
printf '%s\n' "$*" >> "{ytdlp_called}"
FINAL_FILE=""
OUT_TMPL=""
PREV=""
for arg in "$@"; do
  if [ "$PREV" = "after_move:filepath" ]; then FINAL_FILE="$arg"; fi
  if [ "$PREV" = "-o" ]; then OUT_TMPL="$arg"; fi
  PREV="$arg"
done
OUT_DIR=$(dirname "$OUT_TMPL")
mkdir -p "$OUT_DIR"
OUT_PATH="$OUT_DIR/media.mp4"
printf 'FALLBACK_MP4' > "$OUT_PATH"
printf '%s\n' "$OUT_PATH" > "$FINAL_FILE"
exit 0
"#,
            ytdlp_called = ytdlp_called.display()
        ),
    );
    let ffprobe = default_valid_ffprobe_script(bin_tmp.path());
    let ffmpeg = default_noop_ffmpeg_script(bin_tmp.path(), &bin_tmp.path().join("ff.log"));
    let deno = write_exec_script(bin_tmp.path(), "deno", "#!/bin/sh\nexit 0\n");

    let tool_paths = ToolPaths {
        bin_dir: bin_tmp.path().to_path_buf(),
        yt_dlp,
        deno,
        nm3u8dl: nm3u8,
        ffmpeg,
        ffprobe,
    };

    let (_tmp, _paths, _db, orch) = setup_test_env(5 * 1024 * 1024 * 1024, tool_paths).await;

    // 1. Saf yerel `blob:` (page_url yok) -> yt-dlp ASLA çağrılmamalı!
    fs::write(&nm3u8_err, "network parse error").expect("err");
    let pure_blob_req = EnqueueRequest {
        url: "blob:https://site.example/550e8400-e29b".to_owned(),
        page_url: None,
        title: Some("Yerel Blob".to_owned()),
        format: MediaFormat::VideoMp4,
        quality: VideoQuality::Best,
        headers: Vec::new(),
        base_url: Some("https://cdn.example.com/hls/".to_owned()),
        inline_manifest: Some(InlineManifest {
            content: "#EXTM3U\n#EXT-X-ENDLIST\n".to_owned(),
            kind: ManifestKind::M3u8,
            base_url: None,
        }),
    };
    let blob_job = orch.enqueue(pure_blob_req).await.expect("enqueue blob");
    wait_for_job_state(&orch, &blob_job.id, Duration::from_secs(5), |j| {
        j.status == DownloadStatus::Failed
    })
    .await;
    assert!(
        !ytdlp_called.exists(),
        "saf yerel blob: dosyası kesinlikle yt-dlp'ye yollanmamalı"
    );

    // 2. DRM hatası (geçerli https URL olsa bile) -> yt-dlp ASLA çağrılmamalı!
    fs::write(&nm3u8_err, "ERROR: Widevine DRM protected stream").expect("err");
    let drm_job = orch
        .enqueue(EnqueueRequest::simple(
            "https://cdn.example.com/drm/master.m3u8",
            MediaFormat::VideoMp4,
            VideoQuality::Best,
        ))
        .await
        .expect("enqueue drm");
    let drm_failed = wait_for_job_state(&orch, &drm_job.id, Duration::from_secs(5), |j| {
        j.status == DownloadStatus::Failed
    })
    .await;
    assert_eq!(
        drm_failed.error_message.as_deref(),
        Some(user_friendly_message(UserErrorCode::DrmProtected))
    );
    assert!(
        !ytdlp_called.exists(),
        "DRM korumalı akışta yt-dlp fallback yapılmamalı"
    );

    // 3. `blob:` + geçerli `https://` page_url (DRM dışı) -> yt-dlp `page_url` ile sessiz fallback yapıp tamamlamalı!
    fs::write(&nm3u8_err, "segment 404").expect("err");
    let blob_with_page = EnqueueRequest {
        url: "blob:https://site.example/9999".to_owned(),
        page_url: Some("https://site.example/watch/9999".to_owned()),
        title: Some("Fallback Video".to_owned()),
        format: MediaFormat::VideoMp4,
        quality: VideoQuality::Best,
        headers: Vec::new(),
        base_url: None,
        inline_manifest: Some(InlineManifest {
            content: "#EXTM3U\n".to_owned(),
            kind: ManifestKind::M3u8,
            base_url: None,
        }),
    };
    let fb_job = orch.enqueue(blob_with_page).await.expect("enqueue fb");
    let fb_done = wait_for_job_state(&orch, &fb_job.id, Duration::from_secs(5), |j| {
        j.status == DownloadStatus::Completed
    })
    .await;
    assert!(fb_done.output_path.is_some());
    let called_args = fs::read_to_string(&ytdlp_called).expect("ytdlp called");
    assert!(called_args.contains("https://site.example/watch/9999"));
}

#[tokio::test]
async fn route2_deletes_stale_final_path_retries_403_with_impersonate_and_parses_meta_prog() {
    let bin_tmp = tempfile::tempdir().expect("bin tmp");
    let ytdlp_log = bin_tmp.path().join("ytdlp_attempts.log");

    // 1. denemede final_path.txt'nin silinmiş olduğunu doğrular, 403/Cloudflare ile çıkar.
    // 2. denemede `--impersonate chrome` ile çağrıldığını ve final_path.txt'nin tekrar temizlendiğini doğrular,
    //    META| ve PROG| satırlarını basar ve geçerli çıktı yazar.
    let yt_dlp = write_exec_script(
        bin_tmp.path(),
        "yt-dlp",
        &format!(
            r#"#!/bin/sh
printf '%s\n' "$*" >> "{ytdlp_log}"
HAS_IMP=0
FINAL_FILE=""
OUT_TMPL=""
PREV=""
for arg in "$@"; do
  if [ "$PREV" = "--impersonate" ] && [ "$arg" = "chrome" ]; then HAS_IMP=1; fi
  if [ "$PREV" = "after_move:filepath" ]; then FINAL_FILE="$arg"; fi
  if [ "$PREV" = "-o" ]; then OUT_TMPL="$arg"; fi
  PREV="$arg"
done

# Her çalıştırma öncesi final_path.txt mutlaka silinmiş olmalı!
if [ -e "$FINAL_FILE" ]; then
  echo "ERROR: stale final_path.txt was NOT deleted before run!" >&2
  exit 99
fi

if [ "$HAS_IMP" = "0" ]; then
  echo "/stale/from/failed/attempt.mp4" > "$FINAL_FILE"
  echo "ERROR: unable to download webpage: HTTP Error 403: Forbidden (Cloudflare)" >&2
  exit 1
fi

echo "META|Harika | Belgesel|https://cdn.example.com/thumb.jpg|142.6"
echo "PROG|downloading|3000|10000|NA|1000|7"
echo "PROG|downloading|1000|10000|NA|900|9"
echo "PROG|downloading|10000|10000|NA|2000|0"
echo "PROG|finished|10000|10000|NA|NA|0"

OUT_DIR=$(dirname "$OUT_TMPL")
mkdir -p "$OUT_DIR"
OUT_PATH="$OUT_DIR/media.mp4"
printf 'VALID_MP4_STREAM' > "$OUT_PATH"
printf '%s\n' "$OUT_PATH" > "$FINAL_FILE"
exit 0
"#,
            ytdlp_log = ytdlp_log.display()
        ),
    );
    let ffprobe = default_valid_ffprobe_script(bin_tmp.path());
    let ffmpeg = default_noop_ffmpeg_script(bin_tmp.path(), &bin_tmp.path().join("ff.log"));
    let deno = write_exec_script(bin_tmp.path(), "deno", "#!/bin/sh\nexit 0\n");
    let nm3u8 = write_exec_script(bin_tmp.path(), "N_m3u8DL-RE", "#!/bin/sh\nexit 0\n");

    let tool_paths = ToolPaths {
        bin_dir: bin_tmp.path().to_path_buf(),
        yt_dlp,
        deno,
        nm3u8dl: nm3u8,
        ffmpeg,
        ffprobe,
    };

    let (_tmp, paths, _db, orch) = setup_test_env(5 * 1024 * 1024 * 1024, tool_paths).await;

    let job = orch
        .enqueue(EnqueueRequest::simple(
            "https://example.com/watch/waf-test",
            MediaFormat::VideoMp4,
            VideoQuality::P1080,
        ))
        .await
        .expect("enqueue");

    let done = wait_for_job_state(&orch, &job.id, Duration::from_secs(5), |j| {
        j.status == DownloadStatus::Completed
    })
    .await;

    assert_eq!(done.title.as_deref(), Some("Harika | Belgesel"));
    assert_eq!(
        done.thumbnail_url.as_deref(),
        Some("https://cdn.example.com/thumb.jpg")
    );
    assert_eq!(done.duration_secs, Some(143));
    let out_path = PathBuf::from(done.output_path.as_deref().expect("out_path"));
    assert!(out_path.is_file());
    assert_eq!(
        out_path.file_name().and_then(|s| s.to_str()),
        Some("Harika Belgesel.mp4")
    );
    // Tamamlandıktan sonra work_dir temizlenmiş olmalı.
    assert!(!Path::new(&done.work_dir).exists());

    let attempts = fs::read_to_string(&ytdlp_log).expect("attempts");
    let lines: Vec<&str> = attempts.lines().collect();
    assert_eq!(
        lines.len(),
        2,
        "403 sonrası tam 1 kez --impersonate chrome denenmeli"
    );
    assert!(!lines[0].contains("--impersonate"));
    assert!(lines[1].contains("--impersonate chrome"));
    assert!(!attempts.contains("--cookies-from-browser"));
    assert!(paths.log_path.is_file());
}

#[tokio::test]
async fn ffmpeg_copy_failure_recovers_with_libx264_aac_and_ffprobe_rejects_corrupt_output() {
    let bin_tmp = tempfile::tempdir().expect("bin tmp");
    let ffmpeg_log = bin_tmp.path().join("ffmpeg_recovery.log");
    let probe_mode = bin_tmp.path().join("probe_mode.txt");

    // Sahte yt-dlp `.webm` üretir -> `ensure_valid_mp4` önce `-c copy`, başarısız olunca `libx264+aac` dener!
    let yt_dlp = write_exec_script(
        bin_tmp.path(),
        "yt-dlp",
        r#"#!/bin/sh
FINAL_FILE=""
OUT_TMPL=""
PREV=""
for arg in "$@"; do
  if [ "$PREV" = "after_move:filepath" ]; then FINAL_FILE="$arg"; fi
  if [ "$PREV" = "-o" ]; then OUT_TMPL="$arg"; fi
  PREV="$arg"
done
OUT_DIR=$(dirname "$OUT_TMPL")
mkdir -p "$OUT_DIR"
OUT_PATH="$OUT_DIR/media.webm"
printf 'WEBM_VP9_OPUS_BYTES' > "$OUT_PATH"
printf '%s\n' "$OUT_PATH" > "$FINAL_FILE"
exit 0
"#,
    );

    // Sahte ffmpeg: `-c copy` çağrısında 1 ile başarısız olur, `libx264`+`aac`+`+faststart` çağrısında başarılı çıktı yazar.
    let ffmpeg = write_exec_script(
        bin_tmp.path(),
        "ffmpeg",
        &format!(
            r#"#!/bin/sh
printf '%s\n' "$*" >> "{ffmpeg_log}"
IS_COPY=0
HAS_X264=0
HAS_AAC=0
HAS_FASTSTART=0
OUT=""
PREV=""
for arg in "$@"; do
  if [ "$PREV" = "-c" ] && [ "$arg" = "copy" ]; then IS_COPY=1; fi
  if [ "$PREV" = "-c:v" ] && [ "$arg" = "libx264" ]; then HAS_X264=1; fi
  if [ "$PREV" = "-c:a" ] && [ "$arg" = "aac" ]; then HAS_AAC=1; fi
  if [ "$PREV" = "-movflags" ] && [ "$arg" = "+faststart" ]; then HAS_FASTSTART=1; fi
  PREV="$arg"
  OUT="$arg"
done
if [ "$IS_COPY" = "1" ]; then
  echo "Could not write header for output file: codec not supported in mp4" >&2
  exit 1
fi
if [ "$HAS_X264" = "1" ] && [ "$HAS_AAC" = "1" ] && [ "$HAS_FASTSTART" = "1" ]; then
  printf 'RECOVERED_H264_AAC_MP4' > "$OUT"
  exit 0
fi
exit 2
"#,
            ffmpeg_log = ffmpeg_log.display()
        ),
    );

    let ffprobe = write_exec_script(
        bin_tmp.path(),
        "ffprobe",
        &format!(
            r#"#!/bin/sh
MODE=$(cat "{probe_mode}")
if [ "$MODE" = "corrupt" ]; then
  echo "Invalid data found when processing input" >&2
  exit 1
fi
printf '{{"streams":[{{"codec_type":"video","codec_name":"h264"}},{{"codec_type":"audio","codec_name":"aac"}}],"format":{{"format_name":"mp4","duration":"10.0"}}}}\n'
exit 0
"#,
            probe_mode = probe_mode.display()
        ),
    );
    let deno = write_exec_script(bin_tmp.path(), "deno", "#!/bin/sh\nexit 0\n");
    let nm3u8 = write_exec_script(bin_tmp.path(), "N_m3u8DL-RE", "#!/bin/sh\nexit 0\n");

    let tool_paths = ToolPaths {
        bin_dir: bin_tmp.path().to_path_buf(),
        yt_dlp,
        deno,
        nm3u8dl: nm3u8,
        ffmpeg,
        ffprobe,
    };

    let (_tmp, paths, _db, orch) = setup_test_env(5 * 1024 * 1024 * 1024, tool_paths).await;

    // 1. `-c copy` hatası -> otomatik `libx264` + `aac` + `-movflags +faststart` kurtarma -> Tamamlandı
    fs::write(&probe_mode, "ok").expect("probe mode");
    let job1 = orch
        .enqueue(EnqueueRequest::simple(
            "https://example.com/watch/webm-recovery",
            MediaFormat::VideoMp4,
            VideoQuality::Best,
        ))
        .await
        .expect("enqueue");
    let done1 = wait_for_job_state(&orch, &job1.id, Duration::from_secs(5), |j| {
        j.status == DownloadStatus::Completed
    })
    .await;
    let out1 = PathBuf::from(done1.output_path.as_deref().expect("out1"));
    assert_eq!(fs::read(&out1).expect("read"), b"RECOVERED_H264_AAC_MP4");

    let ff_calls = fs::read_to_string(&ffmpeg_log).expect("ff log");
    let ff_lines: Vec<&str> = ff_calls.lines().collect();
    assert_eq!(ff_lines.len(), 2);
    assert!(ff_lines[0].contains("-c copy"));
    assert!(ff_lines[1].contains("-c:v libx264"));
    assert!(ff_lines[1].contains("-c:a aac"));
    assert!(ff_lines[1].contains("-movflags +faststart"));

    // 2. `ffprobe` bozuk çıktıyı reddederse iş kesinlikle `Tamamlandı` olamaz!
    fs::write(&probe_mode, "corrupt").expect("corrupt mode");
    let job2 = orch
        .enqueue(EnqueueRequest::simple(
            "https://example.com/watch/corrupt-file",
            MediaFormat::VideoMp4,
            VideoQuality::Best,
        ))
        .await
        .expect("enqueue2");
    let failed2 = wait_for_job_state(&orch, &job2.id, Duration::from_secs(5), |j| {
        j.status == DownloadStatus::Failed
    })
    .await;
    assert_eq!(
        failed2.error_message.as_deref(),
        Some(user_friendly_message(
            UserErrorCode::OutputVerificationFailed
        ))
    );
    assert!(failed2.output_path.is_none());
    // İndirme klasöründe yalnızca ilk geçerli dosya olmalı (bozuk 2. dosya taşınmamış olmalı).
    assert_eq!(
        fs::read_dir(&paths.default_download_dir)
            .expect("read dl")
            .count(),
        1
    );
}

#[tokio::test]
async fn lifecycle_pause_resume_cancel_and_retry_without_work_dir_resets_progress() {
    let bin_tmp = tempfile::tempdir().expect("bin tmp");
    let started_flag = bin_tmp.path().join("started");

    // Sahte yt-dlp:
    // - İlk çalıştırmada `<work_dir>/out/media.mp4.part` dosyası yoksa oluşturur, %55 progress basar ve uyur (Pause/Cancel için).
    // - İkinci çalıştırmada (Resume) `media.mp4.part` mevcutsa kaldığı yerden bitirip tamamlar!
    let yt_dlp = write_exec_script(
        bin_tmp.path(),
        "yt-dlp",
        &format!(
            r#"#!/bin/sh
FINAL_FILE=""
OUT_TMPL=""
PREV=""
for arg in "$@"; do
  if [ "$PREV" = "after_move:filepath" ]; then FINAL_FILE="$arg"; fi
  if [ "$PREV" = "-o" ]; then OUT_TMPL="$arg"; fi
  PREV="$arg"
done
OUT_DIR=$(dirname "$OUT_TMPL")
mkdir -p "$OUT_DIR"
PART="$OUT_DIR/media.mp4.part"

if [ -f "$PART" ]; then
  echo "PROG|downloading|10000|10000|NA|2000|0"
  echo "PROG|finished|10000|10000|NA|NA|0"
  OUT_PATH="$OUT_DIR/media.mp4"
  printf 'RESUMED_MP4_OK' > "$OUT_PATH"
  printf '%s\n' "$OUT_PATH" > "$FINAL_FILE"
  rm -f "$PART"
  exit 0
fi

printf 'PARTIAL_BYTES' > "$PART"
echo "PROG|downloading|5500|10000|NA|1000|5"
touch "{started_flag}"
sleep 30
exit 0
"#,
            started_flag = started_flag.display()
        ),
    );
    let ffprobe = default_valid_ffprobe_script(bin_tmp.path());
    let ffmpeg = default_noop_ffmpeg_script(bin_tmp.path(), &bin_tmp.path().join("ff.log"));
    let deno = write_exec_script(bin_tmp.path(), "deno", "#!/bin/sh\nexit 0\n");
    let nm3u8 = write_exec_script(bin_tmp.path(), "N_m3u8DL-RE", "#!/bin/sh\nexit 0\n");

    let tool_paths = ToolPaths {
        bin_dir: bin_tmp.path().to_path_buf(),
        yt_dlp,
        deno,
        nm3u8dl: nm3u8,
        ffmpeg,
        ffprobe,
    };

    let (_tmp, _paths, _db, orch) = setup_test_env(5 * 1024 * 1024 * 1024, tool_paths).await;

    // --- Senaryo A: Pause (`work_dir` koru) -> Resume (sürdür & tamamla) ---
    let job_a = orch
        .enqueue(EnqueueRequest::simple(
            "https://example.com/watch/pause-resume",
            MediaFormat::VideoMp4,
            VideoQuality::Best,
        ))
        .await
        .expect("enqueue A");

    wait_for_job_state(&orch, &job_a.id, Duration::from_secs(5), |j| {
        j.downloaded_bytes >= 5500 && j.progress_percent >= 55.0
    })
    .await;

    let paused = orch.pause_job(&job_a.id).await.expect("pause_job");
    assert_eq!(paused.status, DownloadStatus::Paused);
    assert!(
        Path::new(&paused.work_dir)
            .join("out")
            .join("media.mp4.part")
            .is_file(),
        "Duraklat sırasında work_dir ve kısmi dosya korunmalı"
    );

    orch.resume_job(&job_a.id).await.expect("resume_job");
    let completed = wait_for_job_state(&orch, &job_a.id, Duration::from_secs(5), |j| {
        j.status == DownloadStatus::Completed
    })
    .await;
    assert!(Path::new(completed.output_path.as_deref().expect("out")).is_file());

    // --- Senaryo B: Cancel (`work_dir` sil) -> work_dir olmayan Retry (yüzde/byte 0'a sıfırla) ---
    let _ = fs::remove_file(&started_flag);
    let job_b = orch
        .enqueue(EnqueueRequest::simple(
            "https://example.com/watch/cancel-retry",
            MediaFormat::VideoMp4,
            VideoQuality::Best,
        ))
        .await
        .expect("enqueue B");

    wait_for_job_state(&orch, &job_b.id, Duration::from_secs(5), |j| {
        j.downloaded_bytes >= 5500 && j.progress_percent >= 55.0
    })
    .await;

    let cancelled = orch.cancel_job(&job_b.id).await.expect("cancel_job");
    assert_eq!(cancelled.status, DownloadStatus::Failed);
    assert_eq!(
        cancelled.error_message.as_deref(),
        Some(user_friendly_message(UserErrorCode::Cancelled))
    );
    assert!(
        !Path::new(&cancelled.work_dir).exists(),
        "İptal sonrası work_dir diskten tamamen silinmeli"
    );
    assert!(cancelled.progress_percent >= 55.0);
    assert!(cancelled.downloaded_bytes >= 5500);

    // Retry öncesi DB'yi dondurmak için bu işin yeniden başlama anındaki sıfırlanmasını doğrula:
    // Önce 2 sahte uzun işle slotları doldurmadan doğrudan retry_job sonrası sıfırlamayı test edelim.
    // `retry_job` çağırmadan önce `pause` edilmiş slot dolu olmasa bile `retry_job` hemen
    // DB'yi 0'a çeker; kesin gözlemlemek için olay kanalını dinleyelim!
    let mut events = orch.subscribe();
    let _ = fs::remove_file(&started_flag);
    let _retried = orch.retry_job(&job_b.id).await.expect("retry_job");

    let mut saw_zeroed_queued_event = false;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if let Ok(Ok(ev)) = tokio::time::timeout(Duration::from_millis(200), events.recv()).await
            && let damla_app_lib::engine::OrchestratorEvent::JobUpdated(j) = ev
            && j.id == job_b.id
            && j.status == DownloadStatus::Queued
        {
            assert!((j.progress_percent - 0.0).abs() < f64::EPSILON);
            assert_eq!(j.downloaded_bytes, 0);
            assert_eq!(j.total_bytes, None);
            saw_zeroed_queued_event = true;
            break;
        }
    }
    assert!(
        saw_zeroed_queued_event,
        "work_dir olmayan Retry'da yüzde ve bayt 0'a sıfırlanmalı"
    );

    // Temizlik: yeniden başlayan uyuyan işi iptal et.
    let _ = orch.cancel_job(&job_b.id).await;
}

#[tokio::test]
async fn real_nm3u8dl_binary_meta_discovery_and_parser_integration() {
    // Makinede `~/.local/share/damla/bin/N_m3u8DL-RE` kuruluysa gerçek ikili ile
    // `build_meta_discovery_args` -> BOM'lu `meta.json` -> `select_video_resolution` & `plan_mp3_strategy` doğrulanır.
    let Ok(paths) = AppPaths::resolve() else {
        return;
    };
    let real_nm3u8 = paths.bin_dir.join("N_m3u8DL-RE");
    if !real_nm3u8.is_file() {
        return;
    }

    let tmp = tempfile::tempdir().expect("tempdir");
    let fake_ffmpeg = write_exec_script(tmp.path(), "fake-ffmpeg", "#!/bin/sh\nexit 0\n");
    let work_dir = tmp.path().join("work");
    fs::create_dir_all(&work_dir).expect("work");

    let master = tmp.path().join("master.m3u8");
    fs::write(
        &master,
        "#EXTM3U\n\
         #EXT-X-VERSION:3\n\
         #EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"aud\",NAME=\"Turkish\",LANGUAGE=\"tr\",DEFAULT=YES,URI=\"audio.m3u8\"\n\
         #EXT-X-STREAM-INF:BANDWIDTH=5000000,RESOLUTION=1920x1080,AUDIO=\"aud\"\n\
         v1080.m3u8\n\
         #EXT-X-STREAM-INF:BANDWIDTH=2500000,RESOLUTION=1280x720,AUDIO=\"aud\"\n\
         v720.m3u8\n",
    )
    .expect("master");
    let seg_list = "#EXTM3U\n#EXT-X-TARGETDURATION:10\n#EXTINF:10.0,\nseg1.ts\n#EXT-X-ENDLIST\n";
    for f in ["v1080.m3u8", "v720.m3u8", "audio.m3u8"] {
        fs::write(tmp.path().join(f), seg_list).expect("variant");
    }

    let params = Route1Params {
        job_id: "real-meta-test",
        nm3u8dl_path: &real_nm3u8,
        ffmpeg_path: &fake_ffmpeg,
        input: master.to_str().expect("utf8 path"),
        base_url: None,
        headers: &[],
        format: MediaFormat::VideoMp4,
        quality: VideoQuality::P720,
        speed_limit: SpeedLimit::Unlimited,
        subtitle_mode: SubtitleMode::Off,
        work_dir: &work_dir,
    };

    let args = build_meta_discovery_args(&params);
    assert!(!args.iter().any(|a| a == "--no-config"));

    let processes = ProcessRegistry::new();
    let mut cmd = Command::new(&real_nm3u8);
    cmd.args(&args);
    let out = processes
        .run_capture(cmd, Duration::from_secs(15))
        .await
        .expect("real N_m3u8DL-RE run");
    assert!(
        out.status.success(),
        "gerçek N_m3u8DL-RE meta keşfi başarısız: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let meta_path = work_dir.join("tmp").join("media").join("meta.json");
    let meta_raw = fs::read_to_string(&meta_path).expect("meta.json üretilmiş olmalı");
    let analysis = parse_nm3u8dl_meta_json(&meta_raw).expect("gerçek meta.json ayrıştırılmalı");
    assert_eq!(
        select_video_resolution(&analysis, 720),
        VideoResolutionChoice::Exact {
            width: 1280,
            height: 720
        }
    );
    assert_eq!(
        plan_mp3_strategy(&analysis),
        Mp3StreamStrategy::SeparateAudioOnly
    );
}

#[tokio::test]
async fn duplicate_titles_produce_unique_files_and_app_log_masks_secret_headers() {
    let bin_tmp = tempfile::tempdir().expect("bin tmp");
    let yt_dlp = write_exec_script(
        bin_tmp.path(),
        "yt-dlp",
        r#"#!/bin/sh
FINAL_FILE=""
OUT_TMPL=""
PREV=""
for arg in "$@"; do
  if [ "$PREV" = "after_move:filepath" ]; then FINAL_FILE="$arg"; fi
  if [ "$PREV" = "-o" ]; then OUT_TMPL="$arg"; fi
  PREV="$arg"
done
echo "META|Aynı Başlık|NA|30"
OUT_DIR=$(dirname "$OUT_TMPL")
mkdir -p "$OUT_DIR"
OUT_PATH="$OUT_DIR/media.mp4"
printf 'MP4_BODY' > "$OUT_PATH"
printf '%s\n' "$OUT_PATH" > "$FINAL_FILE"
exit 0
"#,
    );
    let ffprobe = default_valid_ffprobe_script(bin_tmp.path());
    let ffmpeg = default_noop_ffmpeg_script(bin_tmp.path(), &bin_tmp.path().join("ff.log"));
    let deno = write_exec_script(bin_tmp.path(), "deno", "#!/bin/sh\nexit 0\n");
    let nm3u8 = write_exec_script(bin_tmp.path(), "N_m3u8DL-RE", "#!/bin/sh\nexit 0\n");

    let tool_paths = ToolPaths {
        bin_dir: bin_tmp.path().to_path_buf(),
        yt_dlp,
        deno,
        nm3u8dl: nm3u8,
        ffmpeg,
        ffprobe,
    };

    let (_tmp, paths, _db, orch) = setup_test_env(5 * 1024 * 1024 * 1024, tool_paths).await;

    let mut req1 = EnqueueRequest::simple(
        "https://example.com/watch/same-1",
        MediaFormat::VideoMp4,
        VideoQuality::Best,
    );
    req1.headers = vec![
        (
            "Cookie".to_owned(),
            "sid=super_secret_cookie_val".to_owned(),
        ),
        ("Referer".to_owned(), "https://example.com/page".to_owned()),
    ];
    let req2 = EnqueueRequest::simple(
        "https://example.com/watch/same-2",
        MediaFormat::VideoMp4,
        VideoQuality::Best,
    );

    let j1 = orch.enqueue(req1).await.expect("enqueue 1");
    let j2 = orch.enqueue(req2).await.expect("enqueue 2");

    let d1 = wait_for_job_state(&orch, &j1.id, Duration::from_secs(5), |j| {
        j.status == DownloadStatus::Completed
    })
    .await;
    let d2 = wait_for_job_state(&orch, &j2.id, Duration::from_secs(5), |j| {
        j.status == DownloadStatus::Completed
    })
    .await;

    let p1 = PathBuf::from(d1.output_path.as_deref().expect("p1"));
    let p2 = PathBuf::from(d2.output_path.as_deref().expect("p2"));
    assert_ne!(p1, p2);
    assert!(p1.is_file());
    assert!(p2.is_file());

    let mut names: Vec<String> = vec![
        p1.file_name().expect("f1").to_string_lossy().into_owned(),
        p2.file_name().expect("f2").to_string_lossy().into_owned(),
    ];
    names.sort();
    assert_eq!(names, vec!["Aynı Başlık (2).mp4", "Aynı Başlık.mp4"]);

    let app_log = fs::read_to_string(&paths.log_path).expect("app.log");
    assert!(app_log.contains("Cookie: [MASKED]"));
    assert!(!app_log.contains("super_secret_cookie_val"));
    assert!(app_log.contains("Referer:https://example.com/page"));
}

#[tokio::test]
async fn route1_fallback_cleans_stale_out_dir_and_long_drm_log_blocks_fallback() {
    let bin_tmp = tempfile::tempdir().expect("bin tmp");
    let mode_file = bin_tmp.path().join("mode.txt");
    let ytdlp_called = bin_tmp.path().join("ytdlp_called.log");

    // Sahte N_m3u8DL-RE:
    // - `stale_out` modunda `<work_dir>/out/media.mp4` içine bozuk dosya yazıp 1 ile çıkar (DRM dışı).
    // - `drm_long` modunda başta `Vid*CENC` basıp >20 KB gürültülü log sonrası 1 ile çıkar.
    let nm3u8 = write_exec_script(
        bin_tmp.path(),
        "N_m3u8DL-RE",
        &format!(
            r#"#!/bin/sh
SAVE_DIR=""
PREV=""
for arg in "$@"; do
  if [ "$PREV" = "--save-dir" ]; then SAVE_DIR="$arg"; fi
  PREV="$arg"
done
MODE=$(cat "{mode_file}")
if [ "$MODE" = "stale_out" ]; then
  mkdir -p "$SAVE_DIR"
  printf 'CORRUPT_ROUTE1_LEFTOVER' > "$SAVE_DIR/media.mp4"
  echo "segment timeout error" >&2
  exit 1
fi
echo "16:00:00.000 INFO : Vid*CENC 1920x1080 | 5000 Kbps"
i=0
while [ "$i" -lt 400 ]; do
  echo "16:00:01.000 WARN : retrying segment download number $i padding_xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"
  i=$((i + 1))
done
echo "16:00:02.000 ERROR : generic failure after retries" >&2
exit 1
"#,
            mode_file = mode_file.display()
        ),
    );

    // Sahte yt-dlp: `--no-overwrites` benzeri şekilde `media.mp4` zaten mevcutsa hata verir!
    let yt_dlp = write_exec_script(
        bin_tmp.path(),
        "yt-dlp",
        &format!(
            r#"#!/bin/sh
printf '%s\n' "$*" >> "{ytdlp_called}"
FINAL_FILE=""
OUT_TMPL=""
PREV=""
for arg in "$@"; do
  if [ "$PREV" = "after_move:filepath" ]; then FINAL_FILE="$arg"; fi
  if [ "$PREV" = "-o" ]; then OUT_TMPL="$arg"; fi
  PREV="$arg"
done
OUT_DIR=$(dirname "$OUT_TMPL")
mkdir -p "$OUT_DIR"
OUT_PATH="$OUT_DIR/media.mp4"
if [ -e "$OUT_PATH" ]; then
  echo "ERROR: stale Route 1 file remained in out dir!" >&2
  exit 88
fi
printf 'CLEAN_ROUTE2_MP4' > "$OUT_PATH"
printf '%s\n' "$OUT_PATH" > "$FINAL_FILE"
exit 0
"#,
            ytdlp_called = ytdlp_called.display()
        ),
    );
    let ffprobe = default_valid_ffprobe_script(bin_tmp.path());
    let ffmpeg = default_noop_ffmpeg_script(bin_tmp.path(), &bin_tmp.path().join("ff.log"));
    let deno = write_exec_script(bin_tmp.path(), "deno", "#!/bin/sh\nexit 0\n");

    let tool_paths = ToolPaths {
        bin_dir: bin_tmp.path().to_path_buf(),
        yt_dlp,
        deno,
        nm3u8dl: nm3u8,
        ffmpeg,
        ffprobe,
    };

    let (_tmp, _paths, _db, orch) = setup_test_env(5 * 1024 * 1024 * 1024, tool_paths).await;

    // 1. Uzun (>20 KB) gürültülü log sonrası bile erken `Vid*CENC` satırı DRM olarak korunmalı ve fallback engellenmeli.
    fs::write(&mode_file, "drm_long").expect("mode");
    let drm_job = orch
        .enqueue(EnqueueRequest::simple(
            "https://cdn.example.com/drm-long/master.m3u8",
            MediaFormat::VideoMp4,
            VideoQuality::Best,
        ))
        .await
        .expect("enqueue drm_long");
    let failed = wait_for_job_state(&orch, &drm_job.id, Duration::from_secs(5), |j| {
        j.status == DownloadStatus::Failed
    })
    .await;
    assert_eq!(
        failed.error_message.as_deref(),
        Some(user_friendly_message(UserErrorCode::DrmProtected))
    );
    assert!(
        !ytdlp_called.exists(),
        "uzun loglu DRM akışında yt-dlp fallback yapılmamalı"
    );

    // 2. Rota 1 bozuk `out/media.mp4` bırakıp hata verirse fallback öncesi `out/` temizlenmeli ve Rota 2 başarmalı.
    fs::write(&mode_file, "stale_out").expect("mode");
    let fb_job = orch
        .enqueue(EnqueueRequest::simple(
            "https://cdn.example.com/stale/master.m3u8",
            MediaFormat::VideoMp4,
            VideoQuality::Best,
        ))
        .await
        .expect("enqueue stale_out");
    let done = wait_for_job_state(&orch, &fb_job.id, Duration::from_secs(5), |j| {
        j.status == DownloadStatus::Completed
    })
    .await;
    let out_path = PathBuf::from(done.output_path.as_deref().expect("out_path"));
    assert_eq!(fs::read(&out_path).expect("read"), b"CLEAN_ROUTE2_MP4");
}

#[tokio::test]
async fn rapid_pause_and_cancel_never_deadlock_or_corrupt_completed_jobs() {
    let bin_tmp = tempfile::tempdir().expect("bin tmp");
    let yt_dlp = write_exec_script(
        bin_tmp.path(),
        "yt-dlp",
        r#"#!/bin/sh
FINAL_FILE=""
OUT_TMPL=""
PREV=""
for arg in "$@"; do
  if [ "$PREV" = "after_move:filepath" ]; then FINAL_FILE="$arg"; fi
  if [ "$PREV" = "-o" ]; then OUT_TMPL="$arg"; fi
  PREV="$arg"
done
OUT_DIR=$(dirname "$OUT_TMPL")
mkdir -p "$OUT_DIR"
OUT_PATH="$OUT_DIR/media.mp4"
printf 'FAST_MP4' > "$OUT_PATH"
printf '%s\n' "$OUT_PATH" > "$FINAL_FILE"
exit 0
"#,
    );
    let ffprobe = default_valid_ffprobe_script(bin_tmp.path());
    let ffmpeg = default_noop_ffmpeg_script(bin_tmp.path(), &bin_tmp.path().join("ff.log"));
    let deno = write_exec_script(bin_tmp.path(), "deno", "#!/bin/sh\nexit 0\n");
    let nm3u8 = write_exec_script(bin_tmp.path(), "N_m3u8DL-RE", "#!/bin/sh\nexit 0\n");

    let tool_paths = ToolPaths {
        bin_dir: bin_tmp.path().to_path_buf(),
        yt_dlp,
        deno,
        nm3u8dl: nm3u8,
        ffmpeg,
        ffprobe,
    };

    let (_tmp, _paths, _db, orch) = setup_test_env(5 * 1024 * 1024 * 1024, tool_paths).await;

    // Hızlı biten işlerle yarışan pause/cancel çağrıları hiçbir zaman deadlock'a girmemeli.
    for i in 0..8 {
        let job = orch
            .enqueue(EnqueueRequest::simple(
                format!("https://example.com/watch/fast-{i}"),
                MediaFormat::VideoMp4,
                VideoQuality::Best,
            ))
            .await
            .expect("enqueue fast");

        let res = tokio::time::timeout(Duration::from_secs(3), async {
            if i % 2 == 0 {
                orch.pause_job(&job.id).await
            } else {
                orch.cancel_job(&job.id).await
            }
        })
        .await;
        assert!(res.is_ok(), "pause/cancel kesinlikle deadlock'a girmemeli");

        // İş tamamlandıysa output dosyası ve `Completed` durumu korunmuş olmalı.
        let latest = orch.get_job(&job.id).await.expect("get").expect("exists");
        if latest.status == DownloadStatus::Completed {
            assert!(Path::new(latest.output_path.as_deref().expect("out")).is_file());
            // Tamamlanmış işe tekrar pause veya cancel reddedilmeli.
            assert!(orch.pause_job(&job.id).await.is_err());
            assert!(orch.cancel_job(&job.id).await.is_err());
        }
    }
}

#[tokio::test]
async fn shutdown_pauses_active_downloads_without_fallback_or_failure() {
    let bin_tmp = tempfile::tempdir().expect("bin tmp");
    let r1_started = bin_tmp.path().join("r1.started");
    let r2_started = bin_tmp.path().join("r2.started");
    let ytdlp_log = bin_tmp.path().join("ytdlp_calls.log");

    // Sahte N_m3u8DL-RE: kısmi çıktı üretir ve SIGTERM gelene kadar uyur.
    let nm3u8 = write_exec_script(
        bin_tmp.path(),
        "N_m3u8DL-RE",
        &format!(
            r#"#!/bin/sh
SAVE_DIR=""
PREV=""
for arg in "$@"; do
  if [ "$PREV" = "--save-dir" ]; then SAVE_DIR="$arg"; fi
  PREV="$arg"
done
mkdir -p "$SAVE_DIR"
printf 'PARTIAL_R1' > "$SAVE_DIR/partial.ts"
echo "Vid 1920x1080 | 5000 Kbps | 40.00% 4.00MB/10.00MB 1.00MBps 00:06"
touch "{r1_started}"
sleep 30
exit 0
"#,
            r1_started = r1_started.display()
        ),
    );

    // Sahte yt-dlp: çağrıldığı URL'yi kaydeder, kısmi dosya üretir ve kapanışa kadar uyur.
    let yt_dlp = write_exec_script(
        bin_tmp.path(),
        "yt-dlp",
        &format!(
            r#"#!/bin/sh
printf '%s\n' "$*" >> "{ytdlp_log}"
OUT_TMPL=""
PREV=""
for arg in "$@"; do
  if [ "$PREV" = "-o" ]; then OUT_TMPL="$arg"; fi
  PREV="$arg"
done
OUT_DIR=$(dirname "$OUT_TMPL")
mkdir -p "$OUT_DIR"
printf 'PARTIAL_R2' > "$OUT_DIR/media.mp4.part"
echo "PROG|downloading|4000|10000|NA|1000|6"
touch "{r2_started}"
sleep 30
exit 0
"#,
            ytdlp_log = ytdlp_log.display(),
            r2_started = r2_started.display()
        ),
    );
    let ffprobe = default_valid_ffprobe_script(bin_tmp.path());
    let ffmpeg = default_noop_ffmpeg_script(bin_tmp.path(), &bin_tmp.path().join("ff.log"));
    let deno = write_exec_script(bin_tmp.path(), "deno", "#!/bin/sh\nexit 0\n");

    let tool_paths = ToolPaths {
        bin_dir: bin_tmp.path().to_path_buf(),
        yt_dlp,
        deno,
        nm3u8dl: nm3u8,
        ffmpeg,
        ffprobe,
    };

    let tmp = tempfile::tempdir().expect("env tempdir");
    let paths = AppPaths::from_root(tmp.path().join("data"), tmp.path().join("downloads"));
    paths.ensure_dirs().expect("dirs");
    let db = Database::open(paths.db_path.clone()).await.expect("db");
    let processes = ProcessRegistry::new();
    let logger = AppLogger::new(paths.log_path.clone());
    let orch = DownloadOrchestrator::with_dependencies(
        db.clone(),
        paths,
        processes.clone(),
        tool_paths,
        Arc::new(FixedDiskChecker(5 * 1024 * 1024 * 1024)),
        logger,
        MAX_CONCURRENT_DOWNLOADS,
        MIN_FREE_DISK_BYTES,
    );

    // 1) Aktif Rota 1 (.m3u8 geçerli https URL — normalde hata olursa yt-dlp fallback yapabilir),
    // 2) Aktif Rota 2 (genel web URL),
    // 3) Kuyrukta bekleyen 3. iş (kapanış sırasında kesinlikle başlatılmamalı).
    let job_r1 = orch
        .enqueue(EnqueueRequest::simple(
            "https://cdn.example.com/live/shutdown-test.m3u8",
            MediaFormat::VideoMp4,
            VideoQuality::Best,
        ))
        .await
        .expect("enqueue r1");
    let job_r2 = orch
        .enqueue(EnqueueRequest::simple(
            "https://example.com/watch/shutdown-test",
            MediaFormat::VideoMp4,
            VideoQuality::Best,
        ))
        .await
        .expect("enqueue r2");
    let job_q3 = orch
        .enqueue(EnqueueRequest::simple(
            "https://example.com/watch/never-start-during-shutdown",
            MediaFormat::VideoMp4,
            VideoQuality::Best,
        ))
        .await
        .expect("enqueue q3");

    // Her iki aktif sürecin başladığını bekle.
    let deadline = Instant::now() + Duration::from_secs(5);
    while (!r1_started.is_file() || !r2_started.is_file()) && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(r1_started.is_file(), "Rota 1 süreci başlamış olmalı");
    assert!(r2_started.is_file(), "Rota 2 süreci başlamış olmalı");

    // Uygulama kapanış akışını simüle et: önce begin_shutdown(), ardından tüm süreç gruplarını sonlandır.
    orch.begin_shutdown();
    processes.terminate_all_async().await;
    orch.shutdown_and_pause_all(Duration::from_secs(3)).await;

    let final_r1 = orch.get_job(&job_r1.id).await.expect("r1").expect("exists");
    let final_r2 = orch.get_job(&job_r2.id).await.expect("r2").expect("exists");
    let final_q3 = orch.get_job(&job_q3.id).await.expect("q3").expect("exists");

    assert_eq!(
        final_r1.status,
        DownloadStatus::Paused,
        "Kapanışta aktif Rota 1 işi Failed değil Paused olmalı"
    );
    assert_eq!(
        final_r2.status,
        DownloadStatus::Paused,
        "Kapanışta aktif Rota 2 işi Failed değil Paused olmalı"
    );
    assert_eq!(
        final_q3.status,
        DownloadStatus::Queued,
        "Kapanışta kuyruktaki 3. iş başlatılmamalı"
    );
    assert!(
        Path::new(&final_r1.work_dir)
            .join("out")
            .join("partial.ts")
            .is_file(),
        "Kapanışta Rota 1 work_dir ve kısmi dosyası korunmalı"
    );
    assert!(
        Path::new(&final_r2.work_dir)
            .join("out")
            .join("media.mp4.part")
            .is_file(),
        "Kapanışta Rota 2 work_dir ve kısmi dosyası korunmalı"
    );
    assert_eq!(
        processes.active_count(),
        0,
        "Kapanış sonrası hiç aktif alt süreç kalmamalı"
    );

    let ytdlp_calls = fs::read_to_string(&ytdlp_log).unwrap_or_default();
    assert!(
        !ytdlp_calls.contains("shutdown-test.m3u8"),
        "Kapanış sırasında Rota 1 kesinlikle yt-dlp fallback'i tetiklememeli: {ytdlp_calls}"
    );
    assert!(
        !ytdlp_calls.contains("never-start-during-shutdown"),
        "Kapanış sırasında kuyruktaki 3. iş başlatılmamalı: {ytdlp_calls}"
    );
}

#[tokio::test]
async fn route1_drm_under_best_quality_exiting_zero_is_rejected_as_drm_protected() {
    let bin_tmp = tempfile::tempdir().expect("bin tmp");
    let ytdlp_called = bin_tmp.path().join("ytdlp_called.log");

    // Sahte N_m3u8DL-RE: CENC uyarısı basar, şifreli MP4 yazar ve exit 0 ile çıkar.
    let nm3u8 = write_exec_script(
        bin_tmp.path(),
        "N_m3u8DL-RE",
        r#"#!/bin/sh
SAVE_DIR=""
PREV=""
for arg in "$@"; do
  if [ "$PREV" = "--save-dir" ]; then SAVE_DIR="$arg"; fi
  PREV="$arg"
done
echo "12:00:00.000 WARN : When CENC encryption is detected, binary merging is automatically enabled"
mkdir -p "$SAVE_DIR"
printf 'ENCRYPTED_MP4_DATA' > "$SAVE_DIR/media.mp4"
exit 0
"#,
    );
    let yt_dlp = write_exec_script(
        bin_tmp.path(),
        "yt-dlp",
        &format!(
            "#!/bin/sh\necho \"$*\" >> \"{}\"\nexit 0\n",
            ytdlp_called.display()
        ),
    );
    let ffprobe = default_valid_ffprobe_script(bin_tmp.path());
    let ffmpeg = default_noop_ffmpeg_script(bin_tmp.path(), &bin_tmp.path().join("ff.log"));
    let deno = write_exec_script(bin_tmp.path(), "deno", "#!/bin/sh\nexit 0\n");

    let tool_paths = ToolPaths {
        bin_dir: bin_tmp.path().to_path_buf(),
        yt_dlp,
        deno,
        nm3u8dl: nm3u8,
        ffmpeg,
        ffprobe,
    };

    let (_tmp, paths, _db, orch) = setup_test_env(2 * 1024 * 1024 * 1024, tool_paths).await;
    let job = orch
        .enqueue(EnqueueRequest::simple(
            "https://cdn.example.com/protected/stream.mpd",
            MediaFormat::VideoMp4,
            VideoQuality::Best,
        ))
        .await
        .expect("enqueue");

    let failed = wait_for_job_state(&orch, &job.id, Duration::from_secs(5), |j| {
        j.status == DownloadStatus::Failed
    })
    .await;

    assert_eq!(
        failed.error_message.as_deref(),
        Some(user_friendly_message(UserErrorCode::DrmProtected))
    );
    assert!(failed.output_path.is_none());
    assert!(
        !ytdlp_called.exists(),
        "DRM hatasında yt-dlp fallback çalışmamalı"
    );
    assert_eq!(
        fs::read_dir(&paths.default_download_dir)
            .expect("read dl dir")
            .count(),
        0,
        "Şifreli dosya indirme klasörüne teslim edilmemeli"
    );
}

#[tokio::test]
async fn retry_after_output_verification_failed_cleans_corrupt_out_file_and_succeeds() {
    let bin_tmp = tempfile::tempdir().expect("bin tmp");
    let attempt_file = bin_tmp.path().join("attempt.txt");
    fs::write(&attempt_file, "0").expect("init attempt");

    // 1. denemede bozuk çıktı yazar; 2. denemede `--no-overwrites` gibi mevcut dosya varsa hata verir,
    // yoksa geçerli çıktı yazar.
    let yt_dlp = write_exec_script(
        bin_tmp.path(),
        "yt-dlp",
        &format!(
            r#"#!/bin/sh
N=$(cat "{attempt_file}")
N=$((N + 1))
printf '%s' "$N" > "{attempt_file}"
FINAL_FILE=""
OUT_TMPL=""
PREV=""
for arg in "$@"; do
  if [ "$PREV" = "after_move:filepath" ]; then FINAL_FILE="$arg"; fi
  if [ "$PREV" = "-o" ]; then OUT_TMPL="$arg"; fi
  PREV="$arg"
done
OUT_DIR=$(dirname "$OUT_TMPL")
mkdir -p "$OUT_DIR"
OUT_PATH="$OUT_DIR/media.mp4"
if [ -e "$OUT_PATH" ]; then
  printf '%s\n' "$OUT_PATH" > "$FINAL_FILE"
  exit 0
fi
if [ "$N" -eq 1 ]; then
  printf 'CORRUPT_PAYLOAD' > "$OUT_PATH"
else
  printf 'VALID_PAYLOAD' > "$OUT_PATH"
fi
printf '%s\n' "$OUT_PATH" > "$FINAL_FILE"
exit 0
"#,
            attempt_file = attempt_file.display()
        ),
    );
    let ffprobe = write_exec_script(
        bin_tmp.path(),
        "ffprobe",
        r#"#!/bin/sh
FILE=""
for arg in "$@"; do FILE="$arg"; done
CONTENT=$(cat "$FILE" 2>/dev/null || true)
if [ "$CONTENT" = "VALID_PAYLOAD" ]; then
  printf '{"streams":[{"codec_type":"video","codec_name":"h264"},{"codec_type":"audio","codec_name":"aac"}],"format":{"format_name":"mp4","duration":"10.0"}}\n'
  exit 0
fi
echo "Invalid data found when processing input" >&2
exit 1
"#,
    );
    let ffmpeg = write_exec_script(bin_tmp.path(), "ffmpeg", "#!/bin/sh\nexit 1\n");
    let deno = write_exec_script(bin_tmp.path(), "deno", "#!/bin/sh\nexit 0\n");
    let nm3u8 = write_exec_script(bin_tmp.path(), "N_m3u8DL-RE", "#!/bin/sh\nexit 0\n");

    let tool_paths = ToolPaths {
        bin_dir: bin_tmp.path().to_path_buf(),
        yt_dlp,
        deno,
        nm3u8dl: nm3u8,
        ffmpeg,
        ffprobe,
    };

    let (_tmp, _paths, _db, orch) = setup_test_env(2 * 1024 * 1024 * 1024, tool_paths).await;
    let job = orch
        .enqueue(EnqueueRequest::simple(
            "https://example.com/watch/corrupt-then-ok",
            MediaFormat::VideoMp4,
            VideoQuality::Best,
        ))
        .await
        .expect("enqueue");

    let failed = wait_for_job_state(&orch, &job.id, Duration::from_secs(5), |j| {
        j.status == DownloadStatus::Failed
    })
    .await;
    assert_eq!(
        failed.error_message.as_deref(),
        Some(user_friendly_message(
            UserErrorCode::OutputVerificationFailed
        ))
    );

    orch.retry_job(&job.id).await.expect("retry_job");
    let done = wait_for_job_state(&orch, &job.id, Duration::from_secs(5), |j| {
        j.status == DownloadStatus::Completed
    })
    .await;
    assert!(done.output_path.is_some());
}
