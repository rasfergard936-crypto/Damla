# Damla — Denetim Kontrol Listesi (`AUDIT_CHECKLIST.md`)

Her faz sonunda ilgili maddeler, Faz A4 ve Faz B2 sonunda ise ilgili aşamanın tüm maddeleri kod ve test kanıtıyla doğrulanır.

---

## 1. Mimari ve Teknoloji Sınırları
- [x] Workspace yalnızca beklenen crate'leri içeriyor: `crates/damla-shared`, `crates/damla-app` ve Faz B1 sonrası `crates/damla-bridge`; frontend yalnızca `ui/` altında.
- [x] Özel HLS/DASH/AES/Range/Regülatör indirme motoru yazılmadı.
- [x] Kararlı Tauri v2 (`2.13.x`) kullanılıyor; `v3-alpha` veya kararsız sürüm yok.
- [x] Frontend yığını: React 19 + TypeScript + Vite + Tailwind CSS v4 + `lucide-react`.
- [x] `docs/VERIFIED_FLAGS.md` mevcut ve kodda kullanılan her `yt-dlp` ile `N_m3u8DL-RE` CLI bayrağı gerçek `--help` çıktılarıyla doğrulandı (tahmin yok).
- [x] Kurulum paketlerine (`.AppImage`, `.deb`, Windows installer) 4 harici araç (`yt-dlp`, `deno`, `N_m3u8DL-RE`, `ffmpeg`/`ffprobe`) gömülmedi. *(Faz B2 paketleme doğrulaması: `scripts/build-linux-release.sh` + `installer/damla.iss`)*

---

## 2. Bellek Güvenliği, Süreç İzolasyonu ve Eşzamanlılık (Concurrency)
- [x] Tüm crate'lerde `#![forbid(unsafe_code)]` etkin; yalnızca `platform_process` modülü istisna.
- [x] **Linux `PR_SET_PDEATHSIG` yasağı:** Kod tabanında hiçbir yerde `PR_SET_PDEATHSIG` geçmiyor (`rg PR_SET_PDEATHSIG` sıfır sonuç).
- [x] **Linux süreç grubu temizliği:** Alt süreçler `CommandExt::process_group(0)` ile başlıyor; `Drop`, uygulama kapanışı ve `SIGINT`/`SIGTERM` sinyal yakalayıcısında tüm process group'a `killpg(SIGTERM → 2s → SIGKILL)` uygulanıyor.
- [x] **Windows süreç temizliği:** Job Object (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) ve `CREATE_NO_WINDOW` kullanılıyor.
- [x] Her iki platformda tüm alt süreç çağrılarında `stdin(Stdio::null())` ayarlı.
- [x] Tüm SQLite okumaları ve yazmaları yalnızca `tokio::task::spawn_blocking` içinde çalışıyor; Tokio worker thread'leri bloklanmıyor.
- [x] Eşzamanlı indirme sınırı en fazla `2`; fazlası `Sırada` bekliyor.
- [x] İndirme başlatılmadan önce hedef diskte en az `200 MB` boş alan kontrolü yapılıyor.
- [x] Uygulama açılışında yarım kalmış işler otomatik `Duraklatıldı` oluyor ve `work_dir` korunuyor.

---

## 3. Yönetilen 4 Araç, Güvenlik ve Güncelleyici
- [x] Veri/araç yolları doğru: Linux `$XDG_DATA_HOME/damla` (`~/.local/share/damla/{bin,damla.db,app.log}`), Windows `%LOCALAPPDATA%\Damla\{bin,damla.db,app.log}`, varsayılan indirme klasörü `dirs::download_dir()`.
- [x] 4 aracın tamamı indirme sonrası SHA-256 ile doğrulanıyor; hash uyuşmazlığında `.tmp` siliniyor.
- [x] Arşiv çıkarıcı dosya adına göre özyinelemeli buluyor ve path traversal (`..`, mutlak yol) girişlerini reddediyor.
- [x] Yazımlar `.tmp` → atomik rename (+ Windows AV retry) ve Unix'te `chmod 0o755` ile yapılıyor.
- [x] **`yt-dlp`:** `yt-dlp -U` / `--update` kullanılmıyor; günde max 1 kez çalışan, `--version` testli ve `.bak` rollback'li Rust güncelleyicisi mevcut.
- [x] **`deno`:** `denort` değil tam `deno` indiriliyor (`deno-x86_64-unknown-linux-gnu.zip` / `deno-x86_64-pc-windows-msvc.zip`).
- [x] **Deno PowerShell + Unix Hash Ayrıştırıcısı:** Hem `<64-hex> <dosya>` hem Windows PowerShell `Get-FileHash` (`Hash : <64-hex>`) formatlarını ayrıştırıp 64-hex doğrulaması yapıyor ve **unit testleri geçiyor**.
- [x] **`N_m3u8DL-RE`:** GitHub `releases/latest` API'sinden Linux `linux-x64`+`.tar.gz` (`musl`/`arm64`/`android` hariç) ve Windows `win-x64`+`.zip` seçiliyor; asset `digest` (`sha256:...`) doğrulanıyor.
- [x] **`ffmpeg` + `ffprobe`:** `yt-dlp/FFmpeg-Builds` `latest` (`linux64-gpl.tar.xz` / `win64-gpl.zip`) + `checksums.sha256` doğrulanıyor.
- [x] Tauri `capabilities/default.json` en az yetki ilkesine uyuyor (`clipboard-manager:allow-read-text` dahil gereksiz yetki yok).

---

## 4. Rota 1, Rota 2 ve Ortak Çıkış Garantileri
- [x] **Rota 1 (`N_m3u8DL-RE`):** `--no-ansi-color`, `--ui-language en-US`, `--disable-update-check`, `--no-log`, `--ffmpeg-binary-path`, `--tmp-dir`, `--save-dir`, `--save-name`, `--check-segments-count`, `-mt` ve altyazı kapalıysa `--drop-subtitle all` kullanılıyor (`--no-config` bu sürümde desteklenmediği `docs/VERIFIED_FLAGS.md` ile doğrulandı).
- [x] **Rota 1 çözünürlük:** Özel çözünürlükte `--skip-download --write-meta-json true --auto-select` ile `meta.json`'dan `<= hedef` en yüksek mevcut çözünürlük seçiliyor, yoksa `best`.
- [x] **Muxed MP3 kuralı:** `meta.json`'da ayrı ses varsa `-dv ".*" -sa best`; tek parçalı muxed `.m3u8` ise `--auto-select` + `ffmpeg -vn -c:a libmp3lame -q:a 2`.
- [x] **`blob:` işleme & fallback kuralı:** `blob:` içerik geçici dosya + `--base-url` ile işleniyor; hata olursa (DRM hariç) yalnızca geçerli `http(s)://` URL (`source_url` veya `page_url`) varsa Rota 2 deneniyor; saf yerel `blob:` asla `yt-dlp`'ye yollanmıyor.
- [x] **Rota 2 (`yt-dlp`):** `--ignore-config`, `--js-runtimes deno:<tam_yol>`, `--ffmpeg-location`, `--continue`, `--newline`, `--no-playlist`, `--windows-filenames`, `--no-overwrites`, `--progress-delta 0.2`, `before_dl:META|...`, `download:PROG|...`, `--print-to-file after_move:filepath <work_dir>/final_path.txt`, `-o "<work_dir>/out/media.%(ext)s"`.
- [x] **`final_path.txt` ön temizliği:** Her `yt-dlp` çalıştırmasından önce `<work_dir>/final_path.txt` mutlaka siliniyor.
- [x] **`--cookies-from-browser` yasağı:** Kod tabanında `--cookies-from-browser` geçmiyor.
- [x] **403 / WAF / bot kurtarması:** Hata durumunda kullanıcıya göstermeden sessizce `--impersonate chrome` ile tekrar deneniyor.
- [x] **FFmpeg kurtarma & `ffprobe`:** `-c copy` hatasında otomatik `libx264`+`aac` (`-movflags +faststart`) kurtarma çalışıyor; her çıktı teslim öncesi `ffprobe` ile doğrulanıyor.
- [x] **Atomik dosya adı & yaşam döngüsü:** `OpenOptions::create_new(true)` + rename retry ile benzersiz dosya adı ayrılıyor; Duraklat `work_dir` korur, Devam sürdürür, İptal siler; `work_dir` olmayan Retry yüzde ve baytı `0`'a sıfırlar.
- [x] **Monoton & paniksiz progress parser:** Bozuk/eksik/geri zıplayan çıktılarda panic etmiyor ve yüzde geriye düşmüyor.
- [x] **Türkçe hata sözlüğü & günlük:** Ham teknik hatalar `app.log`'a (gizli başlıklar maskeli) yazılıyor; kullanıcı yalnızca sade Türkçe mesaj görüyor.

---

## 5. UX Sıfır Jargon ve Anti-AI-Slop CSS/UI Yasağı
- [x] **Sıfır teknik jargon:** Ana arayüz, durumlar, butonlar ve hata mesajlarında şu terimlerin hiçbiri yok: `HLS`, `DASH`, `MKV`, `M3U8`, `MPD`, `FFmpeg`, `yt-dlp`, `Deno`, `N_m3u8DL-RE`, `Muxing`, `Sidecar`, `HTTP 206`, `stderr`, `exit code`, `RPS` *(yasal atıflar yalnızca Ayarlar → Açık Kaynak Lisansları'nda)*.
- [x] **Anti-AI-Slop CSS/Tailwind taraması (`ui/src/`):** Şu desenlerin tamamı sıfır eşleşme veriyor:
  - `bg-gradient-`, `linear-gradient`, `radial-gradient`
  - `backdrop-blur`
  - `purple`, `violet`, `fuchsia`, `indigo`, `cyan`, renkli `shadow-`
  - `animate-bounce`, `animate-pulse` *(yalnızca sakin yükleme çubuğu istisnası hariç)*
  - `rounded-xl`, `rounded-2xl`, `rounded-3xl`
- [x] Büyük pazarlama/hero başlıkları, sloganlar, alt başlıklar, rozetler, sekmeler, sahte istatistik kutuları ve emoji ikonları **yok**.
- [x] **Kesin renk paleti:** Açık (`#FAFAFA`, `#FFFFFF`, `#E5E7EB`, `#111827`, `#6B7280`, `#2563EB`, `#DC2626`, `#16A34A`) ve Koyu (`#111214`, `#181A1D`, `#2A2D32`, `#F3F4F6`, `#9CA3AF`, `#3B82F6`) birebir uygulanmış; tek vurgu rengi sadece `İndir` butonu ve ince `3px` ilerleme çubuğunda.
- [x] **Düzen & tipografi:** Sistem fontu, sayısal değerlerde `tabular-nums`, maksimum `680px` ortalı tek sütun, `48px` üst bar (solda `Damla`, sağda tek Ayarlar ikonu).
- [x] **Boş liste & 6 durum:** Boşken yalnızca *"İndirmek için bir video bağlantısı yapıştırın."* tek satır metni; durumlar kesin `Sırada`, `Hazırlanıyor`, `İndiriliyor`, `Birleştiriliyor`, `Duraklatıldı`, `Tamamlandı`.
- [x] **Wayland / Focus Akıllı Pano:** Arka plan polling/interval yok; pano yalnızca pencere odaklandığında (`focus`/`visibilitychange`) okunuyor ve geçerli bağlantıda giriş üstünde tek satır öneri bandı çıkıyor.

---

## 6. Aşama B — Köprü, Eklenti ve Paketleme (Faz B1–B2)
- [x] `crates/damla-bridge`: Portsuz, 4-byte LE framing, `1 MiB` yanıt sınırı, bozuk JSON'da çökmeden `BridgeResponse::Error`.
- [x] `--register`, `--register-extension`, bilinmeyen bayrakta yardım ve sıfır dışı çıkış; `is_registered()` exe varlığı + Windows `\\?\` temizliği.
- [x] Linux 4 tarayıcı yolu (`google-chrome`, `chromium`, `microsoft-edge`, `BraveSoftware/Brave-Browser`) + Windows `HKCU` + `Damla --bridge-wakeup`.
- [x] `extension/`: GitHub paketsiz kurulum MV3 eklentisi (`damla-extension.zip` kökünde `manifest.json`), MV3 CSP uyumlu, `page-hook.js` `"world": "MAIN"`, YouTube ve büyük sosyal platformlarda doğrudan sayfa linki, diğer sitelerde DRM'siz akış + erken DRM tespiti + `chrome.storage.session`, tek ana video + tek `Damla ile İndir`, çift tık kilidi, sıfır jargon ve Anti-AI-Slop; Ayarlar → Tarayıcı Eklentisi ve Linux AppImage kalıcı yol koruması doğrulandı.
- [x] `tauri.conf.json` `com.damla.desktop` kimliği ve özel Damla ikonları, Linux `.AppImage`/`.deb` (`NO_STRIP=true`), Windows `installer/damla.iss`, `.github/workflows/ci.yml` ve `.github/workflows/release.yml` (`permissions: contents: write`) doğrulandı.

---

## 7. Otomatik Test ve Derleme Kapısı
- [x] `cargo test --workspace` → 0 hata.
- [x] `cargo clippy --workspace --all-targets -- -D warnings` → 0 hata/uyarı.
- [x] `cd ui && npx tsc --noEmit && npm run build` → 0 hata/uyarı.
