# Damla — Faz A2 Denetim Raporu (`AUDIT_REPORT.md`)

**Denetim Tarihi:** 29 Aralık 2026  
**Kapsam:** Faz A2 — İnce İndirme Orkestratörü, Rota 1 (`N_m3u8DL-RE`), Rota 2 (`yt-dlp`), Sessiz Fallback, Ortak FFmpeg/FFprobe Çıkış Hattı ve Bloklamayan SQLite Katmanı  
**Referans Belgeler:** `AGENTS.md`, `docs/SPEC.md`, `docs/PHASES.md`, `docs/VERIFIED_FLAGS.md`, `docs/AUDIT_CHECKLIST.md`  
**İlk Salt-Okunur Denetim Sonucu:** **FAIL** *(1× P0, 5× P1, 2× P2 bulgu tespit edildi)*  
**Düzeltme Sonrası Nihai Sonuç:** **PASS**

---

## 1. Kritik Kontrol Matrisi (Sözleşme ve İkili Doğrulaması)

| Denetim Başlığı | Durum | Kanıt / Açıklama |
|---|---|---|
| Tüm SQLite çağrıları `tokio::task::spawn_blocking` içinde mi? | **PASS** | `crates/damla-shared/src/db.rs` içindeki tüm `Database` okuma/yazma metodları `run_blocking` (`tokio::task::spawn_blocking`) üzerinden çalışır; `crates/damla-app/src/db.rs` yalnızca re-export yapar. `sqlite_operations_run_on_blocking_pool_not_worker_thread` (`current_thread`) testi geçti. |
| `yt-dlp --ignore-config` + ön `final_path.txt` silme + `--print before_dl:META` | **PASS** | `crates/damla-app/src/engine/route2_ytdlp.rs`: `--ignore-config`, `--js-runtimes deno:<tam_yol>`, `--ffmpeg-location`, `--continue`, `--newline`, `--progress`, `--no-simulate`, `--no-playlist`, `--windows-filenames`, `--no-overwrites`, `--progress-delta 0.2`, `--print before_dl:META|...`, `--progress-template download:PROG|...`, `--print-to-file after_move:filepath <work_dir>/final_path.txt`, `-o <work_dir>/out/media.%(ext)s` eksiksiz. `remove_stale_final_path_file` her deneme (ilk deneme + `--impersonate chrome` denemesi) öncesinde çağrılır. Gerçek `yt-dlp 2026.12.12` ikilisiyle canlı yerel HTTP sunucusunda doğrulandı (`META|...`, `PROG|...`, `final_path.txt` üretildi). `-U`/`--update` ve `--cookies-from-browser` sıfır kullanım. |
| `N_m3u8DL-RE` `--no-config` durumu (`VERIFIED_FLAGS.md`) | **PASS (İstisna Doğrulandı)** | Gerçek kurulu `N_m3u8DL-RE v0.6.0-beta (20260628)` ikilisiyle canlı test edildi: `--no-config` bayrağı bu sürümde **mevcut değil** (`EXIT=1: Unrecognized command or argument '--no-config'`, `--help \| grep -i config` boş). `AGENTS.md` Kural 2 ("CLI bayrağı tahmin etme; gerçek ikiliyi `--help` ile doğrula") ve `docs/VERIFIED_FLAGS.md` §1 gereği gönderilmemesi doğrudur; birim ve gerçek ikili testleriyle kilitlenmiştir. |
| `N_m3u8DL-RE` `--drop-subtitle all` + çözünürlük + muxed MP3 kontrolü | **PASS** | Altyazı kapalıyken (`SubtitleMode::Off`) ve MP3 modunda `--drop-subtitle all` eklenir; `AutoTrEn` modunda `-ss lang="tr|en":for=all` kullanılır. Özel çözünürlükte `--skip-download --write-meta-json true --auto-select` ile BOM temizlemeli `meta.json` okunur (`height <= hedef` en yüksek mevcut, yoksa `best`). MP3 modunda `meta.json`'da ayrı ses varsa `-dv ".*" -sa best`, tek parçalı muxed `.m3u8` ise `--auto-select` + `ffmpeg -vn -c:a libmp3lame -q:a 2` çalışır. Gerçek `N_m3u8DL-RE` ikilisiyle canlı test edildi. |
| `blob:` fallback koruması ve DRM engeli | **PASS** | `crates/damla-app/src/engine/routing.rs` (`resolve_route2_fallback_url`): yalnızca geçerli `http(s)://` URL (`source_url` veya `page_url`) varsa Rota 2 (`yt-dlp`) denenir; saf yerel `blob:` asla `yt-dlp`'ye yollanmaz. DRM hatalarında (`meta.json` + tüm çıktı satırlarında canlı DRM takibi) fallback kesinlikle atlanır. |
| Atomik dosya adı rezervasyonu TOCTOU'ya kapalı mı? | **PASS (F-02 düzeltildi)** | `crates/damla-app/src/engine/fs_output.rs`: `OpenOptions::create_new(true)` ile yarış koşulsuz rezervasyon + 8 iş parçacıklı çakışma testi. `tools/fs_atomic.rs` içindeki Windows çapraz-disk/kilit hatasında hedefi önceden silen TOCTOU açığı (**F-02**) giderildi; çapraz-disk kopyala+değiştir regresyon testi eklendi. |
| Retry `%0` sıfırlaması ve kuyruk/disk kontrolleri testli mi? | **PASS** | `work_dir` olmayan `retry_job` / `resume_job` çağrılarında `progress_percent = 0.0`, `downloaded_bytes = 0`, `total_bytes = None` sıfırlaması DB + orkestratör entegrasyon testleriyle kanıtlı. Eşzamanlılık sınırı (`<= 2`, fazlası `Sırada`) ve `< 200 MB` disk alanı engeli hem birim hem entegrasyon testleriyle doğrulandı. |
| Süreç izolasyonu, `PR_SET_PDEATHSIG` ve `#![forbid(unsafe_code)]` | **PASS** | `PR_SET_PDEATHSIG` sıfır eşleşme. `unsafe` yalnızca `platform_process.rs` içinde; tüm yeni Faz A2 modülleri `#![forbid(unsafe_code)]`. Tüm alt süreçler `ProcessRegistry` üzerinden `stdin(Stdio::null())` + process group / Job Object ile başlatılır. |
| Sıfır teknik jargon & gizli başlık maskeleme | **PASS** | `UserErrorCode` Türkçe hata sözlüğü yasaklı 15 jargon teriminden sıfır eşleşme verir (birim testli). `app.log` kayıtlarında `Cookie`, `Authorization`, token/secret başlıkları ve URL kimlik bilgileri `[MASKED]` ile gizlenir. |

---

## 2. Salt-Okunur Baş Denetçi Bulguları ve Uygulanan Düzeltmeler

### F-01 (**P0 — DÜZELTİLDİ**): `Notify::notify_waiters()` Kayıp Uyandırma (Lost-Wakeup Deadlock) ve Panic Slot Sızıntısı
- **Konum:** `crates/damla-app/src/engine/mod.rs` (`pause_job`, `cancel_job`, `remove_job`, `run_worker`)
- **Sorun:** `pause_job`, `cancel_job` ve `remove_job` metodları `queue_state` kilidini bıraktıktan sonra `notify.notified().await` çağırıyordu; `run_worker` ise izin/permit saklamayan `notify.notify_waiters()` çağırıyordu. İşçi görevi kilit bırakma ile `.notified().await` arasındaki pencerede tamamlanırsa çağıran görev **sonsuza kadar kilitleniyordu (deadlock)**. Ayrıca işçi görevinde olası bir panic durumunda `running` haritasından kayıt silinmeyip 2'lik eşzamanlılık slotu kalıcı olarak sızıyordu.
- **Düzeltme:** `Arc<Notify>` yerine son durumu kalıcı tutan `tokio::sync::watch::channel(false)` (`done_rx.wait_for(|&done| done).await`) ve `run_worker` içinde `Drop` ile slotu kesin serbest bırakıp `done_tx.send(true)` yapan RAII `WorkerSlotGuard` uygulandı.
- **Doğrulama:** `rapid_pause_and_cancel_never_deadlock_or_corrupt_completed_jobs` entegrasyon testi eklendi ve geçti.

### F-02 (**P1 — DÜZELTİLDİ**): Windows Çapraz-Disk / Kilit Hatasında TOCTOU Rezervasyon Açığı
- **Konum:** `crates/damla-app/src/tools/fs_atomic.rs` (`try_replace_file`), `crates/damla-app/src/engine/fs_output.rs`
- **Sorun:** `#[cfg(windows)]` dalındaki `try_replace_file`, `fs::rename(src, dst)` herhangi bir nedenle hata verdiğinde (`ERROR_NOT_SAME_DEVICE` çapraz sürücü taşıması veya `src` antivirüs kilidi dahil) `dst.exists()` doğru olduğu için `fs::remove_file(dst)` çağırıyordu. Bu durum `OpenOptions::create_new(true)` ile atomik olarak ayrılan hedef dosyayı kopyalama/retry öncesinde silip TOCTOU yarış koşuluna açıyordu.
- **Düzeltme:** `try_replace_file` hem Unix hem Windows üzerinde `dst`'yi önceden silmeden doğrudan `fs::rename(src, dst)` kullanacak şekilde sadeleştirildi (modern Rust Windows stdlib'de `fs::rename` mevcut hedefi `FileRenameInfo(ReplaceIfExists=TRUE)` / `MoveFileExW(MOVEFILE_REPLACE_EXISTING)` ile atomik değiştirir). `cross_device_copy_and_replace_keeps_reservation_intact_without_toctou` birim testi eklendi.

### F-03 (**P1 — DÜZELTİLDİ**): Tamamlanma Yarışında `Completed` Kaydının `Paused`/`Failed` ile Bozulması
- **Konum:** `crates/damla-app/src/engine/mod.rs` (`pause_job`, `cancel_job`, `execute_job_lifecycle`)
- **Sorun:** İş teslim/tamamlama aşamasındayken `pause_job` veya `cancel_job` çağrılırsa, işçi bu sırada `Completed` durumuna geçip `work_dir`'i silmiş olsa bile bekleme dönüşünde durum koşulsuz olarak `Paused` veya `Failed` üzerine yazılıyordu. Ayrıca `pause_job` `Failed` işi duraklatmaya izin veriyor, `cancel_job` `Completed` işi reddetmiyor ve `execute_job_lifecycle` adım 5–6 öncesinde kesinti sinyali kontrolü yapmıyordu.
- **Düzeltme:** `pause_job` başlangıçta `Completed | Failed`, `cancel_job` ise `Completed` işleri reddeder; her ikisi işçi çıkışını bekledikten sonra DB durumunu yeniden okuyarak `Completed` kaydının üzerine yazmayı engeller. `execute_job_lifecycle` adım 5 (`Merging`) ve adım 6 (dosya taşıma) öncesinde `control_rx` kesinti kontrolü yapar.

### F-04 (**P1 — DÜZELTİLDİ**): Rota 1 → Rota 2 Fallback Öncesinde Kirli `<work_dir>/out` Dizini
- **Konum:** `crates/damla-app/src/engine/mod.rs` (`execute_job_lifecycle`)
- **Sorun:** Rota 1 (`N_m3u8DL-RE`) kısmi veya bozuk `<work_dir>/out/media.*` üretip başarısız olursa, sessiz Rota 2 (`yt-dlp`) fallback'i `--no-overwrites` ile aynı `out/` dizininde çalışıp eski bozuk dosyayı koruyabiliyor veya atlayabiliyordu.
- **Düzeltme:** Rota 1 başarısızlığından Rota 2 fallback'ine geçmeden önce `<work_dir>/out` temizlenir (`remove_dir_if_exists(&work_dir.join("out"))`). `route1_fallback_cleans_stale_out_dir_and_long_drm_log_blocks_fallback` entegrasyon testiyle doğrulandı.

### F-05 (**P1 — DÜZELTİLDİ**): Kesintide `<work_dir>/out` Altında Yarım FFmpeg Çıktısı Kalması
- **Konum:** `crates/damla-app/src/engine/media.rs` (`ensure_valid_mp4`, `ensure_valid_mp3`, `run_cancellable_ffmpeg`)
- **Sorun:** `remux_copy.mp4`, `recovered.mp4` ve `extracted.mp3` doğrudan `<work_dir>/out` altına yazılıyordu ve `Pause`/`Cancel` kesintisinde silinmeden kalabiliyordu; `Resume` sırasında `find_primary_output_file` bu yarım dosyayı seçme riski taşıyordu. Ayrıca `run_cancellable_ffmpeg` spurious `Running` olayında `control_rx` dinlemeyi bırakıyordu.
- **Düzeltme:** Ara FFmpeg çıktıları ayrı `<work_dir>/post` dizinine alındı, hata/kesinti halinde yarım çıktılar silindi, `ensure_valid_mp4`/`ensure_valid_mp3` giriş ve `ffprobe` sonrası kesinti kontrolü eklendi ve `run_cancellable_ffmpeg` döngüsel `select!` ile sertleştirildi.

### F-06 (**P1 — DÜZELTİLDİ**): Uzun Çıktıda DRM Tespiti Kaybı ve `stream_runner` / `ManagedChild` Cancel-Safety
- **Konum:** `crates/damla-app/src/engine/route1_nm3u8dl.rs`, `crates/damla-app/src/engine/stream_runner.rs`, `crates/damla-app/src/platform_process.rs`
- **Sorun:** (a) `VideoQuality::Best` modunda `meta.json` taraması yapılmadığından, `N_m3u8DL-RE` başında `Vid*CENC` basıp >16 KB log sonrası hata verirse `combined_tail` kırpılıp DRM etiketi kaybolabiliyor ve yanlışlıkla `yt-dlp` fallback'i tetiklenebiliyordu. (b) `stream_runner.rs` stdout/stderr kapandıktan sonraki `child.wait()` beklemesinde `control_rx` dinlemiyordu; `ManagedChild::terminate_async` `cleaned = true` bayrağını başlangıçta set ettiği için olası bir future iptalinde `SIGKILL`/`unregister` adımını atlama riski taşıyordu.
- **Düzeltme:** `execute_route1` tüm satırlarda kalıcı `saw_drm_in_output` / `saw_drm_in_meta` bayrağı tutar; `stream_runner.rs` borular kapandıktan sonra da `control_rx` dinlemeye devam eder; `ManagedChild::terminate_async` `self.cleaned = true` atamasını temizlik tamamlandıktan sonra yapar. `route1_fallback_cleans_stale_out_dir_and_long_drm_log_blocks_fallback` (>20 KB gürültülü log sonrası DRM engeli) ile doğrulandı.

### F-07 (**P2 — DÜZELTİLDİ**): Bağımlılık ve HTTP Başlık Hijyeni
- **Konum:** `crates/damla-app/Cargo.toml`, `route1_nm3u8dl.rs`, `route2_ytdlp.rs`
- **Düzeltme:** `crates/damla-app/Cargo.toml` içindeki artık kullanılmayan doğrudan `rusqlite.workspace = true` bağımlılığı kaldırıldı; `-H` ve `--add-headers` aktarımlarında CR/LF/NUL (`\r`, `\n`, `\0`) ve başlık adında `:` içeren enjeksiyon karakterleri reddedildi.

---

## 3. Otomatik Doğrulama Kapısı Çıktı Özeti (Nihai `PASS`)

Tüm doğrulama komutları düzeltmeler sonrası sıfır hata ve sıfır uyarıyla geçmiştir:

- `cargo fmt --all -- --check` → **0 fark**
- `cargo test --workspace` → **74 passed, 0 failed** *(1 ignored: canlı GitHub indirme testi)*
  - `damla-app` birim testleri: **46 passed**
  - `damla-app` entegrasyon testleri (`orchestrator_integration`): **11 passed**
  - `damla-shared` birim testleri: **17 passed**
- `cargo clippy --workspace --all-targets -- -D warnings` → **0 hata, 0 uyarı**
- `cd ui && npx tsc --noEmit && npm run build` → **0 hata, 0 uyarı**

**Nihai Karar:** **PASS** — Faz A2 commit ve sonraki faza geçiş için onaylandı.
