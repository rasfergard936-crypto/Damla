#![forbid(unsafe_code)]
#![cfg(unix)]

use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use damla_app_lib::bridge_inbox::BridgeInboxConsumer;
use damla_app_lib::db::Database;
use damla_app_lib::engine::disk::{DiskSpaceChecker, MIN_FREE_DISK_BYTES};
use damla_app_lib::engine::{DownloadOrchestrator, MAX_CONCURRENT_DOWNLOADS, ToolPaths};
use damla_app_lib::logging::AppLogger;
use damla_app_lib::paths::AppPaths;
use damla_app_lib::platform_process::ProcessRegistry;
use damla_app_lib::tools::ToolManager;
use damla_shared::{
    AppSettings, BridgeDownloadPayload, BridgeInboxStatus, DownloadJob, DownloadStatus,
    InlineManifest, ManifestKind, MediaFormat, SpeedLimit, SubtitleMode, ThemeMode, VideoQuality,
};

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

fn valid_ffprobe_script(dir: &Path) -> PathBuf {
    write_exec_script(
        dir,
        "ffprobe",
        r#"#!/bin/sh
printf '{"streams":[{"codec_type":"video","codec_name":"h264"},{"codec_type":"audio","codec_name":"aac"}],"format":{"format_name":"mov,mp4,m4a,3gp,3g2,mj2","duration":"8.0"}}\n'
exit 0
"#,
    )
}

fn noop_ffmpeg_script(dir: &Path) -> PathBuf {
    write_exec_script(
        dir,
        "ffmpeg",
        r#"#!/bin/sh
OUT=""
for arg in "$@"; do
  OUT="$arg"
done
printf 'FAKE_MP4_DATA_OK' > "$OUT"
exit 0
"#,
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

async fn build_env(
    tool_paths: ToolPaths,
) -> (
    tempfile::TempDir,
    AppPaths,
    Database,
    AppLogger,
    DownloadOrchestrator,
    BridgeInboxConsumer,
) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let paths = AppPaths::from_root(tmp.path().join("data"), tmp.path().join("downloads"));
    paths.ensure_dirs().expect("ensure_dirs");

    let db = Database::open(&paths.db_path).await.expect("db open");
    db.save_settings(AppSettings {
        theme: ThemeMode::Light,
        download_dir: paths.default_download_dir.to_string_lossy().into_owned(),
        speed_limit: SpeedLimit::Unlimited,
        subtitle_mode: SubtitleMode::Off,
    })
    .await
    .expect("save settings");

    let logger = AppLogger::new(paths.log_path.clone());
    let orchestrator = DownloadOrchestrator::with_dependencies(
        db.clone(),
        paths.clone(),
        ProcessRegistry::new(),
        tool_paths,
        Arc::new(FixedDiskChecker(2 * MIN_FREE_DISK_BYTES)),
        logger.clone(),
        MAX_CONCURRENT_DOWNLOADS,
        MIN_FREE_DISK_BYTES,
    );
    let consumer = BridgeInboxConsumer::new(db.clone(), orchestrator.clone(), logger.clone());
    (tmp, paths, db, logger, orchestrator, consumer)
}

#[tokio::test]
async fn bridge_inbox_propagates_blob_inline_manifest_headers_and_page_url_to_route1() {
    let tools_tmp = tempfile::tempdir().expect("tools tmp");
    let args_log = tools_tmp.path().join("nm3u8dl_args.log");
    let manifest_copy = tools_tmp.path().join("captured_manifest.m3u8");

    let nm3u8dl = write_exec_script(
        tools_tmp.path(),
        "N_m3u8DL-RE",
        &format!(
            r#"#!/bin/sh
printf '%s\n' "$@" > "{args}"
INPUT="$1"
if [ -f "$INPUT" ]; then
  cp "$INPUT" "{mcopy}"
fi
SAVE_DIR=""
SAVE_NAME="media"
while [ $# -gt 0 ]; do
  case "$1" in
    --save-dir) SAVE_DIR="$2"; shift 2 ;;
    --save-name) SAVE_NAME="$2"; shift 2 ;;
    *) shift ;;
  esac
done
mkdir -p "$SAVE_DIR"
printf 'FAKE_STREAM_OUTPUT' > "$SAVE_DIR/$SAVE_NAME.mp4"
exit 0
"#,
            args = args_log.display(),
            mcopy = manifest_copy.display()
        ),
    );
    let yt_dlp = write_exec_script(tools_tmp.path(), "yt-dlp", "#!/bin/sh\nexit 1\n");
    let deno = write_exec_script(tools_tmp.path(), "deno", "#!/bin/sh\nexit 0\n");
    let ffmpeg = noop_ffmpeg_script(tools_tmp.path());
    let ffprobe = valid_ffprobe_script(tools_tmp.path());

    let tool_paths = ToolPaths {
        bin_dir: tools_tmp.path().to_path_buf(),
        yt_dlp,
        deno,
        nm3u8dl,
        ffmpeg,
        ffprobe,
    };

    let (_tmp, paths, db, _logger, orchestrator, consumer) = build_env(tool_paths).await;

    let manifest_body = "#EXTM3U\n#EXT-X-VERSION:3\n#EXTINF:4.0,\nseg0.ts\n";
    let inbox_item = db
        .enqueue_bridge_inbox_item(BridgeDownloadPayload {
            url: "blob:https://player.example.com/550e8400".to_owned(),
            page_url: Some("https://site.example.com/watch/99".to_owned()),
            title: Some("Köprü Akış Testi".to_owned()),
            format: MediaFormat::VideoMp4,
            quality: VideoQuality::Best,
            headers: vec![
                ("Referer".to_owned(), "https://site.example.com/".to_owned()),
                (
                    "Cookie".to_owned(),
                    "session=super-secret-cookie".to_owned(),
                ),
            ],
            base_url: Some("https://cdn.example.com/streams/99/".to_owned()),
            inline_manifest: Some(InlineManifest {
                content: manifest_body.to_owned(),
                kind: ManifestKind::M3u8,
                base_url: Some("https://cdn.example.com/streams/99/".to_owned()),
            }),
        })
        .await
        .expect("enqueue bridge inbox");

    let report = consumer.drain_pending().await.expect("drain_pending");
    assert_eq!(report.enqueued_job_ids.len(), 1);
    assert!(report.failed_inbox_ids.is_empty());

    let job_id = &report.enqueued_job_ids[0];
    let completed = wait_for_job_state(&orchestrator, job_id, Duration::from_secs(10), |j| {
        matches!(j.status, DownloadStatus::Completed | DownloadStatus::Failed)
    })
    .await;
    assert_eq!(
        completed.status,
        DownloadStatus::Completed,
        "indirme tamamlanmalı: {:?}",
        completed.error_message
    );
    assert_eq!(
        completed.page_url.as_deref(),
        Some("https://site.example.com/watch/99")
    );

    let stored_inbox = db
        .get_bridge_inbox_item(inbox_item.id)
        .await
        .expect("get inbox")
        .expect("exists");
    assert_eq!(stored_inbox.status, BridgeInboxStatus::Processed);
    assert_eq!(stored_inbox.job_id.as_deref(), Some(job_id.as_str()));

    let recorded_args = fs::read_to_string(&args_log).expect("args log");
    assert!(recorded_args.contains("--base-url"));
    assert!(recorded_args.contains("https://cdn.example.com/streams/99/"));
    assert!(recorded_args.contains("Referer: https://site.example.com/"));
    assert!(recorded_args.contains("Cookie: session=super-secret-cookie"));

    let captured_manifest = fs::read_to_string(&manifest_copy).expect("manifest copy");
    assert_eq!(captured_manifest, manifest_body);

    // Gizli çerez değeri `app.log` içinde maskelenmiş olmalıdır.
    if paths.log_path.exists() {
        let log_contents = fs::read_to_string(&paths.log_path).expect("log");
        assert!(!log_contents.contains("super-secret-cookie"));
    }
}

#[tokio::test]
async fn bridge_inbox_blob_falls_back_to_page_url_and_passes_headers_on_route2() {
    let tools_tmp = tempfile::tempdir().expect("tools tmp");
    let ytdlp_args_log = tools_tmp.path().join("ytdlp_args.log");

    // Rota 1 DRM dışı hata ile başarısız olur → Rota 2 `page_url` ile çalışmalıdır.
    let nm3u8dl = write_exec_script(
        tools_tmp.path(),
        "N_m3u8DL-RE",
        "#!/bin/sh\necho 'stream parse failed' >&2\nexit 1\n",
    );
    let yt_dlp = write_exec_script(
        tools_tmp.path(),
        "yt-dlp",
        &format!(
            r#"#!/bin/sh
printf '%s\n' "$@" > "{args}"
FINAL_FILE=""
OUT_TPL=""
while [ $# -gt 0 ]; do
  case "$1" in
    --print-to-file) FINAL_FILE="$3"; shift 3 ;;
    -o) OUT_TPL="$2"; shift 2 ;;
    *) shift ;;
  esac
done
OUT_DIR="$(dirname "$OUT_TPL")"
mkdir -p "$OUT_DIR"
OUT_PATH="$OUT_DIR/media.mp4"
printf 'FAKE_ROUTE2_MP4' > "$OUT_PATH"
printf '%s\n' "$OUT_PATH" > "$FINAL_FILE"
exit 0
"#,
            args = ytdlp_args_log.display()
        ),
    );
    let deno = write_exec_script(tools_tmp.path(), "deno", "#!/bin/sh\nexit 0\n");
    let ffmpeg = noop_ffmpeg_script(tools_tmp.path());
    let ffprobe = valid_ffprobe_script(tools_tmp.path());

    let tool_paths = ToolPaths {
        bin_dir: tools_tmp.path().to_path_buf(),
        yt_dlp,
        deno,
        nm3u8dl,
        ffmpeg,
        ffprobe,
    };

    let (_tmp, _paths, db, _logger, orchestrator, consumer) = build_env(tool_paths).await;

    db.enqueue_bridge_inbox_item(BridgeDownloadPayload {
        url: "blob:https://player.example.com/fallback-test".to_owned(),
        page_url: Some("https://site.example.com/watch/fallback".to_owned()),
        title: Some("Fallback Testi".to_owned()),
        format: MediaFormat::VideoMp4,
        quality: VideoQuality::Best,
        headers: vec![("Referer".to_owned(), "https://site.example.com/".to_owned())],
        base_url: None,
        inline_manifest: Some(InlineManifest {
            content: "#EXTM3U\n#EXTINF:4,\nseg.ts\n".to_owned(),
            kind: ManifestKind::M3u8,
            base_url: None,
        }),
    })
    .await
    .expect("enqueue");

    // Eşzamanlı iki drain çağrısı çifte iş oluşturmamalı.
    let (r1, r2) = tokio::join!(consumer.drain_pending(), consumer.drain_pending());
    let total_enqueued: Vec<String> = r1
        .expect("r1")
        .enqueued_job_ids
        .into_iter()
        .chain(r2.expect("r2").enqueued_job_ids)
        .collect();
    assert_eq!(total_enqueued.len(), 1);

    let completed = wait_for_job_state(
        &orchestrator,
        &total_enqueued[0],
        Duration::from_secs(10),
        |j| matches!(j.status, DownloadStatus::Completed | DownloadStatus::Failed),
    )
    .await;
    assert_eq!(
        completed.status,
        DownloadStatus::Completed,
        "fallback tamamlanmalı: {:?}",
        completed.error_message
    );

    let ytdlp_args = fs::read_to_string(&ytdlp_args_log).expect("ytdlp args");
    assert!(ytdlp_args.contains("https://site.example.com/watch/fallback"));
    assert!(!ytdlp_args.contains("blob:"));
    assert!(ytdlp_args.contains("--add-headers"));
    assert!(ytdlp_args.contains("Referer:https://site.example.com/"));
}

#[tokio::test]
async fn bridge_inbox_consumer_defers_drain_when_tools_are_missing() {
    let tools_tmp = tempfile::tempdir().expect("tools tmp");
    let tool_paths = ToolPaths {
        bin_dir: tools_tmp.path().to_path_buf(),
        yt_dlp: tools_tmp.path().join("yt-dlp"),
        deno: tools_tmp.path().join("deno"),
        nm3u8dl: tools_tmp.path().join("N_m3u8DL-RE"),
        ffmpeg: tools_tmp.path().join("ffmpeg"),
        ffprobe: tools_tmp.path().join("ffprobe"),
    };

    let (_tmp, paths, db, _logger, _orchestrator, consumer) = build_env(tool_paths).await;
    let tool_manager = ToolManager::new(paths, ProcessRegistry::new()).expect("tool manager");

    let item = db
        .enqueue_bridge_inbox_item(BridgeDownloadPayload::simple(
            "https://example.com/pending.mp4",
        ))
        .await
        .expect("enqueue");

    let report = consumer
        .drain_if_tools_ready(&tool_manager)
        .await
        .expect("drain_if_tools_ready");
    assert!(report.enqueued_job_ids.is_empty());

    // Araçlar hazır olmadığı için öğe kaybolmadan `pending` durumunda kalmalı.
    let still_pending = db
        .get_bridge_inbox_item(item.id)
        .await
        .expect("get")
        .expect("exists");
    assert_eq!(still_pending.status, BridgeInboxStatus::Pending);
}
