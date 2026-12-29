# Damla — Faz A1 Baş Denetçi Raporu (`AUDIT_REPORT.md`)

**Tarih:** 2026-12-29  
**Kapsam:** Faz A1 — Çapraz Platform Workspace İskeleti, Süreç İzolasyonu, SQLite Katmanı ve 4 Yönetilen Araç Yöneticisi  
**Referans Belgeler:** `AGENTS.md`, `docs/SPEC.md`, `docs/PHASES.md`, `docs/AUDIT_CHECKLIST.md`, `docs/VERIFIED_FLAGS.md`

---

## Nihai Denetim Kararı: **PASS**

- **İlk Denetim Turu:** `FAIL` (1 adet P0, 5 adet P1, 4 adet P2 bulgu tespit edildi)
- **Düzeltme ve Yeniden Doğrulama Turu:** **PASS** (Tüm P0, P1 ve P2 bulgular kapatıldı; tüm test, clippy, rustfmt, TypeScript ve Vite kapıları sıfır hata / sıfır uyarıyla geçti)

---

## 1. Evrensel Faz Kapısı (Nihai Doğrulama)

| Komut | Sonuç | Ayrıntı |
|---|---|---|
| `cargo test --workspace` | **PASS** | `damla-app`: 34 passed, 0 failed, 1 ignored (`0.47s`); `damla-shared`: 3 passed, 0 failed (`0.00s`) — toplam **37 passed, 0 failed** |
| `cargo clippy --workspace --all-targets -- -D warnings` | **PASS** | 0 hata, 0 uyarı (hem Linux hem `#[cfg(windows)]` dalları temizlendi) |
| `cargo fmt --all -- --check` | **PASS** | 0 biçim farkı |
| `cd ui && npx tsc --noEmit && npm run build` | **PASS** | `tsc --noEmit` ve `tsc -p tsconfig.node.json --noEmit` 0 hata; Vite v8.4.6 üretim derlemesi temiz (`dist/assets/index-*.js`, `.css`) |

---

## 2. Özel Denetim Kontrol Tablosu

| Kontrol | Nihai Durum | Doğrulama Kanıtı |
|---|---|---|
| `_tmp_scaffold` silinmiş ve `ui/` + `crates/{damla-shared,damla-app}` düzeni temiz mi? | **PASS** | `_tmp_scaffold` mevcut değil; workspace yalnızca `crates/damla-shared` ve `crates/damla-app` içeriyor; frontend yalnızca `ui/` altında; platforma özgü `crates/damla-app/gen/schemas/` `.gitignore`'a eklendi. |
| Tokio'dan `PR_SET_PDEATHSIG` yok mu? | **PASS** | `grep -rn PR_SET_PDEATHSIG crates/ ui/` → 0 eşleşme. Linux'ta `CommandExt::process_group(0)` + `killpg(SIGTERM → 2s → SIGKILL)`, Windows'ta Job Object (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) + `CREATE_NO_WINDOW`, her iki platformda `stdin(Stdio::null())`. |
| Deno PowerShell + Unix checksum unit testleri geçiyor mu? | **PASS** | Unix (`<64-hex>  <dosya>`, `*<dosya>`), Windows PowerShell `Get-FileHash` (`Algorithm`/`Hash`/`Path` + 80 sütun sarmalı `Path`), kısa/uzun/non-hex/yanlış algoritma reddi unit testleri geçti ve canlı upstream Deno `.sha256sum` çıktılarıyla doğrulandı. |
| `N_m3u8DL-RE` Linux `musl`/`arm64` elemesi doğru mu? | **PASS** | `linux-x64` + `.tar.gz` eşleşmesi `musl` (`linux-x64-musl`, `linux-musl-x64`), `arm64`, `aarch64`, `android` dışlıyor; Windows `win-x64` + `.zip` seçiyor; asset `digest` (`sha256:<64-hex>`) zorunlu; `asset.name` tek-parçalı dosya adı olarak doğrulanıp path traversal reddediliyor. Canlı GitHub Releases API yanıtıyla teyit edildi. |
| `docs/VERIFIED_FLAGS.md` gerçek çıktıya dayanıyor mu? | **PASS** | `~/.local/share/damla/bin/yt-dlp` (`2026.12.12`, SHA-256 `57fb976d662123be366065e364f0f4a8924007c2988c7b1ca3b309201333cc7a`) ve `~/.local/share/damla/bin/N_m3u8DL-RE` (`0.6.0+df70f0b3da0c630bd413bf617e758051f6b64757`, arşiv digest `2ebcd450594a08c0de0bcd502a80c5d3f89a702a0fa6604199527bb8d6eee4db`) üzerinde `--version`, `--help`, `--morehelp`, `--no-config` (`EXIT=1`) ve `--list-impersonate-targets` yeniden çalıştırılarak satır satır doğrulandı. |
| Bellek güvenliği (`forbid(unsafe_code)`) | **PASS** | `damla-shared`, `main.rs`, `db.rs`, `paths.rs`, `tools/*` tamamen `#![forbid(unsafe_code)]`; `lib.rs` `#![deny(unsafe_code)]` + `#[forbid(unsafe_code)]` on `run()`; `unsafe` yalnızca `platform_process.rs` ile sınırlı. |
| Bloklamayan SQLite + başlangıç kurtarması | **PASS** | `WAL`, `foreign_keys = ON`, `busy_timeout = 5s`, RAII migration transaction; tüm okumalar/yazmalar `tokio::task::spawn_blocking` içinde (`sqlite_operations_run_on_blocking_pool_not_worker_thread` geçti); açılışta aktif işler `work_dir` korunarak `Duraklatıldı` durumuna geçiyor. |
| Production kodunda gereksiz `unwrap()` / hata yutma yok mu? | **PASS** | Test dışı production kodunda `0` adet `.unwrap()`, `.expect()`, `panic!()`, `todo!()` veya `unimplemented!()`. Tüm hata yolları tipli hata dönüşü veya açık loglama ile işleniyor. |
| Anti-AI-Slop & Sıfır Jargon | **PASS** | `ui/src/` ve `damla-shared` içinde yasaklı 15 jargon terimi ve yasaklı CSS/Tailwind sınıfları için `0` eşleşme; açık/koyu hex paleti `SPEC.md` §6.1 ile birebir örtüşüyor. |

---

## 3. Tespit Edilen Bulgular ve Uygulanan Düzeltmeler

### P0 — Engelleyici (Çözüldü)

- **[P0-1] Windows `#[cfg(windows)]` dalında `clippy -D warnings` kırığı** (`crates/damla-app/src/platform_process.rs`)
  - **Kök Neden:** `Instant`, `POLL_INTERVAL` ve `ManagedChild::grace_period` yalnızca Unix'te kullanılıp Windows'ta `unused_imports`/`dead_code` uyarısı üretiyordu; Windows `spawn_with_grace` içindeki 3 katmanlı `if let` / `if` bloğu `clippy::collapsible_if` tetikliyordu.
  - **Çözüm:** Unix-özel import/sabit/alan `#[cfg(unix)]` altına alındı; Windows `spawn_with_grace` `let`-zinciri ile sadeleştirildi; `windows-sys 0.101.0` FFI imzaları crates.io kaynak arşiviyle çapraz doğrulandı.

### P1 — Yüksek (Tümü Çözüldü)

- **[P1-1] `ManagedChild::wait()` içinde Tokio worker thread bloklanması** (`crates/damla-app/src/platform_process.rs`)
  - **Çözüm:** `wait(&mut self)` için `terminate_async().await` kullanan `cleanup_after_direct_exit_async()` eklendi; yetim torun temizliği artık Tokio worker thread'ini bloklamıyor (`wait_cleans_up_orphan_grandchild_async` unit testi eklendi).
- **[P1-2] Linux `terminate_all_blocking_with_grace()` unreaped zombie nedeniyle 2 sn takılma** (`crates/damla-app/src/platform_process.rs`)
  - **Çözüm:** Linux'ta `process_group_has_live_non_zombie()` eklendi (`/proc/<pid>/stat` son `)` ayrıştırmasıyla `pgrp == pgid` canlı non-zombie denetimi). Normal `SIGTERM` ile ölen gruplar artık milisaniyeler içinde dönüyor (test süresi `2.01s → 0.47s`), `SIGTERM`'i yok sayan gruplar ise tam `grace_period` ardından `SIGKILL` ile sonlandırılıyor (`terminate_all_escalates_to_sigkill_for_sigterm_ignoring_group` ve `proc_stat_parser_handles_spaces_and_parentheses_in_comm` testleri eklendi).
- **[P1-3] Güvenilmeyen GitHub API `asset.name` path-traversal riski** (`crates/damla-app/src/tools/github.rs`)
  - **Çözüm:** `validate_single_asset_filename()` eklendi; `/`, `\`, `..`, `\0` veya çok bileşenli yollar `ToolError::UnsafeArchivePath` ile reddediliyor (`path_traversal_asset_name_is_rejected` unit testi eklendi).
- **[P1-4] Production `.expect()`, hata yutma ve async içinde bloklayıcı FS çağrıları** (`lib.rs`, `db.rs`, `platform_process.rs`, `tools/mod.rs`)
  - **Çözüm:**
    - `lib.rs`: `.expect(...)` kaldırılarak hata loglama + kontrollü `exit(1)` uygulandı; `wait_and_terminate_on_signal` ile çift-spawn ortadan kaldırıldı; `#[forbid(unsafe_code)]` doğrudan `run()` işlevine eklendi.
    - `db.rs`: `DbError::Json` ile `save_settings` hata yutması kaldırıldı; `load_settings` geçersiz satırlar için `tracing::warn!` eklendi; `u64_to_sqlite_i64` doygun dönüşümü ve RAII `conn.transaction()` migration'ı uygulandı.
    - `platform_process.rs`: Tutarlı `lock_active()` mutex kurtarma, `libc::pid_t::try_from`, `WindowsJobHandle::assign` kapalı handle hatası, `run_capture` içinde pipe okuma/join hata iletimi ve `wait` hatasında task abort eklendi.
    - `tools/mod.rs`: Async araç kurucularında bloklayıcı `std::fs` çağrıları `tokio::fs` (`create_dir_all`, `metadata`, `remove_file`) ile değiştirildi.
- **[P1-5] Platforma özgü `gen/schemas` ve `rustfmt` uyumsuzluğu** (`.gitignore`, Rust kaynakları)
  - **Çözüm:** `crates/damla-app/gen/schemas/` `.gitignore`'a eklendi; `cargo fmt --all` uygulanıp `cargo fmt --all -- --check` doğrulandı.

### P2 — Düşük / Sertleştirme (Tümü Çözüldü)

- **[P2-1]** `tools/checksum.rs`: PowerShell `Format-List` 80 sütun sarmalı `Path` devam satırı desteği ve unit testi eklendi.
- **[P2-2]** `paths.rs`: Göreli `$XDG_DATA_HOME` yolları XDG standardına uygun olarak yok sayılıp `~/.local/share/damla` yedeğine düşüyor (`unix_paths_ignore_relative_xdg_data_home` testi eklendi).
- **[P2-3]** `tools/github.rs`: `linux-musl-x64`, `linux-aarch64` ve path-traversal `asset.name` testleri eklendi.
- **[P2-4]** `crates/damla-app/tauri.conf.json`: Ana pencereye açıkça `"label": "main"` eklendi.

---

## 4. Sonuç

Faz A1 kabul kriterlerinin (`docs/PHASES.md`) ve ilgili denetim maddelerinin (`docs/AUDIT_CHECKLIST.md`) tamamı eksiksiz karşılanmış, tespit edilen tüm P0/P1/P2 bulgular giderilmiş ve evrensel doğrulama kapısı sıfır hata / sıfır uyarıyla geçmiştir. **Karar: PASS — Faz A1 commit için onaylandı.**
