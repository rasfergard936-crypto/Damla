# Damla — Faz B1 Denetim Raporu (`AUDIT_REPORT.md`)

**Denetim Tarihi:** 30 Aralık 2026  
**Kapsam:** Faz B1 — Portsuz Native Messaging Köprüsü (`crates/damla-bridge`), paylaşılan köprü protokolü ve SQLite v3 `bridge_inbox` şeması (`crates/damla-shared/src/bridge.rs`, `crates/damla-shared/src/db.rs`, `crates/damla-shared/src/models.rs`), masaüstü uygulaması `--bridge-wakeup` ve `bridge_inbox` tüketicisi (`crates/damla-app/src/bridge_inbox.rs`, `crates/damla-app/src/lib.rs`, `crates/damla-app/src/ipc.rs`, `crates/damla-app/tests/bridge_inbox_integration.rs`) ile Linux + Windows (`#[cfg(windows)]`) uyumluluğu  
**Referans Belgeler:** `AGENTS.md`, `docs/SPEC.md` (§7.1), `docs/PHASES.md` (Faz B1), `docs/AUDIT_CHECKLIST.md` (§6)  
**İlk Salt-Okunur Denetim Durumu:** **DÜZELTME GEREKLİ** *(1× P0 UTF-8 sınır paniği, 2× P1 Windows derleme/clippy kırılması ve doğrulama sertleştirmesi)*  
**Düzeltme Sonrası Nihai Sonuç:** **PASS**

---

## 1. Faz B1 Özel Denetim Noktaları ve Kanıt Matrisi

| Denetim Noktası | Sonuç | Kod ve Test Kanıtı |
|---|---|---|
| **Açık HTTP / TCP / UDP portu yok** | **PASS** | `crates/damla-bridge/Cargo.toml` ve `cargo tree -p damla-bridge` sıfır ağ/HTTP bağımlılığı (`axum`, `hyper`, `reqwest`, `warp`, `tiny_http` vb. yok). `damla-bridge`, `bridge.rs` ve `bridge_inbox.rs` içinde `TcpListener`, `UdpSocket`, `std::net`, `tokio::net` taraması **0 eşleşme**. İletişim yalnızca stdin/stdout 4-byte LE framing + paylaşılan SQLite WAL `bridge_inbox` + `Damla --bridge-wakeup` üzerinden. |
| **`1 MiB` yanıt sınırı (`1_048_576` bayt)** | **PASS** | `MAX_HOST_RESPONSE_BYTES = 1_048_576`; `write_frame` sınırı yazım öncesi denetler ve aşarsa tek bayt yazmadan `FramingError::ResponseTooLarge` döner. `write_response_with_size_fallback` aşım durumunda garanti küçük `BridgeResponse::Error { code: "response_too_large" }` yazar. `framing_roundtrip_and_exact_1_mib_response_limit` tam `1_048_576` (geçer), `1_048_577` (reddedilir, 0 bayt yazılır) ve fallback davranışını test eder. |
| **Bozuk JSON, kesik akış ve aşırı büyük yükte çökmeme** | **PASS** | `handle_raw_message` bozuk sözdizimi, geçersiz UTF-8, şema dışı JSON ve boş çerçevede paniklemeden `BridgeResponse::Error { code: "invalid_json" }` döner; `run_native_host_loop` oturumu öldürmeden sonraki çerçeveleri işler. `host_loop_returns_invalid_json_without_dying_and_continues_session`, `host_loop_emits_bridge_error_on_oversized_and_truncated_streams_without_panic` ve canlı ikili testi `binary_invalid_json_returns_error_frame_and_exit_code_zero` (exit code `0`) ile kanıtlandı. |
| **`--register`, `--register-extension` ve bilinmeyen `--` bayrakları** | **PASS** | `cli.rs` `--register [<ID>]`, `--register=<ID>`, `--register-extension <ID>`, `--register-extension=<ID>`, `--unregister`, `--status`, `--help`/`-h`, `--version`/`-V` ile Chrome Native Messaging argümanlarını (`chrome-extension://...`, `--parent-window[=]<sayı>`) destekler. Bilinmeyen her `--` bayrağında veya hatalı/tek başına `--parent-window`'da stdin üzerinde asılı kalmadan anında `stderr`'e yardım basıp `ExitCode::from(2)` döner (`cli_parser_supports_flags_chrome_args_and_rejects_unknown_flags`, `binary_unknown_flag_exits_immediately_with_help_without_hanging_on_stdin`). |
| **`is_registered()` exe dosya varlığı ve Windows `\\?\` temizliği** | **PASS** *(F-B1-01 & F-B1-03 düzeltildi)* | `normalize_manifest_binary_path`, `NativeHostManifest::new` ve `register_windows` Windows `canonicalize()` kaynaklı `\\?\` ve `\\?\UNC\` öneklerini temizleyerek manifest ve `HKCU` kayıt defterine standart yol yazar. `is_registered()` / `validate_manifest_file()` hem manifest şemasını, hem `allowed_origins` geçerliliğini, hem `\\?\` öneki olmadığını, hem mutlak yol olduğunu hem de işaret edilen `damla-bridge` ikilisinin diskte gerçekten dosya olarak var olduğunu (`is_file()`) doğrular. |
| **Platform kayıt yolları ve `Damla --bridge-wakeup`** | **PASS** | Linux 4 tarayıcı (`google-chrome`, `chromium`, `microsoft-edge`, `BraveSoftware/Brave-Browser`), Windows `HKCU` 4 tarayıcı anahtarı + `%LOCALAPPDATA%\Damla\com.damla.bridge.json`, atomik `.tmp` + üstel geri çekilmeli rename. `wakeup.rs` her iki platformda `stdin/stdout/stderr = Stdio::null()`, Unix `process_group(0)`, Windows `CREATE_BREAKAWAY_FROM_JOB | CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS` (+ yedek bayrak) kullanır. `damla-app` hem soğuk açılışta hem `tauri-plugin-single-instance` üzerinden `bridge_inbox` kayıtlarını araçlar hazırsa hemen, değilse ilk kurulum bitince atomik `IMMEDIATE` transaction ile kuyruğa aktarır (`bridge_inbox_integration`: 3/3 PASS). |
| **Bellek güvenliği, bloklamayan SQLite ve sıfır jargon** | **PASS** | `damla-bridge`, `damla-shared` ve `bridge_inbox.rs` dosyalarının tamamında `#![forbid(unsafe_code)]`; `PR_SET_PDEATHSIG` 0 eşleşme; üretim kodunda `unwrap()`/`expect()` 0 eşleşme; tüm `bridge_inbox` SQLite erişimleri `tokio::task::spawn_blocking` içinde; tüm köprü hata yanıtları yasaklı 15 teknik jargondan arınmış (testli). |

---

## 2. Tespit Edilen Hatalar ve Uygulanan Düzeltmeler

### F-B1-01 (**P0 — DÜZELTİLDİ**, Çalışma Zamanı Paniği): `strip_windows_verbatim_prefix` Türkçe / Çok-Baytlı UTF-8 Yollarda Panikliyordu
- **Konum:** `crates/damla-bridge/src/registry.rs:154-162`
- **Kanıt:** `if raw.len() >= 8 && raw[..8].eq_ignore_ascii_case(r"\\?\UNC\")` satırı `raw.len()` bayt uzunluğunu kontrol edip doğrudan `&raw[..8]` dilimlemesi yapıyordu. 8. baytın çok-baytlı UTF-8 karakter içine düştüğü geçerli Türkçe yollarda (ör. `/home/aş/damla-bridge` veya `C:\Ağız\damla-bridge.exe`) `byte index 8 is not a char boundary` paniğiyle `--register`, `--status` ve `is_registered()` anında çöküyordu.
- **Düzeltme:** `raw.strip_prefix(r"\\?\")` sonrası `rest.as_bytes()[..4].eq_ignore_ascii_case(b"UNC\\")` bayt karşılaştırmasına geçildi; tüm UTF-8 girdiler için paniksizliği kanıtlandı ve Türkçe çok-baytlı yol regresyon testleri eklendi.

### F-B1-02 (**P1 — DÜZELTİLDİ**, Windows CI / `clippy -D warnings` Kırılması): `bridge_tests.rs` İçinde 5 Unix-Özgü Import Koşulsuzdu
- **Konum:** `crates/damla-bridge/tests/bridge_tests.rs:5, 12-13, 23`
- **Kanıt:** `Path`, `ENV_APP_BINARY`, `RegistrationStatus`, `SystemAppWaker` ve `BRIDGE_WAKEUP_ARG` yalnızca `#[cfg(unix)]` ile işaretli `binary_cli_register_status_unregister_and_wakeup_launch_work_end_to_end` testinde kullanılıyordu; Windows üzerinde `cargo clippy --workspace --all-targets -- -D warnings` 5 adet `unused_imports` hatasıyla kırılacaktı.
- **Düzeltme:** Bu 5 import ilgili `#[cfg(unix)]` test kapsamına alındı; üst düzeydeki tüm importların platformdan bağımsız testlerde kullanıldığı doğrulandı.

### F-B1-03 (**P1 — DÜZELTİLDİ**, Doğrulama, CLI, URL ve Başlatma Sırası Sertleştirmesi)
- **`crates/damla-bridge/src/registry.rs` (`validate_manifest_file`, `is_valid_origin`):** Göreli manifest `path` değerleri (`!is_absolute()`) ve bozuk `allowed_origins` girdileri (`chrome-extension://../evil/`) artık reddediliyor. Testlerde `\\?\` önekli manifestin **diskte gerçekten var olan bir ikiliye** işaret etse bile reddedildiği kanıtlandı.
- **`crates/damla-bridge/src/cli.rs` (`is_chrome_native_messaging_invocation`, `normalize_extension_id`):** `--parent-window=<değer>` artık yalnızca ASCII rakamları kabul ediyor ve `chrome-extension://` origin olmadan tek başına host moduna geçip stdin'de asılı kalmıyor; büyük harfli `CHROME-EXTENSION://...` önekleri normalize ediliyor.
- **`crates/damla-shared/src/bridge.rs` (`is_http_or_https_url`, `is_blob_url`):** URL gövdesindeki boşluk ve kontrol karakterleri (`\r`, `\n`, `\0`) reddedildi; platform veri dizini çözümleyicisi (`resolve_data_dir_for_unix` / `resolve_data_dir_for_windows`) birim testiyle kilitlendi.
- **`crates/damla-app/src/lib.rs` (`setup`):** `app.manage(Arc<AppState>)` çağrısı başlangıç `bridge_inbox` tüketimi tetiklenmeden önceye alınarak açılış anında gelen eşzamanlı `single-instance` `--bridge-wakeup` çağrılarında `try_state()` yarış penceresi kapatıldı.
- **`crates/damla-bridge/tests/bridge_tests.rs`:** `run_native_host_loop` için aşırı büyük gelen çerçeve (`message_too_large`) ve kesik akış (`invalid_json`) hata yanıtı testleri eklendi.

---

## 3. Düzeltme Sonrası Zorunlu Doğrulama Kapısı Çıktıları (`PASS`)

- `cargo fmt --all -- --check` → **0 fark**
- `cargo test --workspace` → **107 passed, 0 failed** *(11 ignored: canlı ağ E2E testleri)*
  - `damla-app` birim testleri (`src/lib.rs`): **57 passed, 0 failed, 1 ignored**
  - `damla-app` entegrasyon (`bridge_inbox_integration`): **3 passed, 0 failed**
  - `damla-app` entegrasyon (`orchestrator_integration`): **12 passed, 0 failed**
  - `damla-app` canlı E2E (`e2e_live`): **0 failed, 10 ignored**
  - `damla-bridge` entegrasyon (`bridge_tests`): **11 passed, 0 failed**
  - `damla-shared` birim testleri (`src/lib.rs`): **24 passed, 0 failed**
- `cargo clippy --workspace --all-targets -- -D warnings` → **0 hata, 0 uyarı**
- `cd ui && npx tsc --noEmit && npm run build` → **0 hata, 0 uyarı**

---

**Nihai Karar:** **PASS** — Faz B1 (`crates/damla-bridge` + `bridge_inbox` + `--bridge-wakeup`) commit ve Faz B2'ye geçiş için onaylandı.
