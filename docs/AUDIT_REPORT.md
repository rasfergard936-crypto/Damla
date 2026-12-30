# Damla — Faz A3 Denetim Raporu (`AUDIT_REPORT.md`)

**Denetim Tarihi:** 30 Aralık 2026  
**Kapsam:** Faz A3 — Ultra Sade / Anti-AI-Slop React 19 Arayüzü, Tauri v2 IPC & Olay Köprüsü, Wayland-Güvenli Akıllı Pano, Sistem Tepsisi, İlk Açılış Bileşen Hazırlığı ve Ayarlar  
**Referans Belgeler:** `AGENTS.md`, `docs/SPEC.md`, `docs/PHASES.md`, `docs/AUDIT_CHECKLIST.md`  
**İlk Salt-Okunur Denetim Sonucu:** **FAIL** *(1× P0, 4× P1, 1× P2 bulgu tespit edildi)*  
**Düzeltme Sonrası Nihai Sonuç:** **PASS**

---

## 1. Zorunlu Tarama ve Sözleşme Kontrol Matrisi

| Denetim Başlığı | Durum | Kanıt / Açıklama |
|---|---|---|
| **Zorunlu `grep` #1 — AI-Slop Taraması (`ui/src`, `ui/index.html`)** | **PASS** | `grep -rnE "gradient\|backdrop-blur\|purple\|violet\|fuchsia\|indigo\|cyan\|animate-bounce\|animate-pulse\|rounded-xl\|rounded-2xl\|rounded-3xl\|shadow-" ui/src ui/index.html` → **0 eşleşme**. Emoji, pazarlama/hero başlığı, slogan, rozet, sekme ve sahte istatistik kutusu yok. |
| **Zorunlu `grep` #2 — Teknik Jargon Taraması (`ui/src`, `ui/index.html`)** | **PASS** | `grep -rniE "HLS\|DASH\|MKV\|M3U8\|MPD\|FFmpeg\|yt-dlp\|Deno\|N_m3u8DL-RE\|Muxing\|Sidecar\|HTTP 206\|stderr\|exit code\|\bRPS\b" ui/src ui/index.html` → **0 eşleşme**. Yasal atıflar yalnızca `crates/damla-app/src/licenses.rs` üzerinden *Ayarlar → Açık Kaynak Lisansları* açılır bölümünde gösterilir. Bootstrap ve IPC hata mesajları jargonsuz Türkçedir (birim testli). |
| **Zorunlu #3 — Akıllı Pano (`focus`/`visibilitychange`) & `capabilities/default.json`** | **PASS** | `ui/src/hooks/useSmartClipboard.ts`: `setInterval`/`setTimeout` arka plan polling **yok**; pano yalnızca `window.focus` ve `document.visibilitychange` (`visible`) olaylarında tek seferlik okunur. `crates/damla-app/capabilities/default.json` içinde `clipboard-manager:allow-read-text` mevcuttur ve en az yetki ilkesi birim testiyle kilitlenmiştir (**F-03**). |
| **Kesin Renk Paleti, Tipografi ve Düzen (`SPEC.md` §6.1–§6.4)** | **PASS** | `ui/src/index.css`: Açık (`#FAFAFA`, `#FFFFFF`, `#E5E7EB`, `#111827`, `#6B7280`, `#2563EB`, `#DC2626`, `#16A34A`) ve Koyu (`#111214`, `#181A1D`, `#2A2D32`, `#F3F4F6`, `#9CA3AF`, `#3B82F6`) hex değerleri birebir uygulanmış; tek vurgu rengi yalnızca `İndir` düğmesi ve `3px` ilerleme çubuğunda. Sistem fontu, `tabular-nums`, `48px` üst bar (`Damla` + tek Ayarlar ikonu), `680px` ortalı tek sütun, boş durumda yalnızca *"İndirmek için bir video bağlantısı yapıştırın."*, kesin 6 durum (`Sırada`, `Hazırlanıyor`, `İndiriliyor`, `Birleştiriliyor`, `Duraklatıldı`, `Tamamlandı`). |
| **Bellek Güvenliği & Alt Süreç İzolasyonu** | **PASS** | Tüm yeni Faz A3 modülleri (`bootstrap.rs`, `ipc.rs`, `licenses.rs`, `tray.rs`) `#![forbid(unsafe_code)]`; `unsafe` yalnızca `platform_process.rs` içinde. `PR_SET_PDEATHSIG` ve `--cookies-from-browser` sıfır eşleşme. |
| **Kapanış / Tepsi Çıkışı / Sinyal Temizliği** | **PASS (F-01 düzeltildi)** | Pencere kapatma, tepsi `Çıkış` ve `SIGINT`/`SIGTERM` yollarında önce `orchestrator.begin_shutdown()`, ardından `processes.terminate_all_*()` çalışır; aktif indirmeler `Paused` olur, `work_dir` korunur ve kapanışta fallback/yetim süreç oluşmaz. |
| **Teknoloji Yığını & Paket Hijyeni** | **PASS** | Kararlı Tauri v2 (`2.13.1`), React `19.3.1`, TypeScript `~6.0.3` (strict), Vite `8.4.6`, Tailwind CSS `4.3.5`, `lucide-react`. Kullanılmayan `@tauri-apps/plugin-notification` frontend bağımlılığı kaldırıldı (**F-03**). |

---

## 2. Salt-Okunur Baş Denetçi Bulguları ve Uygulanan Düzeltmeler

### F-01 (**P0 — DÜZELTİLDİ**): Uygulama Kapanışı / Tepsi Çıkışı / Sinyal Yarışında Aktif İndirmelerin `Failed` Olması ve Yetim Fallback Süreci Riski
- **Konum:** `crates/damla-app/src/lib.rs`, `crates/damla-app/src/tray.rs`, `crates/damla-app/src/engine/mod.rs`, `crates/damla-app/src/platform_process.rs`
- **Sorun:** Pencere kapatma (`RunEvent::ExitRequested`/`Exit`), sistem tepsisi `Çıkış` menüsü veya `SIGINT`/`SIGTERM` sinyalinde `processes.terminate_all_*()` aktif alt süreçleri (`yt-dlp` / `N_m3u8DL-RE`) sonlandırırken `DownloadOrchestrator` işçi görevleri hâlâ `JobControlSignal::Running` durumundaydı. Bu nedenle:
  1. Rota 2 işçileri alt sürecin sonlanmasını hata sanıp işi SQLite'a `Failed` (*"İndirme sırasında bir sorun oluştu."*) olarak yazıyor ve başlangıç kurtarma sözleşmesini (`SPEC.md` §4.3) bozuyordu.
  2. Rota 1 işçileri hatayı görünce `<work_dir>/out` klasörünü silip `terminate_all_*()` sonrasında **yeni bir `yt-dlp` fallback alt süreci** başlatabiliyordu (yetim süreç ve kısmi ilerleme kaybı riski).
  3. `pump_queue()` kapanış sırasında sıradaki yeni işi başlatabiliyordu.
- **Düzeltme:** `DownloadOrchestrator`'a atomik `shutting_down` bayrağı, `begin_shutdown()` ve `shutdown_and_pause_all(timeout)` eklendi; `pump_queue()` kapanışta yeni iş başlatmayı durdurur ve `execute_job_lifecycle` kapanış sırasındaki kesintileri daima `Paused` olarak (`work_dir` korunarak, fallback yapmadan) işler. `tray.rs` ve `lib.rs` tüm çıkış yollarında `begin_shutdown()` çağrısını süreç sonlandırmasından önce yapar.
- **Doğrulama:** `shutdown_pauses_active_downloads_without_fallback_or_failure` entegrasyon testi eklendi ve geçti.

### F-02 (**P1 — DÜZELTİLDİ**): `ToolManager` Eşzamanlı `.tmp` Yarışı ve `BootstrapManager` Çift Başarısız İndirme Tekrarı
- **Konum:** `crates/damla-app/src/tools/mod.rs`, `crates/damla-app/src/bootstrap.rs`
- **Sorun:**
  1. `ToolManager` içinde eşzamanlı araç indirme/güncelleme çağrılarını sıraya sokan bir kilit yoktu; açılıştaki günlük arka plan `yt-dlp` kontrolü ile Ayarlar → *Araçları Güncelle* (`check_tool_updates`) aynı anda çalışırsa aynı `bin/yt-dlp.tmp` dosyasına çakışarak yazıp SHA-256 hatasına yol açabiliyordu.
  2. `BootstrapManager::ensure_ready` basit bir mutex kuyruğu kullanıyordu; çevrimdışı ortamda React 19 `StrictMode` çift bağlanmasında 1. çağrı zaman aşımıyla başarısız olunca bekleyen 2. çağrı sonucu paylaşmak yerine tüm ağı baştan tekrar deniyordu.
- **Düzeltme:** `ToolManager`'a `op_lock: Arc<tokio::sync::Mutex<()>>` eklendi ve `check_and_update_all` iç kilitlenmeyi önleyen `*_unlocked` yardımcılarıyla bağlandı. `BootstrapManager::ensure_ready`, `tokio::sync::watch` tabanlı gerçek tek-uçuş (single-flight) paylaşımına geçirildi; eşzamanlı çağrılar hata durumunda bile aynı sonucu paylaşır, sonraki açık *Tekrar Dene* yeni deneme başlatır.
- **Doğrulama:** `bootstrap::tests::ensure_ready_coalesces_concurrent_callers_even_on_failure` ve `tools::tests::full_mock_install_for_all_four_tools_and_daily_yt_dlp_update_guard` eşzamanlılık denetimi eklendi ve geçti.

### F-03 (**P1 — DÜZELTİLDİ**): `capabilities/default.json` En Az Yetki İhlali ve Kullanılmayan Frontend Eklenti Bağımlılığı
- **Konum:** `crates/damla-app/capabilities/default.json`, `ui/package.json`
- **Sorun:**
  1. Masaüstü bildirimleri yalnızca Rust tarafında (`ipc.rs::maybe_notify_completed`) gönderildiği halde `capabilities/default.json` içinde kullanılmayan 3 adet `notification:allow-*` webview yetkisi ve `ui/package.json` içinde kullanılmayan `@tauri-apps/plugin-notification` paketi vardı.
  2. `opener:default`, webview'a keyfi dosya yolu için `opener:allow-reveal-item-in-dir` ve `mailto:`/`tel:`/`http://` URL yetkileri veriyordu; oysa frontend yalnızca *Açık Kaynak Lisansları* ekranındaki `https://` bağlantılarını açar (dosya oynatma ve klasörde gösterme doğrulamalı Rust IPC komutlarındadır).
- **Düzeltme:** `capabilities/default.json` yalnızca `core:default`, `clipboard-manager:allow-read-text`, `dialog:allow-open` ve `https://*` kapsamlı `opener:allow-open-url` içerecek şekilde daraltıldı. Kullanılmayan `@tauri-apps/plugin-notification` paketi `ui/package.json` / `ui/package-lock.json`'dan kaldırıldı.
- **Doğrulama:** `ipc::tests::capabilities_default_enforces_least_privilege_and_clipboard_read` birim testi eklendi ve geçti.

### F-04 (**P1 — DÜZELTİLDİ**): `ipc.rs` İçinde Tokio Worker Thread'lerinde Bloklayıcı OS Kabuk / D-Bus Çağrıları
- **Konum:** `crates/damla-app/src/ipc.rs` (`open_downloaded_file`, `reveal_downloaded_file`)
- **Sorun:** `app.opener().reveal_item_in_dir(...)` (Linux'ta bloklayıcı `canonicalize` + D-Bus, Windows'ta bloklayıcı COM `SHOpenFolderAndSelectItems`) ve `app.opener().open_path(...)` doğrudan async Tokio işçi iş parçacıklarında çağrılıyordu.
- **Düzeltme:** Her iki kabuk açma/klasörde gösterme çağrısı `tokio::task::spawn_blocking` içine taşındı.

### F-05 (**P1 — DÜZELTİLDİ**): Frontend Durum Yarışları, Eklenti Hata Sızıntısı ve Akıllı Pano Bayat Bandı
- **Konum:** `ui/src/App.tsx`, `ui/src/api.ts`, `ui/src/components/SettingsModal.tsx`, `ui/src/hooks/useSmartClipboard.ts`, `ui/src/components/DownloadRow.tsx`
- **Sorun:**
  1. `enqueue`/`resume`/`retry` IPC yanıtları, arka planda olay köprüsünden daha önce ulaşmış daha yeni `download-status`/`download-progress` durumunun üzerine eski `Queued` anlık görüntüsünü yazabiliyordu.
  2. Ayarlar modalında hızlı ardışık tıklamalar (ör. Tema + Hız Sınırı) eski `settings` prop'unu kopyalayarak ilk değişikliği ezebiliyordu.
  3. `pickDownloadFolder` / `openExternalUrl` Tauri eklenti hataları ham İngilizce teknik metin sızdırabiliyor veya yakalanmayan promise reddi üretebiliyordu.
  4. `useSmartClipboard`, panoya URL olmayan bir metin kopyalanıp pencereye dönüldüğünde eski öneri bandını temizlemiyordu ve asenkron `readClipboardText()` dönüşünde `enabled`/sıra kontrolü yoktu.
  5. Bootstrap hatasında *Tekrar Dene* tıklanınca `getBootstrapStatus()` eski `Failed` anlık görüntüsünü anlık olarak tekrar ekrana yansıtıyordu. Ayrıca önizleme `<img>` etiketinde `referrerPolicy="no-referrer"` eksikti.
- **Düzeltme:** `upsertJob` IPC kaynaklı bayat yazmalara karşı zaman damgası ve durum ilerleme koruması kazandı; ayar güncellemeleri `settingsRef` + sıralı zincir ile kısmi yama (`Partial<AppSettings>`) üzerinden birleştirildi; eklenti hataları `api.ts` içinde jargonsuz Türkçeye çevrildi; `useSmartClipboard` iptal/sıra koruması ve URL olmayan pano temizliği eklendi; `runBootstrap(true)` doğrudan `ensureToolsReady()` çağıracak şekilde düzeltildi; `DownloadRow` görsellerine `referrerPolicy="no-referrer"` eklendi.

### F-06 (**P2 — DÜZELTİLDİ**): `cargo fmt` Biçimlendirme Farkları
- **Konum:** `crates/damla-app/src/bootstrap.rs`, `crates/damla-app/src/ipc.rs`, `crates/damla-app/src/tools/mod.rs`
- **Düzeltme:** `cargo fmt --all` uygulandı ve `cargo fmt --all -- --check` sıfır farkla doğrulandı.

---

## 3. Otomatik Doğrulama Kapısı Çıktı Özeti (Nihai `PASS`)

Tüm zorunlu doğrulama komutları ve `grep` taramaları düzeltmeler sonrası sıfır hata ve sıfır uyarıyla geçmiştir:

- `cargo fmt --all -- --check` → **0 fark**
- `cargo test --workspace` → **80 passed, 0 failed** *(1 ignored: canlı GitHub indirme testi)*
  - `damla-app` birim testleri: **51 passed**
  - `damla-app` entegrasyon testleri (`orchestrator_integration`): **12 passed**
  - `damla-shared` birim testleri: **17 passed**
- `cargo clippy --workspace --all-targets -- -D warnings` → **0 hata, 0 uyarı**
- `cd ui && npx tsc --noEmit && npm run build` → **0 hata, 0 uyarı**
- `cargo build --workspace` → **0 hata, 0 uyarı**
- `ui/src` & `ui/index.html` AI-Slop ve Teknik Jargon `grep` taramaları → **0 eşleşme**

**Nihai Karar:** **PASS** — Faz A3 commit ve Faz A4'e geçiş için onaylandı.
