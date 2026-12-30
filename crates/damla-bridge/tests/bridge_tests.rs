#![forbid(unsafe_code)]

use std::fs;
use std::io::{Cursor, Write};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use damla_bridge::{
    AppWaker, CliAction, CliError, FramingError, MANIFEST_FILE_NAME, NativeHostManifest,
    UNIX_BROWSER_DIRS, WIN_CREATE_BREAKAWAY_FROM_JOB, WINDOWS_BROWSER_REGISTRY_KEYS,
    is_registered_in_unix_config_root, normalize_extension_id, parse_cli_args, read_frame,
    read_frame_with_limit, register_in_unix_config_root, registration_status_in_unix_config_root,
    run_native_host_loop, strip_windows_verbatim_prefix, unregister_in_unix_config_root,
    validate_manifest_file, windows_wakeup_creation_flags, write_frame, write_response,
    write_response_with_size_fallback,
};
use damla_shared::{
    BRIDGE_ERR_INVALID_JSON, BRIDGE_ERR_INVALID_REQUEST, BRIDGE_ERR_MESSAGE_TOO_LARGE,
    BRIDGE_ERR_RESPONSE_TOO_LARGE, BridgeInboxStatus, BridgeResponse, Database,
    MAX_CLIENT_MESSAGE_BYTES, MAX_HOST_RESPONSE_BYTES, NATIVE_HOST_NAME,
};

struct SpyWaker {
    calls: Arc<AtomicUsize>,
    result: bool,
}

impl AppWaker for SpyWaker {
    fn wake_main_app(&self) -> bool {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.result
    }
}

fn encode_le_frame(payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + payload.len());
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
    out
}

fn decode_all_responses(raw: &[u8]) -> Vec<BridgeResponse> {
    let mut cursor = Cursor::new(raw);
    let mut out = Vec::new();
    while let Some(frame) = read_frame(&mut cursor).expect("geçerli çıkış çerçevesi") {
        let resp: BridgeResponse =
            serde_json::from_slice(&frame).expect("geçerli BridgeResponse JSON");
        out.push(resp);
    }
    out
}

#[test]
fn framing_roundtrip_and_exact_1_mib_response_limit() {
    // Normal roundtrip.
    let mut buf = Vec::new();
    let sample = br#"{"type":"pong","version":"0.1.0"}"#;
    write_frame(&mut buf, sample).expect("write_frame");
    assert_eq!(&buf[..4], &(sample.len() as u32).to_le_bytes());
    let mut reader = Cursor::new(buf);
    let got = read_frame(&mut reader).expect("read_frame").expect("frame");
    assert_eq!(got, sample);
    assert_eq!(read_frame(&mut reader).expect("clean eof"), None);

    // Tam 1_048_576 bayt (1 MiB) izin verilir.
    let exact_limit = vec![b'a'; MAX_HOST_RESPONSE_BYTES];
    let mut exact_buf = Vec::new();
    write_frame(&mut exact_buf, &exact_limit).expect("tam 1 MiB yazılabilmeli");
    assert_eq!(exact_buf.len(), 4 + MAX_HOST_RESPONSE_BYTES);
    assert_eq!(
        &exact_buf[..4],
        &(MAX_HOST_RESPONSE_BYTES as u32).to_le_bytes()
    );

    // 1_048_577 bayt (1 MiB + 1) kesinlikle reddedilir ve akışa tek bayt bile yazılmaz.
    let oversized = vec![b'a'; MAX_HOST_RESPONSE_BYTES + 1];
    let mut oversized_buf = Vec::new();
    let err = write_frame(&mut oversized_buf, &oversized).expect_err("1 MiB+1 reddedilmeli");
    assert!(matches!(
        err,
        FramingError::ResponseTooLarge {
            size,
            max: MAX_HOST_RESPONSE_BYTES
        } if size == MAX_HOST_RESPONSE_BYTES + 1
    ));
    assert!(
        oversized_buf.is_empty(),
        "sınırı aşan çerçevede akışa kısmi veri yazılmamalı"
    );

    // `write_response_with_size_fallback` sınırı aşan BridgeResponse için güvenli hata çerçevesi döner.
    let huge_response = BridgeResponse::Error {
        code: "huge".to_owned(),
        message: "x".repeat(MAX_HOST_RESPONSE_BYTES + 64),
    };
    assert!(matches!(
        write_response(&mut Vec::new(), &huge_response),
        Err(FramingError::ResponseTooLarge { .. })
    ));

    let mut fallback_buf = Vec::new();
    let wrote_original = write_response_with_size_fallback(&mut fallback_buf, &huge_response)
        .expect("fallback yanıtı yazılabilmeli");
    assert!(!wrote_original);
    let responses = decode_all_responses(&fallback_buf);
    assert_eq!(responses.len(), 1);
    assert!(matches!(
        &responses[0],
        BridgeResponse::Error { code, .. } if code == BRIDGE_ERR_RESPONSE_TOO_LARGE
    ));
}

#[test]
fn framing_handles_truncated_and_oversized_incoming_frames_without_panic() {
    // Kesik 4-byte başlık (2 bayt).
    let mut short_hdr = Cursor::new(vec![0x05u8, 0x00]);
    assert!(matches!(
        read_frame(&mut short_hdr),
        Err(FramingError::TruncatedHeader { read: 2 })
    ));

    // Kesik gövde (10 bayt beyan edilip 3 bayt gönderilmiş).
    let mut short_body_bytes = 10u32.to_le_bytes().to_vec();
    short_body_bytes.extend_from_slice(b"abc");
    let mut short_body = Cursor::new(short_body_bytes);
    assert!(matches!(
        read_frame(&mut short_body),
        Err(FramingError::TruncatedPayload {
            expected: 10,
            actual: 3
        })
    ));

    // OOM saldırısına karşı dev başlık (`u32::MAX`) ayırma yapmadan reddedilir.
    let mut huge_hdr = Cursor::new(u32::MAX.to_le_bytes());
    assert!(matches!(
        read_frame_with_limit(&mut huge_hdr, MAX_CLIENT_MESSAGE_BYTES),
        Err(FramingError::IncomingTooLarge { .. })
    ));
}

#[tokio::test]
async fn host_loop_emits_bridge_error_on_oversized_and_truncated_streams_without_panic() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db = Database::open(tmp.path().join("damla.db"))
        .await
        .expect("db open");

    let wake_calls = Arc::new(AtomicUsize::new(0));
    let rt_handle = tokio::runtime::Handle::current();

    // 1) Aşırı büyük gelen çerçeve (> MAX_CLIENT_MESSAGE_BYTES) -> `message_too_large` hata çerçevesi
    let oversized_hdr = ((MAX_CLIENT_MESSAGE_BYTES + 1) as u32)
        .to_le_bytes()
        .to_vec();
    let db1 = db.clone();
    let rt1 = rt_handle.clone();
    let waker1 = SpyWaker {
        calls: Arc::clone(&wake_calls),
        result: true,
    };
    let out1 = tokio::task::spawn_blocking(move || {
        let mut reader = Cursor::new(oversized_hdr);
        let mut out = Vec::new();
        run_native_host_loop(&mut reader, &mut out, &db1, &rt1, &waker1)
            .expect("oversized stream paniklememeli");
        out
    })
    .await
    .expect("join 1");
    let resp1 = decode_all_responses(&out1);
    assert_eq!(resp1.len(), 1);
    assert!(matches!(
        &resp1[0],
        BridgeResponse::Error { code, .. } if code == BRIDGE_ERR_MESSAGE_TOO_LARGE
    ));

    // 2) Kesik gövdeli akış -> `invalid_json` hata çerçevesi
    let mut truncated_stream = 64u32.to_le_bytes().to_vec();
    truncated_stream.extend_from_slice(br#"{"type":"pi"#);
    let db2 = db.clone();
    let rt2 = rt_handle.clone();
    let waker2 = SpyWaker {
        calls: Arc::clone(&wake_calls),
        result: true,
    };
    let out2 = tokio::task::spawn_blocking(move || {
        let mut reader = Cursor::new(truncated_stream);
        let mut out = Vec::new();
        run_native_host_loop(&mut reader, &mut out, &db2, &rt2, &waker2)
            .expect("truncated stream paniklememeli");
        out
    })
    .await
    .expect("join 2");
    let resp2 = decode_all_responses(&out2);
    assert_eq!(resp2.len(), 1);
    assert!(matches!(
        &resp2[0],
        BridgeResponse::Error { code, .. } if code == BRIDGE_ERR_INVALID_JSON
    ));
}

#[tokio::test]
async fn host_loop_returns_invalid_json_without_dying_and_continues_session() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db = Database::open(tmp.path().join("damla.db"))
        .await
        .expect("db open");

    let mut input = Vec::new();
    // 1) Bozuk JSON sözdizimi
    input.extend_from_slice(&encode_le_frame(b"{broken json"));
    // 2) Geçersiz UTF-8
    input.extend_from_slice(&encode_le_frame(&[0xFF, 0xFE, 0xFD]));
    // 3) Şemaya uymayan geçerli JSON
    input.extend_from_slice(&encode_le_frame(br#"{"type":"does_not_exist"}"#));
    // 4) 0 uzunluklu boş çerçeve
    input.extend_from_slice(&encode_le_frame(b""));
    // 5) Geçersiz URL şemalı enqueue (invalid_request)
    input.extend_from_slice(&encode_le_frame(
        br#"{"type":"enqueue","url":"file:///etc/passwd"}"#,
    ));
    // 6) Geçerli ping
    input.extend_from_slice(&encode_le_frame(br#"{"type":"ping"}"#));
    // 7) Geçerli enqueue (blob + inline_manifest + headers + page_url)
    input.extend_from_slice(&encode_le_frame(
        r##"{
            "type": "enqueue",
            "url": "blob:https://player.example.com/stream-1",
            "page_url": "https://site.example.com/watch/10",
            "title": "Test Yayını",
            "format": "video_mp4",
            "quality": "720p",
            "headers": {"Referer": "https://site.example.com/", "Cookie": "tok=123"},
            "base_url": "https://cdn.example.com/hls/",
            "inline_manifest": {
                "content": "#EXTM3U\n#EXTINF:5.0,\npart1.ts\n",
                "kind": "m3u8",
                "base_url": "https://cdn.example.com/hls/"
            }
        }"##
        .as_bytes(),
    ));

    let wake_calls = Arc::new(AtomicUsize::new(0));
    let waker = SpyWaker {
        calls: Arc::clone(&wake_calls),
        result: true,
    };

    let rt_handle = tokio::runtime::Handle::current();
    let mut reader = Cursor::new(input);
    let mut output = Vec::new();

    // `run_native_host_loop` içinde `rt.block_on` kullanıldığı için blocking thread üzerinde çalıştır.
    let db_for_loop = db.clone();
    let output = tokio::task::spawn_blocking(move || {
        run_native_host_loop(&mut reader, &mut output, &db_for_loop, &rt_handle, &waker)
            .expect("bozuk JSON döngüyü öldürmemeli");
        output
    })
    .await
    .expect("join");

    let responses = decode_all_responses(&output);
    assert_eq!(responses.len(), 7);

    for resp in &responses[0..4] {
        assert!(
            matches!(resp, BridgeResponse::Error { code, .. } if code == BRIDGE_ERR_INVALID_JSON),
            "bozuk/uyumsuz JSON için invalid_json bekleniyordu, gelen: {resp:?}"
        );
    }

    assert!(matches!(
        &responses[4],
        BridgeResponse::Error { code, .. } if code == BRIDGE_ERR_INVALID_REQUEST
    ));
    assert!(matches!(&responses[5], BridgeResponse::Pong { .. }));

    let inbox_id = match &responses[6] {
        BridgeResponse::Queued {
            inbox_id,
            app_launched,
        } => {
            assert!(*app_launched);
            inbox_id.clone()
        }
        other => panic!("Queued bekleniyordu, gelen: {other:?}"),
    };

    assert_eq!(wake_calls.load(Ordering::SeqCst), 1);

    let stored = db
        .get_bridge_inbox_item(inbox_id)
        .await
        .expect("get_bridge_inbox_item")
        .expect("bridge_inbox kaydı bulunmalı");
    assert_eq!(stored.status, BridgeInboxStatus::Pending);
    assert_eq!(stored.url, "blob:https://player.example.com/stream-1");
    assert_eq!(
        stored.page_url.as_deref(),
        Some("https://site.example.com/watch/10")
    );
    assert_eq!(stored.headers.len(), 2);
    assert!(stored.inline_manifest.is_some());
}

#[test]
fn cli_parser_supports_flags_chrome_args_and_rejects_unknown_flags() {
    assert_eq!(
        parse_cli_args::<[&str; 0], &str>([]),
        Ok(CliAction::RunNativeHost)
    );
    assert_eq!(
        parse_cli_args(["chrome-extension://abcdefghijklmnopabcdefghijklmnop/"]),
        Ok(CliAction::RunNativeHost)
    );
    assert_eq!(
        parse_cli_args([
            "chrome-extension://abcdefghijklmnopabcdefghijklmnop/",
            "--parent-window=987654",
        ]),
        Ok(CliAction::RunNativeHost)
    );
    assert_eq!(
        parse_cli_args([
            "--parent-window=42",
            "chrome-extension://abcdefghijklmnopabcdefghijklmnop/",
        ]),
        Ok(CliAction::RunNativeHost)
    );
    assert_eq!(
        parse_cli_args(["--register", "abcdefghijklmnopabcdefghijklmnop"]),
        Ok(CliAction::Register {
            extension_id: Some("abcdefghijklmnopabcdefghijklmnop".to_owned()),
        })
    );
    assert_eq!(
        parse_cli_args(["--register=abcdefghijklmnopabcdefghijklmnop"]),
        Ok(CliAction::Register {
            extension_id: Some("abcdefghijklmnopabcdefghijklmnop".to_owned()),
        })
    );
    assert_eq!(
        parse_cli_args([
            "--register-extension",
            "CHROME-EXTENSION://ABCDEFGHIJKLMNOPABCDEFGHIJKLMNOP/",
        ]),
        Ok(CliAction::Register {
            extension_id: Some("abcdefghijklmnopabcdefghijklmnop".to_owned()),
        })
    );
    assert_eq!(parse_cli_args(["--unregister"]), Ok(CliAction::Unregister));
    assert_eq!(parse_cli_args(["--status"]), Ok(CliAction::Status));
    assert_eq!(parse_cli_args(["--help"]), Ok(CliAction::Help));
    assert_eq!(parse_cli_args(["-h"]), Ok(CliAction::Help));
    assert_eq!(parse_cli_args(["--version"]), Ok(CliAction::Version));

    // Bilinmeyen bayraklar ve eksik/hatalı --parent-window kesin reddedilmeli.
    assert!(matches!(
        parse_cli_args(["--unknown-flag"]),
        Err(CliError::UnknownArgument(_))
    ));
    assert!(matches!(
        parse_cli_args(["--foo=bar"]),
        Err(CliError::UnknownArgument(_))
    ));
    assert!(matches!(
        parse_cli_args(["--parent-window=notanumber"]),
        Err(CliError::UnknownArgument(_))
    ));
    assert!(matches!(
        parse_cli_args(["--parent-window=12345"]),
        Err(CliError::UnknownArgument(_))
    ));
    assert!(matches!(
        parse_cli_args(["chrome-extension://abc/", "--parent-window=notanumber"]),
        Err(CliError::UnknownArgument(_))
    ));
    assert!(matches!(
        parse_cli_args(["chrome-extension://abc/", "--unknown"]),
        Err(CliError::UnknownArgument(_))
    ));
    assert!(matches!(
        parse_cli_args(["--register-extension"]),
        Err(CliError::MissingExtensionId { .. })
    ));
    assert!(matches!(
        parse_cli_args(["--register", "--status"]),
        Err(CliError::UnknownArgument(_))
    ));
    assert!(normalize_extension_id("../escape").is_err());
}

#[test]
fn windows_verbatim_prefix_stripping_registry_keys_and_breakaway_flags() {
    assert_eq!(
        strip_windows_verbatim_prefix(r"\\?\C:\Program Files\Damla\damla-bridge.exe"),
        r"C:\Program Files\Damla\damla-bridge.exe"
    );
    assert_eq!(
        strip_windows_verbatim_prefix(r"\\?\UNC\server\share\damla-bridge.exe"),
        r"\\server\share\damla-bridge.exe"
    );
    assert_eq!(
        strip_windows_verbatim_prefix(r"\\?\unc\server\share\damla-bridge.exe"),
        r"\\server\share\damla-bridge.exe"
    );
    assert_eq!(
        strip_windows_verbatim_prefix("/usr/local/bin/damla-bridge"),
        "/usr/local/bin/damla-bridge"
    );
    // 8. bayt sınırında çok-baytlı UTF-8 Türkçe karakterler asla paniklememeli.
    assert_eq!(
        strip_windows_verbatim_prefix("/home/aş/damla-bridge"),
        "/home/aş/damla-bridge"
    );
    assert_eq!(
        strip_windows_verbatim_prefix(r"C:\Ağız\damla-bridge.exe"),
        r"C:\Ağız\damla-bridge.exe"
    );
    assert_eq!(
        strip_windows_verbatim_prefix(r"\\?\C:\Kullanıcılar\Şükrü\damla-bridge.exe"),
        r"C:\Kullanıcılar\Şükrü\damla-bridge.exe"
    );
    assert_eq!(
        strip_windows_verbatim_prefix(r"\\?\UNC\sunucu\şube\damla-bridge.exe"),
        r"\\sunucu\şube\damla-bridge.exe"
    );

    // Windows HKCU kayıt anahtarları Chrome, Edge, Chromium ve Brave'i kapsar.
    let keys: Vec<&str> = WINDOWS_BROWSER_REGISTRY_KEYS
        .iter()
        .map(|(_, k)| *k)
        .collect();
    assert!(keys.contains(&r"Software\Google\Chrome\NativeMessagingHosts\com.damla.bridge"));
    assert!(keys.contains(&r"Software\Microsoft\Edge\NativeMessagingHosts\com.damla.bridge"));
    assert!(keys.contains(&r"Software\Chromium\NativeMessagingHosts\com.damla.bridge"));
    assert!(
        keys.contains(
            &r"Software\BraveSoftware\Brave-Browser\NativeMessagingHosts\com.damla.bridge"
        )
    );
    assert!(
        keys.contains(
            &r"Software\BraveSoftware\Brave-Origin\NativeMessagingHosts\com.damla.bridge"
        )
    );
    assert!(keys.contains(&r"Software\Vivaldi\NativeMessagingHosts\com.damla.bridge"));

    // Windows wakeup bayrakları birincilde CREATE_BREAKAWAY_FROM_JOB içerir, yedekte içermez.
    let (primary, fallback) = windows_wakeup_creation_flags();
    assert_ne!(primary & WIN_CREATE_BREAKAWAY_FROM_JOB, 0);
    assert_eq!(fallback & WIN_CREATE_BREAKAWAY_FROM_JOB, 0);

    // Manifestte `\\?\` öneki kalmışsa hedef dosya diskte gerçekten var olsa bile reddedilmelidir!
    let tmp = tempfile::tempdir().expect("tempdir");
    let real_bin = tmp.path().join("damla-bridge-real");
    fs::write(&real_bin, b"real-binary").expect("write real bin");
    let canonical_real_bin = fs::canonicalize(&real_bin).unwrap_or(real_bin);
    let clean_real_bin = strip_windows_verbatim_prefix(&canonical_real_bin.to_string_lossy());
    let manifest_path = tmp.path().join(MANIFEST_FILE_NAME);
    let raw_bad_manifest = serde_json::json!({
        "name": NATIVE_HOST_NAME,
        "description": "Damla",
        "path": format!(r"\\?\{clean_real_bin}"),
        "type": "stdio",
        "allowed_origins": ["chrome-extension://abcdefghijklmnopabcdefghijklmnop/"]
    });
    fs::write(
        &manifest_path,
        serde_json::to_vec_pretty(&raw_bad_manifest).expect("json"),
    )
    .expect("write");
    let bad_validation = validate_manifest_file(&manifest_path);
    assert!(
        bad_validation.binary_exists,
        "`\\\\?\\` temizlendikten sonra gerçek ikili diskte tespit edilmeli"
    );
    assert_eq!(
        bad_validation.binary_path.as_deref(),
        Some(clean_real_bin.as_str())
    );
    assert!(
        !bad_validation.valid,
        "manifest içindeki `\\\\?\\` öneki hedef ikili var olsa bile reddedilmeli"
    );

    // Göreli yol veya bozuk origin içeren manifestler de reddedilmelidir.
    let rel_manifest = serde_json::json!({
        "name": NATIVE_HOST_NAME,
        "description": "Damla",
        "path": "Cargo.toml",
        "type": "stdio",
        "allowed_origins": ["chrome-extension://abcdefghijklmnopabcdefghijklmnop/"]
    });
    fs::write(
        &manifest_path,
        serde_json::to_vec_pretty(&rel_manifest).expect("json"),
    )
    .expect("write");
    assert!(!validate_manifest_file(&manifest_path).valid);

    let bad_origin_manifest = serde_json::json!({
        "name": NATIVE_HOST_NAME,
        "description": "Damla",
        "path": clean_real_bin,
        "type": "stdio",
        "allowed_origins": ["chrome-extension://../evil/"]
    });
    fs::write(
        &manifest_path,
        serde_json::to_vec_pretty(&bad_origin_manifest).expect("json"),
    )
    .expect("write");
    assert!(!validate_manifest_file(&manifest_path).valid);
}

#[test]
fn unix_registration_targets_existing_browsers_and_verifies_binary_existence() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let config_root = tmp.path().join("config");
    let bin_path = tmp.path().join("damla-bridge");
    fs::write(&bin_path, b"fake-bridge-binary").expect("fake bin");

    // Yalnızca Chrome ve Brave dizinlerini önceden oluştur.
    fs::create_dir_all(config_root.join("google-chrome")).expect("chrome dir");
    fs::create_dir_all(config_root.join("BraveSoftware/Brave-Browser")).expect("brave dir");

    assert!(!is_registered_in_unix_config_root(&config_root));

    let report = register_in_unix_config_root(
        &config_root,
        &bin_path,
        Some("abcdefghijklmnopabcdefghijklmnop"),
    )
    .expect("register");
    assert_eq!(report.written_locations.len(), 2);

    let chrome_manifest = config_root
        .join("google-chrome/NativeMessagingHosts")
        .join(MANIFEST_FILE_NAME);
    let brave_manifest = config_root
        .join("BraveSoftware/Brave-Browser/NativeMessagingHosts")
        .join(MANIFEST_FILE_NAME);
    let edge_manifest = config_root
        .join("microsoft-edge/NativeMessagingHosts")
        .join(MANIFEST_FILE_NAME);
    let chromium_manifest = config_root
        .join("chromium/NativeMessagingHosts")
        .join(MANIFEST_FILE_NAME);

    assert!(chrome_manifest.is_file());
    assert!(brave_manifest.is_file());
    assert!(!edge_manifest.exists());
    assert!(!chromium_manifest.exists());

    // Geride `.tmp` dosyası kalmamış olmalı.
    for entry in fs::read_dir(chrome_manifest.parent().unwrap()).expect("read_dir") {
        let name = entry
            .expect("entry")
            .file_name()
            .to_string_lossy()
            .into_owned();
        assert!(
            !name.ends_with(".tmp"),
            "artık .tmp dosyası bulundu: {name}"
        );
    }

    let parsed: NativeHostManifest =
        serde_json::from_str(&fs::read_to_string(&chrome_manifest).expect("read")).expect("json");
    assert_eq!(parsed.name, NATIVE_HOST_NAME);
    assert_eq!(parsed.host_type, "stdio");
    assert_eq!(
        parsed.allowed_origins,
        vec!["chrome-extension://abcdefghijklmnopabcdefghijklmnop/".to_owned()]
    );
    assert!(is_registered_in_unix_config_root(&config_root));

    // Kayıtlı `damla-bridge` ikilisi diskten silindiğinde `is_registered` mutlaka `false` dönmelidir!
    fs::remove_file(&bin_path).expect("remove bin");
    let status_after_delete = registration_status_in_unix_config_root(&config_root);
    assert!(!status_after_delete.registered);
    assert!(!is_registered_in_unix_config_root(&config_root));

    // İkili geri geldiğinde tekrar geçerli olur; unregister tümünü temizler.
    fs::write(&bin_path, b"fake-bridge-binary").expect("recreate bin");
    assert!(is_registered_in_unix_config_root(&config_root));

    let unreg = unregister_in_unix_config_root(&config_root).expect("unregister");
    assert_eq!(unreg.removed_locations.len(), 2);
    assert!(!is_registered_in_unix_config_root(&config_root));
}

#[test]
fn unix_registration_in_clean_config_root_installs_all_four_browsers() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let config_root = tmp.path().join("clean-config");
    let bin_path = tmp.path().join("damla-bridge");
    fs::write(&bin_path, b"fake-bin").expect("bin");

    let report = register_in_unix_config_root(
        &config_root,
        &bin_path,
        Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"),
    )
    .expect("register clean");
    assert_eq!(report.written_locations.len(), UNIX_BROWSER_DIRS.len());
    assert!(is_registered_in_unix_config_root(&config_root));

    // Kimlik vermeden tekrar `--register` sabit varsayılan kimliği ve mevcut `allowed_origins` listesini korumalı.
    let refreshed = register_in_unix_config_root(&config_root, &bin_path, None).expect("refresh");
    assert!(
        refreshed
            .allowed_origins
            .contains(&damla_shared::default_extension_origin())
    );
    assert!(
        refreshed
            .allowed_origins
            .contains(&"chrome-extension://bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb/".to_owned())
    );
}

#[test]
fn unix_registration_without_extension_id_succeeds_automatically_in_clean_root() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let config_root = tmp.path().join("fresh-config");
    let bin_path = tmp.path().join("damla-bridge");
    fs::write(&bin_path, b"fake-bin").expect("bin");

    // Kullanıcıdan hiçbir kimlik kodu istemeden temiz ortamda otomatik kayıt yapılabilmeli.
    let report = register_in_unix_config_root(&config_root, &bin_path, None).expect("auto-reg");
    assert_eq!(report.written_locations.len(), UNIX_BROWSER_DIRS.len());
    assert_eq!(
        report.allowed_origins,
        vec![damla_shared::default_extension_origin()]
    );
    assert!(is_registered_in_unix_config_root(&config_root));
}

#[test]
fn unix_registration_discovers_brave_origin_vivaldi_and_custom_brave_channels() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let config_root = tmp.path().join("config");
    let bin_path = tmp.path().join("damla-bridge");
    fs::write(&bin_path, b"fake-bin").expect("bin");

    // Brave Origin, Vivaldi ve gelecekteki özel bir BraveSoftware kanalı oluştur.
    fs::create_dir_all(config_root.join("BraveSoftware/Brave-Origin")).expect("brave origin");
    fs::create_dir_all(config_root.join("BraveSoftware/Brave-Custom")).expect("brave custom");
    fs::create_dir_all(config_root.join("vivaldi")).expect("vivaldi");

    let report = register_in_unix_config_root(
        &config_root,
        &bin_path,
        Some("bcemiddgafhljkibhlcblbkekpiffhem"),
    )
    .expect("register");
    assert_eq!(report.written_locations.len(), 3);

    let origin_manifest = config_root
        .join("BraveSoftware/Brave-Origin/NativeMessagingHosts")
        .join(MANIFEST_FILE_NAME);
    let custom_manifest = config_root
        .join("BraveSoftware/Brave-Custom/NativeMessagingHosts")
        .join(MANIFEST_FILE_NAME);
    let vivaldi_manifest = config_root
        .join("vivaldi/NativeMessagingHosts")
        .join(MANIFEST_FILE_NAME);
    assert!(origin_manifest.is_file());
    assert!(custom_manifest.is_file());
    assert!(vivaldi_manifest.is_file());

    let status = registration_status_in_unix_config_root(&config_root);
    assert!(status.registered);
    assert!(
        status
            .browsers
            .iter()
            .any(|b| b.browser == "brave-origin" && b.registered)
    );
    assert!(
        status
            .browsers
            .iter()
            .any(|b| b.browser == "vivaldi" && b.registered)
    );
    assert!(
        status
            .browsers
            .iter()
            .any(|b| b.browser == "brave-custom" && b.registered)
    );

    // Kimlik vermeden yenileme hem sabit varsayılan kimliği hem Brave Origin manifestindeki mevcut origin'i korumalı.
    let refreshed = register_in_unix_config_root(&config_root, &bin_path, None).expect("refresh");
    assert!(
        refreshed
            .allowed_origins
            .contains(&damla_shared::default_extension_origin())
    );
    assert!(
        refreshed
            .allowed_origins
            .contains(&"chrome-extension://bcemiddgafhljkibhlcblbkekpiffhem/".to_owned())
    );

    let unreg = unregister_in_unix_config_root(&config_root).expect("unregister");
    assert_eq!(unreg.removed_locations.len(), 3);
    assert!(!origin_manifest.exists());
    assert!(!custom_manifest.exists());
    assert!(!vivaldi_manifest.exists());
    assert!(!is_registered_in_unix_config_root(&config_root));
}

#[test]
fn binary_unknown_flag_exits_immediately_with_help_without_hanging_on_stdin() {
    let bin = env!("CARGO_BIN_EXE_damla-bridge");
    let mut child = Command::new(bin)
        .arg("--unknown-nonexistent-flag")
        .stdin(Stdio::piped()) // Stdin özellikle açık bırakılır: asılı kalırsa test başarısız olur!
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("damla-bridge başlatılmalı");

    // Stdin tutamacını bilerek kapatma; sürecin kendi kendine hemen çıkması gerekir.
    let _kept_open_stdin = child.stdin.take();

    let deadline = Instant::now() + Duration::from_secs(3);
    let status = loop {
        if let Some(status) = child.try_wait().expect("try_wait") {
            break status;
        }
        assert!(
            Instant::now() < deadline,
            "damla-bridge bilinmeyen -- bayrağında stdin üzerinde asılı kaldı!"
        );
        std::thread::sleep(Duration::from_millis(20));
    };

    assert!(
        !status.success(),
        "bilinmeyen bayrak sıfır dışı çıkış vermeli"
    );
    let output = child.wait_with_output().expect("output");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("--register"));
    assert!(stderr.contains("--status"));
}

#[test]
fn binary_invalid_json_returns_error_frame_and_exit_code_zero() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let bin = env!("CARGO_BIN_EXE_damla-bridge");

    let mut child = Command::new(bin)
        .args([
            "chrome-extension://abcdefghijklmnopabcdefghijklmnop/",
            "--parent-window=0",
        ])
        .env("XDG_DATA_HOME", tmp.path())
        .env("LOCALAPPDATA", tmp.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("damla-bridge başlatılmalı");

    {
        let mut stdin = child.stdin.take().expect("stdin");
        stdin
            .write_all(&encode_le_frame(b"{broken-json"))
            .expect("write broken");
        stdin
            .write_all(&encode_le_frame(br#"{"type":"ping"}"#))
            .expect("write ping");
        stdin.flush().expect("flush");
    }

    let output = child.wait_with_output().expect("wait_with_output");
    assert!(
        output.status.success(),
        "bozuk JSON exit code 1 ile süreci öldürmemeli; stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );

    let responses = decode_all_responses(&output.stdout);
    assert_eq!(responses.len(), 2);
    assert!(matches!(
        &responses[0],
        BridgeResponse::Error { code, .. } if code == BRIDGE_ERR_INVALID_JSON
    ));
    assert!(matches!(&responses[1], BridgeResponse::Pong { .. }));
}

#[cfg(unix)]
#[test]
fn binary_cli_register_status_unregister_and_wakeup_launch_work_end_to_end() {
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    use damla_bridge::{ENV_APP_BINARY, RegistrationStatus, SystemAppWaker};
    use damla_shared::BRIDGE_WAKEUP_ARG;

    let tmp = tempfile::tempdir().expect("tempdir");
    let fake_home = tmp.path().join("home");
    let fake_data = tmp.path().join("data");
    fs::create_dir_all(fake_home.join(".config/google-chrome")).expect("chrome dir");

    let bin = env!("CARGO_BIN_EXE_damla-bridge");

    // 1) İlk durum: kayıtlı değil.
    let st0 = Command::new(bin)
        .arg("--status")
        .env("HOME", &fake_home)
        .env_remove("XDG_CONFIG_HOME")
        .output()
        .expect("status 0");
    assert!(st0.status.success());
    let parsed0: RegistrationStatus = serde_json::from_slice(&st0.stdout).expect("status0 json");
    assert!(!parsed0.registered);

    // 2) --register-extension ile kayıt.
    let reg = Command::new(bin)
        .args(["--register-extension", "abcdefghijklmnopabcdefghijklmnop"])
        .env("HOME", &fake_home)
        .env_remove("XDG_CONFIG_HOME")
        .output()
        .expect("register");
    assert!(
        reg.status.success(),
        "register stderr={}",
        String::from_utf8_lossy(&reg.stderr)
    );

    // 3) --status kayıtlı ve ikili var olarak dönmeli.
    let st1 = Command::new(bin)
        .arg("--status")
        .env("HOME", &fake_home)
        .env_remove("XDG_CONFIG_HOME")
        .output()
        .expect("status 1");
    assert!(st1.status.success());
    let parsed1: RegistrationStatus = serde_json::from_slice(&st1.stdout).expect("status1 json");
    assert!(parsed1.registered);
    assert!(
        parsed1
            .browsers
            .iter()
            .any(|b| b.browser == "google-chrome" && b.registered && b.binary_exists)
    );

    // 4) --unregister ile kaldır.
    let unreg = Command::new(bin)
        .arg("--unregister")
        .env("HOME", &fake_home)
        .env_remove("XDG_CONFIG_HOME")
        .output()
        .expect("unregister");
    assert!(unreg.status.success());

    let st2 = Command::new(bin)
        .arg("--status")
        .env("HOME", &fake_home)
        .env_remove("XDG_CONFIG_HOME")
        .output()
        .expect("status 2");
    let parsed2: RegistrationStatus = serde_json::from_slice(&st2.stdout).expect("status2 json");
    assert!(!parsed2.registered);

    // 5) Gerçek detached `--bridge-wakeup` başlatması ve `bridge_inbox` yazımı.
    let wakeup_marker = tmp.path().join("wakeup_args.txt");
    let wakeup_marker_tmp = tmp.path().join("wakeup_args.txt.tmp");
    let fake_app = tmp.path().join("fake-damla-app");
    fs::write(
        &fake_app,
        format!(
            "#!/bin/sh\nprintf '%s' \"$*\" > \"{tmp}\" && mv \"{tmp}\" \"{final_path}\"\n",
            tmp = wakeup_marker_tmp.display(),
            final_path = wakeup_marker.display()
        ),
    )
    .expect("write fake app");
    fs::set_permissions(&fake_app, fs::Permissions::from_mode(0o755)).expect("chmod");

    let mut child = Command::new(bin)
        .env("XDG_DATA_HOME", &fake_data)
        .env(ENV_APP_BINARY, &fake_app)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn bridge");

    {
        let mut stdin = child.stdin.take().expect("stdin");
        stdin
            .write_all(&encode_le_frame(
                br#"{"type":"enqueue","url":"https://cdn.example.com/live/master.m3u8","page_url":"https://site.example.com/watch"}"#,
            ))
            .expect("write enqueue");
        stdin.flush().expect("flush");
    }

    let output = child.wait_with_output().expect("wait");
    assert!(output.status.success());
    let responses = decode_all_responses(&output.stdout);
    assert_eq!(responses.len(), 1);
    assert!(matches!(
        &responses[0],
        BridgeResponse::Queued {
            app_launched: true,
            ..
        }
    ));

    let deadline = Instant::now() + Duration::from_secs(3);
    while !wakeup_marker.exists() {
        assert!(
            Instant::now() < deadline,
            "detached --bridge-wakeup sahte uygulamayı uyandırmadı"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let recorded_args = fs::read_to_string(&wakeup_marker).expect("read marker");
    assert_eq!(recorded_args, BRIDGE_WAKEUP_ARG);

    // 6) Başlatılamayan ikili için launch hatası paniksiz false döner.
    let missing_waker =
        SystemAppWaker::with_binary(Path::new("/nonexistent/damla-app").to_path_buf());
    assert!(!missing_waker.wake_main_app());
}

#[cfg(unix)]
#[test]
fn appimage_ephemeral_mount_bridge_is_staged_atomically_to_persistent_bin_dir() {
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    use damla_bridge::{
        is_ephemeral_mount_path, record_persistent_app_binary,
        register_in_unix_config_root_with_persistent_dir,
    };

    assert!(is_ephemeral_mount_path(Path::new(
        "/tmp/.mount_DamlaABC123/usr/bin/damla-bridge"
    )));
    assert!(!is_ephemeral_mount_path(Path::new(
        "/home/user/.local/share/damla/bin/damla-bridge"
    )));
    assert!(!is_ephemeral_mount_path(Path::new("/usr/bin/damla-bridge")));

    let tmp = tempfile::tempdir().expect("tempdir");
    let config_root = tmp.path().join("config");
    let persistent_data_dir = tmp.path().join("share/damla");
    let persistent_bin_dir = persistent_data_dir.join("bin");
    fs::create_dir_all(config_root.join("google-chrome")).expect("chrome dir");

    // Geçici AppImage mount yolunu birebir simüle et: `<tmp>/.mount_DamlaTest01/usr/bin/damla-bridge`
    let mount_root = tmp.path().join(".mount_DamlaTest01");
    let mount_bin_dir = mount_root.join("usr/bin");
    fs::create_dir_all(&mount_bin_dir).expect("mount dir");
    let ephemeral_bridge = mount_bin_dir.join("damla-bridge");
    let payload = b"#!/bin/sh\necho damla-bridge-appimage\n";
    fs::write(&ephemeral_bridge, payload).expect("write ephemeral bridge");

    let report = register_in_unix_config_root_with_persistent_dir(
        &config_root,
        &ephemeral_bridge,
        Some(&persistent_bin_dir),
        Some("abcdefghijklmnopabcdefghijklmnop"),
    )
    .expect("appimage persistent registration");

    let expected_persistent = fs::canonicalize(persistent_bin_dir.join("damla-bridge"))
        .expect("persistent bridge must exist");
    assert_eq!(report.binary_path, expected_persistent.to_string_lossy());
    assert!(!report.binary_path.contains(".mount_"));

    // 0o755 izin ve içerik doğrula
    let mode = fs::metadata(&expected_persistent)
        .expect("meta")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o755);
    assert_eq!(fs::read(&expected_persistent).expect("read"), payload);

    // Geçici AppImage mount dizini silindikten sonra bile kayıt geçerli kalmalıdır!
    fs::remove_dir_all(&mount_root).expect("unmount simulated appimage");
    assert!(is_registered_in_unix_config_root(&config_root));

    // Manifestte geçici `.mount_` yolu varsa `validate_manifest_file` geçersiz saymalıdır.
    let fake_mount_dir = tmp.path().join(".mount_Stale99/usr/bin");
    fs::create_dir_all(&fake_mount_dir).expect("fake mount");
    let stale_bin = fake_mount_dir.join("damla-bridge");
    fs::write(&stale_bin, b"stale").expect("stale");
    let bad_manifest_path = tmp.path().join("bad-mount-manifest.json");
    let bad_manifest = serde_json::json!({
        "name": NATIVE_HOST_NAME,
        "description": "Damla",
        "path": stale_bin.to_string_lossy(),
        "type": "stdio",
        "allowed_origins": ["chrome-extension://abcdefghijklmnopabcdefghijklmnop/"]
    });
    fs::write(
        &bad_manifest_path,
        serde_json::to_vec_pretty(&bad_manifest).expect("json"),
    )
    .expect("write bad manifest");
    assert!(
        !validate_manifest_file(&bad_manifest_path).valid,
        "geçici .mount_ yolunu işaret eden manifest geçersiz sayılmalı"
    );

    // Kalıcı AppImage yolu pointer kaydı geçici .mount_ yollarını reddetmeli, gerçek dosyayı kaydetmeli.
    let fake_appimage = tmp.path().join("Damla.AppImage");
    fs::write(&fake_appimage, b"fake-appimage").expect("fake appimage");
    record_persistent_app_binary(&persistent_data_dir, &stale_bin).expect("ignore mount");
    assert!(!persistent_data_dir.join("app_binary_path.txt").exists());
    record_persistent_app_binary(&persistent_data_dir, &fake_appimage).expect("record appimage");
    assert_eq!(
        fs::read_to_string(persistent_data_dir.join("app_binary_path.txt")).expect("read pointer"),
        fake_appimage.to_string_lossy()
    );
}
