# Damla — Çekirdek (`v0.1-core`) Final Denetim Raporu (`AUDIT_REPORT.md`)

**Denetim Tarihi:** 30 Aralık 2026  
**Kapsam:** Faz B1'e geçiş öncesi tüm `v0.1-core` çekirdeği (`crates/damla-shared`, `crates/damla-app`, `ui/`), Faz A4'te yapılan 6 düzeltme (`stream_runner.rs`, `route1_nm3u8dl.rs`, `route2_ytdlp.rs`, `parser.rs`, `error.rs`, `bootstrap.rs`, `tauri.conf.json`) ve Windows (`#[cfg(windows)]`) uyumluluğu  
**Referans Belgeler:** `AGENTS.md`, `docs/SPEC.md`, `docs/PHASES.md`, `docs/E2E_VERIFICATION.md`, `docs/AUDIT_CHECKLIST.md`, `docs/VERIFIED_FLAGS.md`  
**İlk Denetim Durumu:** **DÜZELTME GEREKLİ** *(0× P0, 2× P1 Windows platform/test uyumsuzluğu; 6 Faz A4 düzeltmesinin tamamı temiz)*  
**Düzeltme Sonrası Nihai Sonuç:** **PASS**

---

## 1. Faz A4'te Yapılan 6 Düzeltmenin Satır Satır Denetimi

| # | Dosya | Denetim Sonucu | Linux + Windows Teknik Değerlendirme |
|---|---|---|---|
| 1 | `crates/damla-app/src/engine/route1_nm3u8dl.rs` | **TEMİZ** | `NM3U8DL_CONSOLE_ENV` (`TERM=xterm-256color`, `LINES=40`, `COLUMNS=160`) hem meta keşif hem indirme çağrılarında `StreamCommandSpec.env` ile aktarılıyor. Windows'ta `CREATE_NO_WINDOW` + borulanmış stdout altında `Spectre.Console` boyut fallback'i güvenli; `--no-ansi-color` + `strip_ansi_codes` olası kaçış dizilerini temizliyor. |
| 2 | `crates/damla-app/src/engine/stream_runner.rs` | **TEMİZ** | `StreamFraming::LineOrConsoleFrames`, `decode_utf8_streaming` (bölünmüş çok-baytlı UTF-8 karakterlerini korur), `extract_complete_console_frames` (`\r\n`, `\n`, `\r`, zaman damgası ve `Vid`/`Aud`/`Sub` sınırları) ve `CONSOLE_FRAME_IDLE_FLUSH` (150 ms) satır satır incelendi. Tokio `1.55.1` Windows `ChildStdout` (`Blocking<ArcFile>`) iptal-güvenli (`State::Busy` korunur); `MAX_LINE_BYTES` (64 KiB) bellek sınırı ve `append_tail` UTF-8 sınır koruması paniksiz. |
| 3 | `crates/damla-shared/src/parser.rs` | **TEMİZ** | `normalize_nm3u8dl_progress_line` tüm dilimlemelerde `is_char_boundary` ve ASCII uzunluk garantisiyle paniksiz çalışıyor; `is_merging_status_line` başlangıç bilgi uyarısını (`automatically enabled` / `muxafterdone is detected`) dışlayıp gerçek `Binary merging...` / `Muxing to ` aşamalarını yakalıyor. |
| 4 | `crates/damla-shared/src/error.rs` | **TEMİZ** | Belirli `UnsupportedSource` (`http error 404`, `404 not found`, `410 gone` vb.) kontrolleri genel `unable to download webpage` ağ yedeğinden önce geliyor; DNS / `connection refused` / `timed out` yine `NetworkDisconnected` olarak kalıyor. `mask_inline_sensitive_headers` yalnızca bayt-uzunluğu koruyan `to_ascii_lowercase()` kullandığı için UTF-8 indeks paniği yok. |
| 5 | `crates/damla-app/tauri.conf.json` | **TEMİZ** | `beforeDevCommand: "npm --prefix ../ui run dev"`, `beforeBuildCommand: "npm --prefix ../ui run build"` (`crates/` çalışma dizininden `../ui` → `ui/` doğrulandı, Windows `cmd.exe` + Node `npm` için taşınabilir) ve `frontendDist: "../../ui/dist"` (`crates/damla-app/` göreli yolu) doğru. |
| 6 | `crates/damla-app/src/bootstrap.rs` | **TEMİZ** | `spawn_daily_update_once` mevcut Tokio bağlamında `Handle::try_current()`, senkron Tauri `setup()` iş parçacığında `tauri::async_runtime::spawn` kullanıyor; `spawn_daily_update_once_works_outside_tokio_reactor` testiyle kilitli. |

---

## 2. Çekirdek ve Windows (`#[cfg(windows)]`) Sözleşme Kontrol Matrisi

| Denetim Alanı | Durum | Kanıt |
|---|---|---|
| **Bellek Güvenliği (`#![forbid(unsafe_code)]`)** | **PASS** | Tüm workspace modüllerinde `#![forbid(unsafe_code)]` etkin (`lib.rs` `#![deny(unsafe_code)]` + `#[forbid(unsafe_code)] pub fn run()`); `unsafe` yalnızca `crates/damla-app/src/platform_process.rs` içinde. |
| **Linux & Windows Süreç İzolasyonu (`platform_process.rs`)** | **PASS** | `PR_SET_PDEATHSIG` 0 eşleşme. Linux `process_group(0)` + `killpg(SIGTERM → 2s → SIGKILL)`. Windows `CREATE_NO_WINDOW` + `CreateJobObjectW` / `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` / `SetInformationJobObject` / `AssignProcessToJobObject` / `TerminateJobObject` / `CloseHandle` çağrıları gerçek `windows-sys v0.101.0` kaynak imzaları ve `tokio v1.55.1` `Child::raw_handle()` ile birebir doğrulandı. Her iki platformda `stdin(Stdio::null())` zorunlu. |
| **Bloklamayan SQLite (`damla-shared/src/db.rs`)** | **PASS** | `WAL` modu, `foreign_keys = ON`, `busy_timeout = 5000 ms`, tüm DB erişimleri `tokio::task::spawn_blocking` içinde. Başlangıç kurtarması aktif işleri `Paused` yapar ve `work_dir` korur. |
| **Yönetilen 4 Araç & Güvenlik (`tools/`)** | **PASS** | SHA-256 doğrulama, `.tmp` silme, özyinelemeli + path-traversal korumalı arşiv çıkarma, `.tmp → rename` (Windows hata kodları `5 | 32 | 33` retry), `.bak` rollback, `yt-dlp -U` ve `--cookies-from-browser` 0 kullanım. |
| **Kuyruk, Yönlendirme ve Çıkış Garantileri (`engine/`)** | **PASS** | Max 2 eşzamanlı iş, `>= 200 MB` disk kontrolü, `final_path.txt` ön temizliği, 403/WAF `--impersonate chrome`, `-c copy → libx264+aac`, zorunlu `ffprobe`, `create_new(true)` + çapraz disk (`EXDEV` / Windows `17`) kopya+rename, kapanışta fallback ve `Failed` önleme. |
| **Anti-AI-Slop & Sıfır Jargon (`ui/src/`, `ui/index.html`)** | **PASS** | Yasaklı AI-Slop CSS desenleri: **0 eşleşme**. Yasaklı 15 teknik jargon terimi: **0 eşleşme**. `setInterval`/`setTimeout`: **0 eşleşme** (Wayland-güvenli `focus`/`visibilitychange` pano). `--damla-accent` yalnızca `İndir` düğmesi ve `3px` ilerleme çubuğunda. Açık/koyu hex paleti `SPEC.md` §6.1 ile birebir aynı. |
| **Windows `cargo test --workspace` & `clippy` Uyumluluğu** | **PASS** *(F-01 ve F-02 düzeltildi)* | Tüm `#[cfg(unix)]`/`#[cfg(windows)]` dalları, test yardımcıları, importlar ve `is_absolute()`/`#!/bin/sh` kullanımları doğrulandı. |

---

## 3. Tespit Edilen Gerçek Hatalar ve Uygulanan Minimal Düzeltmeler

### F-01 (**P1 — DÜZELTİLDİ**, Windows Platform Uyumsuzluğu): `AppPaths::resolve_for_unix` Windows'ta POSIX Mutlak Yolları Reddediyordu
- **Konum:** `crates/damla-app/src/paths.rs:60-66` ve `crates/damla-app/src/paths.rs:186-205`
- **Kanıt:** `resolve_for_unix` içinde `xdg.is_absolute()` kullanılıyordu. Windows'ta Rust `Path::new("/custom/xdg").is_absolute()` sürücü/UNC öneki olmadığı için daima `false` döndürür; koşulsuz çalışan `unix_paths_prefer_xdg_data_home` testi Windows'ta `/custom/xdg` yerine `/home/alice/.local/share/damla` alıp kesin olarak kırılırdı.
- **Kök Neden Düzeltmesi (`+20 / -1` satır):** `is_unix_absolute(path)` yardımcısı (`#[cfg(unix)]` `path.is_absolute()`, `#[cfg(not(unix))]` `path.to_string_lossy().starts_with('/')`) eklendi, `resolve_for_unix` buna bağlandı ve `unix_absolute_check_matches_posix_rules_cross_platform` birim testi eklendi.

### F-02 (**P1 — DÜZELTİLDİ**, Windows Platform Uyumsuzluğu): `tools/mod.rs` İçindeki 2 Birim Testi Windows'ta `#!/bin/sh` Çalıştırmaya Çalışıp Kırılıyordu
- **Konum:** `crates/damla-app/src/tools/mod.rs:1054` ve `crates/damla-app/src/tools/mod.rs:1221`
- **Kanıt:** `full_mock_install_for_all_four_tools_and_daily_yt_dlp_update_guard` ve `yt_dlp_updater_rejects_broken_binary_without_clobbering_working_install` testleri `#[cfg(unix)]` kısıtı olmadan sahte `yt-dlp` olarak POSIX `#!/bin/sh` betiği yazıp `Command::new(...).arg("--version")` ile çalıştırıyordu; Windows'ta `CreateProcessW` OS error `193` (`ERROR_BAD_EXE_FORMAT`) döndürerek her iki testi kırar.
- **Kök Neden Düzeltmesi (`+69 / -0` satır, `0` üretim satırı değişikliği):** Yalnızca `#!/bin/sh` çalıştıran bu iki test ve bunlara özgü tar test yardımcıları/importları (`flate2`, `tar`, `xz2`, `build_tar_*`) `#[cfg(unix)]` ile işaretlendi (Windows'ta `clippy -D warnings` uyarısı üretmemesi için); ayrıca hem Linux hem Windows'ta çalışan `yt_dlp_windows_update_guard_and_sha256_match_work_cross_platform` birim testi eklendi.

---

## 4. Nihai Doğrulama Kapısı Çıktıları (`PASS`)

- `cargo fmt --all -- --check` → **0 fark**
- `cargo test --workspace` → **85 passed, 0 failed** *(11 ignored: canlı ağ E2E testleri)*
  - `damla-app` birim testleri: **56 passed, 0 failed, 1 ignored**
  - `damla-app` entegrasyon testleri (`orchestrator_integration`): **12 passed, 0 failed**
  - `damla-app` canlı E2E paketi (`e2e_live`): **0 failed, 10 ignored** *(Faz A4'te 10/10 PASS doğrulanmış, bkz. `docs/E2E_VERIFICATION.md`)*
  - `damla-shared` birim testleri: **17 passed, 0 failed**
- `cargo clippy --workspace --all-targets -- -D warnings` → **0 hata, 0 uyarı**
- `cd ui && npx tsc --noEmit && npm run build` → **0 hata, 0 uyarı**
- `ui/src` & `ui/index.html` AI-Slop, 15 Yasaklı Teknik Jargon ve `setInterval`/`setTimeout` taramaları → **0 eşleşme**

---

## 5. Kısa Bilgi Notu (Koda Dokunulmayan `P2` Gözlem)
- `crates/damla-app/src/engine/fs_output.rs:88-91`: `sanitize_filename_stem` Windows ayrılmış cihaz adlarını (`CON`, `NUL`, `AUX`, `PRN`, `COM1..9`, `LPT1..9`) tam eşleşmede `_` ile önekliyor; ileride `CON.2026` gibi ilk noktadan öncesi ayrılmış ad olan nadir başlıklar için ilk `.` öncesi parça da kontrol edilebilir (koda dokunulmadı).

**Nihai Karar:** **PASS** — `v0.1-core` commit, tag ve Faz B1'e geçiş için onaylandı.
