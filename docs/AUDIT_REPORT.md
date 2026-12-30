# Damla — Faz B2 ve Proje Geneli Final Denetim Raporu (`AUDIT_REPORT.md`)

**Denetim Tarihi:** 30 Aralık 2026  
**Kapsam:** Faz B2 (GitHub paketsiz kurulum MV3 eklentisi `extension/`, `scripts/package-extension.sh` + `scripts/test-extension.mjs`, `damla-app` Tarayıcı Eklentisi ayarları ve Linux AppImage kalıcı `damla-bridge` koruması, özel Damla ikonları, Linux `.AppImage`/`.deb` ve Windows Inno Setup `installer/damla.iss` paketlemesi, `.github/workflows/ci.yml` ve `.github/workflows/release.yml`) + tüm proje geneli (`crates/damla-shared`, `crates/damla-app`, `crates/damla-bridge`, `ui/`) son denetimi  
**Referans Belgeler:** `AGENTS.md`, `docs/SPEC.md`, `docs/PHASES.md`, `docs/AUDIT_CHECKLIST.md`, `docs/VERIFIED_FLAGS.md`  
**İlk Salt-Okunur Denetim Durumu:** **DÜZELTME GEREKLİ** *(1× P0 Windows release `tauri/custom-protocol` eksikliği, 3× P1 Inno Setup `AppId` sözdizimi, Linux CI `APPIMAGE_EXTRACT_AND_RUN=1` ve `cargo fmt` uyumsuzluğu)*  
**Düzeltme Sonrası Nihai Sonuç:** **PASS**

---

## 1. Faz B2 Özel Denetim Noktaları ve Kanıt Matrisi

| # | Denetim Noktası | Sonuç | Kod, İkili ve Test Kanıtı |
|---|---|---|---|
| **1** | **MV3 eklentisi (`extension/`):** sıfır inline script, `"world": "MAIN"`, gerçek PNG ikonlar, `chrome.storage.session`, YouTube/sosyal sitelerde tek tık sayfa URL gönderimi, diğer sitelerde akış yakalama + reklam eleme + çift tık kilidi, sıfır AI-slop ve sıfır jargon | **PASS** | `extension/manifest.json`: `manifest_version: 3`, `content_security_policy.extension_pages = "script-src 'self'; object-src 'none'"`, `page-hook.js` `"world": "MAIN"` + `"run_at": "document_start"` + `"all_frames": true`, `content-bridge.js` `"world": "ISOLATED"`. `extension/popup.html` sıfır inline `<script>` ve sıfır `on*` özniteliği; `popup.js` sıfır `innerHTML`. `extension/icons/icon-{16,32,48,128}.png` gerçek PNG başlığı (`\x89PNG`) ve tam `16×16`..`128×128` boyutlarda düz `#2563EB` + beyaz damla ikonu. `background.js` yalnızca `chrome.storage.session` kullanır; `DIRECT_PLATFORM_DOMAINS` (YouTube, Instagram, TikTok, X/Twitter, Vimeo, Twitch, Dailymotion) sekmelerinde akış yakalamayı kapatıp tek tıkla `pageUrl` gönderir; diğer sitelerde `webRequest` + `page-hook.js` (`URL.createObjectURL`/`fetch`/`XHR` + EME/manifest erken DRM tespiti) + reklam/segment/kısa-klip elemesi + hem `popup.js` (`sendingInFlight` + `sentKeys` + 3s) hem `background.js` (`inFlightSends` 3000ms) çift tık kilidi uygular. `popup.css`/`popup.html`/`popup.js`/`background.js` birebir açık/koyu palet, sistem fontu, `tabular-nums`, sıfır AI-slop ve sıfır jargon (`node --test scripts/test-extension.mjs`: **7/7 PASS**). |
| **2** | **`damla-extension.zip` kök düzeni** | **PASS** | `bash scripts/package-extension.sh dist/damla-extension.zip` ve Python `zipfile` doğrulaması: 14 girdi, `manifest.json`, `background.js`, `page-hook.js`, `content-bridge.js`, `popup.html`, `popup.css`, `popup.js`, `lib/media-filter.js` ve `icons/icon-{16,32,48,128}.png` doğrudan zip kökünde (`extension/` üst klasörü yok). |
| **3** | **`tauri.conf.json` kimliği, sidecar'sız `cargo test`, Linux AppImage kalıcı `damla-bridge` kopyalaması** | **PASS** | `crates/damla-app/tauri.conf.json` içinde `"identifier": "com.damla.desktop"` tanımlı ve `externalBin` yok; sidecar yalnızca `tauri.release.conf.json` içinde izole edilmiş. `crates/damla-app/bin` dizini yokken (`exists() == false`) `cargo test --workspace` (**111/111 PASS**) geçiyor. `crates/damla-bridge/src/registry.rs` (`is_ephemeral_mount_path`, `ensure_persistent_bridge_binary_in_dir`, `copy_executable_atomic`) + `crates/damla-app/src/bridge_setup.rs` (`persist_app_launcher_path`, `register_browser_extension`) Linux AppImage `.mount_`/`$APPDIR` tespitini yapıp `~/.local/share/damla/bin/damla-bridge` yoluna `0o755` ile atomik kopyalıyor; `crates/damla-bridge/tests/bridge_tests.rs::appimage_ephemeral_mount_bridge_is_staged_atomically_to_persistent_bin_dir` mount silindikten sonra dahi kaydın geçerli kaldığını ve bayat `.mount_` manifestlerinin reddedildiğini kanıtlıyor. |
| **4** | **`installer/damla.iss`, `.github/workflows/ci.yml` ve `release.yml` tutarlılığı** | **PASS** *(F-B2-01, F-B2-02, F-B2-03 düzeltildi)* | `release.yml`: `permissions: contents: write`, `ubuntu-22.04` + `NO_STRIP: "true"` + `APPIMAGE_EXTRACT_AND_RUN: "1"`, `windows-latest` + `cargo build --release -p damla-app --features tauri/custom-protocol` + `ISCC.exe` → `dist/Damla-Setup.exe`. `installer/damla.iss`: geçerli `AppId={{8E9A3F64-7B41-4A1E-9C35-3F6D2A7D5C18}`, göreli yollar (`..\target\release\damla-app.exe`, `..\target\release\damla-bridge.exe`, `..\crates\damla-app\icons\icon.ico`, `..\dist`), `[UninstallRun]` `damla-bridge.exe --unregister`. `.deb`, `.AppImage` ve `damla.iss` içinde 4 harici araç (`yt-dlp`, `deno`, `N_m3u8DL-RE`, `ffmpeg`/`ffprobe`) kesinlikle gömülmemiş. |

---

## 2. Proje Geneli 9 Kırmızı Çizgi ve Çapraz Platform Özeti

- **Mimari Sınır:** Yalnızca 3 Rust crate (`damla-shared`, `damla-app`, `damla-bridge`) + `ui/`; özel indirme motoru yok; kararlı Tauri v2 (`2.13.1`) + React 19 + TypeScript + Vite + Tailwind CSS v4 + `lucide-react`.
- **Bellek Güvenliği & Süreç İzolasyonu:** Tüm crate ve modüllerde `#![forbid(unsafe_code)]` (yalnızca `crates/damla-app/src/platform_process.rs` istisna); `PR_SET_PDEATHSIG` tüm kod tabanında **0 eşleşme**; Linux `process_group(0)` + `killpg(SIGTERM → 2s → SIGKILL)`; Windows `Job Object` (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) + `CREATE_NO_WINDOW`; her alt süreçte `stdin(Stdio::null())`.
- **Bloklamayan SQLite & Köprü:** Tüm SQLite okuma/yazmaları `tokio::task::spawn_blocking` içinde; `damla-bridge` sıfır ağ portu, 4-byte LE framing, `1 MiB` yanıt sınırı; `winreg 0.56.0` (`HKCU`) ve `windows-sys 0.101.0` (`HANDLE`, `CreateJobObjectW`, `AssignProcessToJobObject`, `CREATE_NO_WINDOW`) ile `tokio 1.55.1` (`Child::raw_handle`) API'leri Windows hedefi için kaynak koddan doğrulandı.
- **Sıfır Jargon & Anti-AI-Slop & Güvenlik:** `ui/src/` ve `extension/popup.*` taramalarında yasaklı 15 teknik jargon terimi ve yasaklı CSS/Tailwind desenleri **0 eşleşme**; üretim Rust kodunda `--cookies-from-browser` ve `yt-dlp -U`/`--update` **0 eşleşme**; `crates/damla-app/capabilities/default.json` en az yetkili.

---

## 3. Tespit Edilen Gerçek `P0`/`P1` Hatalar ve Uygulanan Kök Neden Düzeltmeleri

### F-B2-01 (**P0 — DÜZELTİLDİ**, Windows Sürümü Kırık Arayüz): `release.yml` Windows Derlemesi `tauri/custom-protocol` Özelliğini Etkinleştirmiyordu
- **Konum:** `.github/workflows/release.yml:99-100`
- **Kanıt:** `tauri 2.13.1` `default` özellik kümesinde `custom-protocol` bulunmaz; `tauri-macros 2.8.1` (`src/context.rs:155`) `dev: cfg!(not(feature = "custom-protocol"))` olarak derlenir. `tauri.conf.json` içinde `devUrl: "http://localhost:1420"` tanımlı olduğu için `cargo build --release -p damla-app -p damla-bridge` komutu `tauri/custom-protocol` olmadan derlendiğinde `tauri-codegen` boş `EmbeddedAssets::default()` gömer ve `Manager::get_app_url()` üretim ikilisinde dahi `http://localhost:1420` adresine bağlanmaya çalışarak Windows `Damla-Setup.exe` kurulumunda boş/hata ekranı üretir.
- **Düzeltme:** `.github/workflows/release.yml` içindeki Windows derleme adımı `cargo build --release -p damla-app --features tauri/custom-protocol` ve `cargo build --release -p damla-bridge` şeklinde ayrıldı; `cargo check -p damla-app --features tauri/custom-protocol` ile doğrulandı.

### F-B2-02 (**P1 — DÜZELTİLDİ**, Inno Setup Kayıt Defteri GUID Hatası): `installer/damla.iss` `AppId` Çift Kapanış Süslü Parantezi (`}}`) İçeriyordu
- **Konum:** `installer/damla.iss:26`
- **Kanıt:** Inno Setup sabit kaçış kuralında yalnızca açılış `{` karakteri `{{` ile kaçırılır; kapanış `}` kaçırılmaz. `AppId={{8E9A3F64-7B41-4A1E-9C35-3F6D2A7D5C18}}` yazımı Windows Kayıt Defteri Uninstall anahtarına fazladan kapanış parantezli bozuk `{8E9A3F64-7B41-4A1E-9C35-3F6D2A7D5C18}}_is1` kimliği yazıyordu.
- **Düzeltme:** `AppId={{8E9A3F64-7B41-4A1E-9C35-3F6D2A7D5C18}` olarak düzeltildi.

### F-B2-03 (**P1 — DÜZELTİLDİ**, Linux CI AppImage Paketleme Kırılma Riski): `tauri build` Aşamasında `APPIMAGE_EXTRACT_AND_RUN=1` Eksikti
- **Konum:** `.github/workflows/release.yml:14-15` ve `scripts/build-linux-release.sh:32`
- **Kanıt:** `tauri build --bundles appimage,deb` sırasında `linuxdeploy` kendi AppImage ikilisini çalıştırır; FUSE desteği kısıtlı GitHub Actions `ubuntu-22.04` çalıştırıcılarında `APPIMAGE_EXTRACT_AND_RUN=1` olmadan `linuxdeploy` başarısız olur (`scripts/build-linux-release.sh:69` çıkarma adımında zaten kullanıyordu ancak `tauri build` adımında eksikti).
- **Düzeltme:** Hem `.github/workflows/release.yml` (`build-linux.env`) hem `scripts/build-linux-release.sh:32` içine `APPIMAGE_EXTRACT_AND_RUN=1` eklendi.

### F-B2-04 (**P1 — DÜZELTİLDİ**, Biçimlendirme Kapısı): `crates/damla-app/src/ipc.rs` `rustfmt` Kontrolünden Geçmiyordu
- **Konum:** `crates/damla-app/src/ipc.rs:440-454`
- **Kanıt:** `cargo fmt --all -- --check` komutu `register_browser_extension` fonksiyonundaki 2 satır kırılımı nedeniyle çıkış kodu `1` ile başarısız oldu.
- **Düzeltme:** `cargo fmt --all` çalıştırılarak `crates/damla-app/src/ipc.rs` biçimlendirildi.

---

## 4. Düzeltme Sonrası Zorunlu Doğrulama Kapısı Çıktıları (`PASS`)

- `cargo fmt --all -- --check` → **PASS** *(0 fark)*
- `cargo test --workspace` → **PASS** *(111 passed, 0 failed, 11 ignored — canlı ağ E2E; sidecar `crates/damla-app/bin` yokken)*
  - `damla-app` birim testleri (`src/lib.rs`): **60 passed, 0 failed, 1 ignored**
  - `damla-app` entegrasyon (`bridge_inbox_integration`): **3 passed, 0 failed**
  - `damla-app` entegrasyon (`orchestrator_integration`): **12 passed, 0 failed**
  - `damla-app` canlı E2E (`e2e_live`): **0 failed, 10 ignored**
  - `damla-bridge` entegrasyon (`bridge_tests`): **12 passed, 0 failed** *(AppImage kalıcı kopyalama testi dahil)*
  - `damla-shared` birim testleri (`src/lib.rs`): **24 passed, 0 failed**
- `cargo clippy --workspace --all-targets -- -D warnings` → **PASS** *(0 hata, 0 uyarı)*
- `cargo check -p damla-app --features tauri/custom-protocol` → **PASS** *(0 hata, 0 uyarı)*
- `cd ui && npx tsc --noEmit && npm run build` → **PASS** *(0 hata, 0 uyarı)*
- `node --test scripts/test-extension.mjs` → **PASS** *(7 passed, 0 failed)*
- `bash scripts/package-extension.sh dist/damla-extension.zip` → **PASS** *(14 dosya, `manifest.json` doğrudan kökte)*
- `bash -n scripts/build-linux-release.sh && bash -n scripts/package-extension.sh` ve YAML doğrulaması (`.github/workflows/ci.yml`, `.github/workflows/release.yml`) → **PASS**

---

**Nihai Karar:** **PASS** — Faz B2 ve tüm proje `feat(B2)` commit'i için onaylandı (etiket atmadan önce GitHub CI `windows-latest` koşusu beklenmelidir).
