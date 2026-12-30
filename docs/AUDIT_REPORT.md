# Damla — `v1.0.0` Yayın Öncesi Bütünleşik Sistem Denetim Raporu (`AUDIT_REPORT.md`)

**Denetim Tarihi:** 30 Aralık 2026  
**Kapsam:** GitHub yayını ve `v1.0.0` sürümü öncesi uçtan uca bütünleşme (A–G) denetimi (`crates/damla-shared`, `crates/damla-app`, `crates/damla-bridge`, `ui/`, `extension/`, `installer/`, `scripts/`, `.github/workflows/`, `docs/`)  
**Referans Belgeler:** `AGENTS.md`, `docs/SPEC.md`, `docs/PHASES.md`, `docs/AUDIT_CHECKLIST.md`, `docs/VERIFIED_FLAGS.md`  
**İlk Bütünleşik Denetim Sonucu:** **DÜZELTME GEREKLİ** *(1× P0, 3× P1 gerçek hata tespit edildi)*  
**Düzeltme Sonrası Nihai Sonuç:** **PASS — GitHub yayınına ve `v1.0.0` etiketine hazır**

---

## 1. 7 Kritik Bütünleşme Ek Yeri (A–G) Denetim Matrisi

| Ek Yeri | Kapsam | Durum | Somut Satır ve Test Kanıtı |
|---|---|---|---|
| **A. İkili Adı & Yol Eşleşmesi** | `Cargo.toml`, `tauri.conf.json`, `tauri.release.conf.json`, `installer/damla.iss`, `scripts/*`, `.github/workflows/{ci,release}.yml` | **PASS** *(F-PRE-02 düzeltildi)* | `damla-app` (`crates/damla-app/Cargo.toml:12`) ve `damla-bridge` (`crates/damla-bridge/Cargo.toml:12`) ikili adları tüm paketleme dosyalarıyla birebir tutuyor: `installer/damla.iss:57-58` `..\target\release\damla-app.exe` → `{app}\Damla.exe` ve `damla-bridge.exe` → `{app}\damla-bridge.exe` (kaldırmada `[UninstallRun]` `damla-bridge.exe --unregister` ve `[UninstallDelete]` `{localappdata}\Damla\app_binary_path.txt`); `scripts/build-linux-release.sh:8,24,39-40,51,75` sidecar'ı `bin/damla-bridge-x86_64-unknown-linux-gnu` olarak koyup `.deb`/`.AppImage` içinde `/damla-bridge` varlığını ve 4 harici araç yasağını doğruluyor. `tauri.conf.json:7-10` `beforeBuildCommand`/`beforeDevCommand` (`npm --prefix ../ui ...`) Tauri CLI'nın `crates/` çalışma dizini (`BEFORE_BUILD_CWD=.../crates`) ile deneysel doğrulandı; `frontendDist` (`../../ui/dist`) doğru. `crates/damla-app/icons/*.png` (`32`, `64`, `128`, `128@2x`, `1024`, Store/Square, `.ico`) ve `extension/icons/icon-{16,32,48,128}.png` tamamı `#2563EB` + beyaz damla olarak doğrulandı. |
| **B. Eklenti ↔ Köprü ↔ Uygulama Protokolü** | `extension/` ↔ `crates/damla-bridge` ↔ `crates/damla-shared` ↔ `crates/damla-app` | **PASS** *(F-PRE-03 düzeltildi)* | `NATIVE_HOST_NAME = "com.damla.bridge"` (`extension/background.js:15` ↔ `crates/damla-shared/src/bridge.rs:13` ↔ `crates/damla-bridge/src/registry.rs:15,29-42`). `sendNativeMessage` istekleri (`{type:"ping"}`, `{type:"enqueue", url, page_url, title, format, quality, headers, base_url?, inline_manifest?}`) ve yanıtları (`pong`, `queued` + `inbox_id`, `error` + `message`) `BridgeRequest`/`BridgeResponse` serileştirmesiyle birebir örtüşüyor. `damla-bridge` → `resolve_default_db_path()` → `bridge_inbox` → `spawn_detached_wakeup` (`--bridge-wakeup`) → `damla-app` (`tauri_plugin_single_instance` + `setup()` + `ensure_tools_ready` sonrası `BridgeInboxConsumer::drain_pending`) uçtan uca tutarlı. |
| **C. Frontend ↔ Backend IPC & İzinler** | `ui/src/{api,types,App,components/*}` ↔ `crates/damla-app/src/{lib,ipc}.rs` & `capabilities/default.json` | **PASS** | 17/17 Tauri komutu (`get_bootstrap_status`, `ensure_tools_ready`, `check_tool_updates`, `list_downloads`, `enqueue_download`, `pause_download`, `resume_download`, `cancel_download`, `retry_download`, `remove_download`, `open_downloaded_file`, `reveal_downloaded_file`, `get_settings`, `save_settings`, `get_open_source_licenses`, `get_browser_extension_status`, `register_browser_extension`) ad, camelCase/snake_case parametre (`jobId`↔`job_id`, `extensionId`↔`extension_id`) ve DTO/enum şemalarıyla birebir eşleşiyor. 4/4 olay adı (`bootstrap-status`, `download-progress`, `download-status`, `downloads-refresh`) eşleşiyor. `capabilities/default.json` en az yetkili (`core:default`, `clipboard-manager:allow-read-text`, `dialog:allow-open`, `https://*` kapsamlı `opener:allow-open-url`); Rust `app.opener().open_path()`/`reveal_item_in_dir()` çağrıları webview izni gerektirmeden doğrudan çalışıyor (`tauri-plugin-opener 2.7.3` kaynak kodundan doğrulandı). |
| **D. Çapraz Platform (`#[cfg(windows)]` & `#[cfg(unix)]`)** | Tüm 3 crate üretim + test kodları, Win32 FFI, `winreg`, dosya yolları | **PASS** | `winreg 0.56.0` (`HKCU`, `create_subkey`, `delete_subkey`, `open_subkey`, `get_value`, `set_value`), `windows-sys 0.101.0` (`HANDLE = *mut c_void`, `CreateJobObjectW`, `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, `JOBOBJECT_EXTENDED_LIMIT_INFORMATION`, `SetInformationJobObject`, `AssignProcessToJobObject`, `TerminateJobObject`, `CloseHandle`, `CREATE_NO_WINDOW`) ve `tokio 1.55.1` (`Child::raw_handle`) imzaları doğrudan yerel Cargo kayıt kaynak kodundan doğrulandı; Windows FFI kalıpları `clippy-driver --edition 2024 -D warnings` (`0.1.101`) ile 0 uyarıyla geçti. `Path::eq` bileşen bazlı karşılaştırmaları ve `#[cfg(unix)]` test kapıları (`platform_process.rs`, `tools/mod.rs`, `bridge_tests.rs`, `bridge_inbox_integration.rs`, `orchestrator_integration.rs`, `e2e_live.rs`) `windows-latest` derlemesinde temiz. |
| **E. Temizlik, Gizlilik, Jargon & Anti-AI-Slop** | Tüm izlenen dosyalar, `ui/src/`, `extension/`, `docs/` | **PASS** *(F-PRE-04 düzeltildi)* | Kişisel ev dizini kalıntısı (`docs/E2E_VERIFICATION.md`) temizlendi (`git grep` kişisel kullanıcı adı taraması → **0 eşleşme**). `Vela` kalıntısı → **0 eşleşme**. Gizli anahtar/token → **0 eşleşme**. `ui/src/` ve `extension/` Anti-AI-Slop taraması → **0 eşleşme**. `ui/src/` ve `extension/popup.*` 15 yasaklı teknik jargon taraması → **0 eşleşme**. `PR_SET_PDEATHSIG` → **0 eşleşme**. Üretim kodunda `--cookies-from-browser`, `yt-dlp -U`/`--update` → **0 eşleşme**. `#![forbid(unsafe_code)]` yalnızca `platform_process.rs` hariç her yerde etkin. |
| **F. CI & Release İş Akışları** | `.github/workflows/ci.yml` ve `.github/workflows/release.yml` | **PASS** *(F-PRE-01 & F-PRE-02 düzeltildi)* | `ci.yml` Linux (`ubuntu-22.04`) apt bağımlılıkları (`libwebkit2gtk-4.1-dev`, `libayatana-appindicator3-dev`, `librsvg2-dev`, `patchelf`, `libgtk-3-dev` → geçişli `libdbus-1-dev`, `libssl-dev`, `pkg-config`) tam; `release.yml` `permissions: contents: write`, `NO_STRIP: "true"`, `APPIMAGE_EXTRACT_AND_RUN: "1"`, Windows `--features tauri/custom-protocol`, Linux `APP_VERSION` etiket eşlemesi ve `publish-release` içinde `GH_REPO: ${{ github.repository }}` doğrulandı. |
| **G. Otomatik Doğrulama Kapıları** | `fmt`, `test`, `clippy`, `custom-protocol`, `tsc` + `vite build`, `node --test` | **PASS** *(F-PRE-03 sonrası 6/6 yeşil)* | Tüm kapılar sıfır hata ve sıfır uyarıyla geçti; düzeltilen köprü testi 20/20 ardışık stres koşusundan geçti. |

---

## 2. Tespit Edilen Gerçek `P0`/`P1` Hatalar ve Uygulanan Kök Neden Düzeltmeleri

### F-PRE-01 (**P0 — DÜZELTİLDİ**, Kırık GitHub Release Yayını): `release.yml` `publish-release` İşi Depo Bağlamı Olmadan `gh release` Çalıştırıyordu
- **Konum:** `.github/workflows/release.yml:171-199`
- **Kanıt:** `publish-release` işi `actions/checkout@v4` çalıştırmadan temiz bir `ubuntu-22.04` çalıştırıcısında `gh release view "$TAG_NAME"` ve `gh release create "$TAG_NAME" ...` komutlarını çağırıyor ve ortamda `GH_REPO` veya komutta `--repo` belirtmiyordu. GitHub CLI (`gh`) `GITHUB_REPOSITORY` değişkenini otomatik okumadığı için `.git` dizini olmayan çalıştırıcıda `fatal: not a git repository (or any of the parent directories): .git` hatasıyla her `v*` etiket yayını kesin olarak başarısız olurdu.
- **Düzeltme:** `Create or update GitHub Release` adımının `env:` bloğuna `GH_REPO: ${{ github.repository }}` eklendi (+1 satır).

### F-PRE-02 (**P1 — DÜZELTİLDİ**, Linux ↔ Windows Sürüm Etiketi Uyumsuzluğu): `build-linux` Etiket Sürümünü Paketlere Yansıtmıyordu
- **Konum:** `.github/workflows/release.yml:57-58` ve `scripts/build-linux-release.sh:29-33`
- **Kanıt:** `v1.0.0` etiketi itildiğinde `build-windows` (`release.yml:107-127`) `GITHUB_REF_NAME` üzerinden `/DAppVersion=1.0.0` geçirirken, `build-linux` yalnızca `tauri.conf.json:4` içindeki sabit `"0.1.0"` sürümüyle `Damla_0.1.0_amd64.AppImage` ve `Damla_0.1.0_amd64.deb` üretiyordu.
- **Düzeltme:** `scripts/build-linux-release.sh` içine isteğe bağlı, SemVer doğrulamalı `APP_VERSION` ortam değişkeni desteği (`--config "{\"version\":\"$RAW_VERSION\"}"`) eklendi ve `release.yml` `build-linux` adımına `APP_VERSION: ${{ github.ref_name }}` verildi (`@tauri-apps/cli 2.13.1` çoklu `--config` birleştirmesiyle doğrulandı).

### F-PRE-03 (**P1 — DÜZELTİLDİ**, Gerçek Flaky Test Hatası): `damla-bridge` Wakeup Entegrasyon Testinde Dosya Yazma Yarış Koşulu (TOCTOU)
- **Konum:** `crates/damla-bridge/tests/bridge_tests.rs:774-783`
- **Kanıt:** Bu denetimde `cargo test --workspace` doğrudan çalıştırıldığında `binary_cli_register_status_unregister_and_wakeup_launch_work_end_to_end` testi 827. satırda gerçek hata verdi (`assertion left == right failed: left: "", right: "--bridge-wakeup"`). Sahte kabuk betiği `printf '%s' "$*" > "$wakeup_marker"` ile önce 0 baytlık dosyayı oluşturuyor, bekleme döngüsü `wakeup_marker.exists()` gördüğü anda içerik yazılmadan boş dosya okuyordu.
- **Düzeltme:** Sahte kabuk betiği önce `.tmp` dosyasına yazıp atomik `mv` ile hedefe taşıyacak şekilde güncellendi; 20/20 ardışık stres testinde %100 geçti.

### F-PRE-04 (**P1 — DÜZELTİLDİ**, Kişisel Ev Dizini Gizlilik Sızıntısı): `docs/E2E_VERIFICATION.md` İçinde Sabitlenmiş Kişisel Kullanıcı Yolu
- **Konum:** `docs/E2E_VERIFICATION.md:66, 72, 163, 164, 171`
- **Kanıt:** `git grep` taramasında 5 satırda kişisel yerel kullanıcı ev dizini yolunun (`~/.local/share/damla/...` yerine mutlak `/home/<kullanıcı>/...`) izlenen belgede kaldığı tespit edildi.
- **Düzeltme:** 5 satırın tamamı `~/.local/share/damla/...` biçiminde anonimleştirildi; tekrar taramada 0 eşleşme doğrulandı.

---

## 3. Düzeltme Sonrası Zorunlu Doğrulama Kapısı Çıktıları (`PASS`)

- `cargo fmt --all -- --check` → **PASS** *(0 fark)*
- `cargo test --workspace` → **PASS** *(111 passed, 0 failed, 11 ignored — canlı ağ E2E)*
  - `damla-app` birim testleri: **60 passed, 0 failed, 1 ignored**
  - `damla-app` `bridge_inbox_integration`: **3 passed, 0 failed**
  - `damla-app` `orchestrator_integration`: **12 passed, 0 failed**
  - `damla-app` `e2e_live`: **0 failed, 10 ignored**
  - `damla-bridge` `bridge_tests`: **12 passed, 0 failed** *(+ 20/20 stres testi PASS)*
  - `damla-shared` birim testleri: **24 passed, 0 failed**
- `cargo clippy --workspace --all-targets -- -D warnings` → **PASS** *(0 hata, 0 uyarı)*
- `cargo check -p damla-app --features tauri/custom-protocol` → **PASS** *(0 hata, 0 uyarı)*
- `cd ui && npx tsc --noEmit && npm run build` → **PASS** *(0 hata, 0 uyarı)*
- `node --test scripts/test-extension.mjs` → **PASS** *(7 passed, 0 failed)*
- `bash scripts/package-extension.sh dist/damla-extension.zip` → **PASS** *(14 dosya, `manifest.json` doğrudan kökte)*
- `bash -n scripts/build-linux-release.sh && bash -n scripts/package-extension.sh` ve YAML şema doğrulaması (`.github/workflows/ci.yml`, `.github/workflows/release.yml`) → **PASS**

---

## 4. Yayın Öncesi Kısa Bilgi Notları (P2 — Koda Dokunulmadı)

- `v1.0.0` etiketini kesmeden önce isteğe bağlı bir sürüm hazırlık commit'iyle `Cargo.toml`, `crates/damla-app/tauri.conf.json`, `ui/package.json`, `extension/manifest.json` ve `crates/damla-app/src/tools/mod.rs` (`USER_AGENT`) içindeki `"0.1.0"` sürüm dizgelerinin `"1.0.0"` yapılması önerilir (etiket atıldığında Linux ve Windows kurulum paketleri zaten etiket sürümünü otomatik alır; `extension/manifest.json` ve `damla-bridge --version` bu commit ile `1.0.0` olur).
- `.github/workflows/ci.yml` `rustfmt` bileşenini kuruyor ancak `cargo fmt --all -- --check` adımını çalıştırmıyor; ileride CI'a tek satır olarak eklenebilir.
