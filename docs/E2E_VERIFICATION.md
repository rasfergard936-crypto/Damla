# Damla — Faz A4 Gerçek Uçtan Uca Doğrulama Raporu (`E2E_VERIFICATION.md`)

**Doğrulama Tarihi:** 30 Aralık 2026  
**Platform:** Linux `x86_64` (`DISPLAY=:0`, `XDG_SESSION_TYPE=x11`)  
**Araç Zinciri:** Rust `1.101.0`, Node.js `v26.15.1`, Tauri v2 (`2.13.1`)  
**Test Komutu:** `cargo test -p damla-app --test e2e_live -- --ignored --nocapture --test-threads=1`  
**Nihai Sonuç:** **10/10 PASS** *(Bootstrap + 9 Gerçek Senaryo + Masaüstü Başlatma Duman Testi, 6 Gerçek Hata Tespit Edilip Düzeltildi)*

---

## 0. Yönetilen 4 Aracın Gerçek SHA-256 Bootstrap Doğrulaması (`e2e_00`)

`ToolManager::ensure_all_tools` ile eksik araçlar GitHub üzerinden indirilmiş, SHA-256 doğrulamasından geçirilmiş, özyinelemeli çıkarılmış ve `~/.local/share/damla/bin/` altında `0o755` izinleriyle çalıştırılabilirliği doğrulanmıştır:

| Araç | Kurulu Yol | Doğrulanan Gerçek Sürüm Çıktısı |
|---|---|---|
| `yt-dlp` | `~/.local/share/damla/bin/yt-dlp` | `2026.12.12` |
| `deno` *(tam ikili)* | `~/.local/share/damla/bin/deno` | `deno 2.9.10 (stable, release, x86_64-unknown-linux-gnu)` |
| `N_m3u8DL-RE` | `~/.local/share/damla/bin/N_m3u8DL-RE` | `0.6.0+df70f0b3da0c630bd413bf617e758051f6b64757` |
| `ffmpeg` | `~/.local/share/damla/bin/ffmpeg` | `ffmpeg version N-131176-g79dde473d1-20261229` |
| `ffprobe` | `~/.local/share/damla/bin/ffprobe` | `ffprobe version N-131176-g79dde473d1-20261229` |

---

## 1. Gerçek E2E Testlerde Tespit Edilen ve Düzeltilen 6 Hata

Faz A4 canlı doğrulama ve masaüstü başlatma koşusu sırasında yalnızca gerçek ikililerle ortaya çıkan **6 gerçek hata** yakalanıp kapatılmış, ardından tüm senaryolar ve doğrulama kapısı yeniden çalıştırılarak yeşil doğrulanmıştır:

1. **P0 — `N_m3u8DL-RE v0.6.0-beta` TTY Dışı / Borulanmış `stdout` Üzerinde `SIGABRT` Çökmesi:**
   - **Belirti:** Masaüstü GUI/borulanmış ortamda (`TERM=dumb` veya tanımsız `LINES`/`COLUMNS`) tüm `N_m3u8DL-RE` indirmeleri `Spectre.Console.LiveRenderable.Render` → `List<T>.RemoveRange` (`System.ArgumentException`, sinyal `6 / SIGABRT`) ile çöküyor ve Rota 2 fallback'ine düşüyordu (saf `blob:` akışlarında tamamen başarısız olurdu).
   - **Düzeltme:** `crates/damla-app/src/engine/stream_runner.rs` içine ortam değişkeni desteği eklendi; `crates/damla-app/src/engine/route1_nm3u8dl.rs` her `N_m3u8DL-RE` çağrısında `TERM=xterm-256color`, `LINES=40`, `COLUMNS=160` atar.
   - **Doğrulama:** 10/10 art arda borulanmış koşuda `EXIT=0`; Senaryo 4, 5, 6a, 6b, 7b, 8b'nin tamamı sıfır `yt-dlp` fallback ile doğrudan `N_m3u8DL-RE` üzerinden tamamlandı.

2. **P1 — `N_m3u8DL-RE --no-ansi-color` Satır Sonu (`\n`/`\r`) Olmayan Canlı Akış ve Bitişik İlerleme Sütunları:**
   - **Belirti:** `N_m3u8DL-RE --no-ansi-color` indirme boyunca `\n`/`\r` basmadan tek kesintisiz akış yazıyor (`...6/16 37.50% 2.41MB/6.42MB615.54KBps00:00:04Aud ...`) ve `100.00%43.12MB`, `32.01MB/45.30MB15.44MBps00:00:00` gibi bitişik sütunlar üretiyordu; mevcut satır okuyucu EOF'a kadar canlı progress iletemiyordu.
   - **Düzeltme:** `stream_runner.rs` içinde `StreamFraming::LineOrConsoleFrames` (çok-baytlı UTF-8 güvenli akış çözücü + kayıt sınırı ayırıcı + 150 ms boşta flush) ve `crates/damla-shared/src/parser.rs` içinde bitişik sütun normalleştiricisi eklendi + birim testleri yazıldı.
   - **Doğrulama:** Senaryo 4'te `107`, Senaryo 5'te `104` canlı `OrchestratorEvent::Progress` olayı yayınlandı.

3. **P1 — `N_m3u8DL-RE` Başlangıç Uyarısının Durumu Erken `Birleştiriliyor` Olarak Kilitlemesi:**
   - **Belirti:** `N_m3u8DL-RE` indirme başlamadan önce `WARN : MuxAfterDone is detected, binary merging is automatically enabled` yazdığı için `is_merging_status_line` `"binary merging"` eşleşmesiyle işi %0'dan itibaren `Birleştiriliyor` durumuna kilitliyor ve arayüzde `% / hız / kalan süre` görünümünü gizliyordu.
   - **Düzeltme:** `crates/damla-shared/src/parser.rs::is_merging_status_line` başlangıç bilgi uyarısını (`automatically enabled` / `muxafterdone is detected`) dışlayacak ve yalnızca gerçek `Binary merging...` / `Muxing to ...` aşamalarını yakalayacak şekilde düzeltildi + birim testi eklendi.
   - **Doğrulama:** Senaryo 7b ve 8b'de `N_m3u8DL-RE` indirme süresince `DownloadStatus::Downloading` durumunda doğru yüzde/hız/kalan süre bildirdi.

4. **P1 — HTTP 404 Hatasının Yanlışlıkla Ağ Kopması Olarak Sınıflandırılması:**
   - **Belirti:** `yt-dlp`'nin `Unable to download webpage: HTTP Error 404: Not Found` çıktısı, `is_network` içindeki genel `"unable to download webpage"` kuralı 404 kuralından önce geldiği için *"İnternet bağlantısı kesildi"* olarak sınıflandırılıyordu.
   - **Düzeltme:** `crates/damla-shared/src/error.rs` içinde belirli `UnsupportedSource` (`http error 404`, `404 not found`, `410 gone` vb.) kontrolleri genel `"unable to download webpage"` yedeğinden önceye alındı + birim testi eklendi.
   - **Doğrulama:** Senaryo 9d (`HTTP 404`) artık *"Bu bağlantıdaki medya indirilemiyor."* döndürüyor; DNS ve `connection refused` hataları *"İnternet bağlantısı kesildi. Tekrar deneyebilirsiniz."* olarak kalıyor.

5. **P1 — `tauri.conf.json` `beforeDevCommand`/`beforeBuildCommand` Göreli Dizin Hatası (`ENOENT`):**
   - **Belirti:** Tauri CLI `beforeDevCommand`/`beforeBuildCommand` komutlarını `crates/damla-app`'in bir üst dizini olan `crates/` içinden çalıştırdığı için `npm --prefix ../../ui run dev` yolu `/home/.../Projeler/ui/package.json` arayıp `ENOENT` ile başarısız oluyordu.
   - **Düzeltme:** `crates/damla-app/tauri.conf.json` içinde `beforeDevCommand` ve `beforeBuildCommand` yolları `npm --prefix ../ui run dev` ve `npm --prefix ../ui run build` olarak düzeltildi (`frontendDist: "../../ui/dist"` doğru olduğu için korundu).
   - **Doğrulama:** `cd crates/damla-app && ../../ui/node_modules/.bin/tauri dev` komutu Vite dev sunucusunu (`http://localhost:1420`) ve Damla masaüstü penceresini hatasız başlattı.

6. **P0 — 4 Araç Kurulu İken Masaüstü Uygulaması Açılışında `tokio::spawn` Panik Çökmesi:**
   - **Belirti:** Tüm 4 araç diskte mevcutken Tauri'nin senkron `setup()` kancası (`lib.rs`) içinden çağrılan `BootstrapManager::spawn_daily_update_once` doğrudan `tokio::spawn(...)` çağırdığı için uygulama açılışta `there is no reactor running, must be called from the context of a Tokio 1.x runtime` panikiyle çöküyordu.
   - **Düzeltme:** `crates/damla-app/src/bootstrap.rs::spawn_daily_update_once` mevcut bir Tokio bağlamı varsa `Handle::try_current()`, yoksa `tauri::async_runtime::spawn(...)` kullanacak şekilde düzeltildi; senkron iş parçacığından çağrıyı doğrulayan `spawn_daily_update_once_works_outside_tokio_reactor` birim testi eklendi.
   - **Doğrulama:** Gerçek Linux masaüstü uygulaması (`tauri dev` → `target/debug/damla-app`) paniksiz başlatıldı ve canlı çalıştığı doğrulandı.

---

## 2. 9 Senaryonun Gerçek Çalıştırma ve `ffprobe` Kanıtları

### Senaryo 1 — YouTube Videosu → `Video (MP4)` `1080p` (`e2e_01_youtube_mp4_1080p`)
- **Durum:** **PASS**
- **Kaynak URL:** `https://www.youtube.com/watch?v=K4TOrB7at0Y`
- **Rota:** Rota 2 (`yt-dlp` + `--js-runtimes deno:/home/halil/.local/share/damla/bin/deno`)
- **Gerçek `deno` Çalışma Kanıtı:**
  ```text
  [debug] JS runtimes: deno-2.9.10
  [debug] [youtube] [jsc] JS Challenge Providers: bun (unavailable), deno, node (unavailable), quickjs (unavailable)
  [youtube] [jsc:deno] Solving JS challenges using deno
  [debug] [youtube] [jsc:deno] Running deno: /home/halil/.local/share/damla/bin/deno run --ext=js --no-code-cache --no-prompt --no-remote --no-lock --node-modules-dir=none --no-config --no-npm --cached-only -
  ```
- **Gelen `META|` Üstverisi:**
  - `title`: `"Demo Background Sample Video"`
  - `thumbnail_url`: `"https://i.ytimg.com/vi/K4TOrB7at0Y/maxresdefault.jpg"`
  - `duration_secs`: `18`
- **Üretilen Dosya & `ffprobe` Kanıtı:**
  - Dosya: `Demo Background Sample Video.mp4` (`949,685` bayt), `work_dir` temizlendi.
  - `format`: `mov,mp4,m4a,3gp,3g2,mj2`, `duration`: `18.042438s`
  - Video akışı: `av1`, **`1920x1080`**, `416,908 bps`
  - Ses akışı: `opus`, `48000 Hz`

---

### Senaryo 2 — YouTube Videosu → `Sadece Ses (MP3)` (`e2e_02_youtube_audio_mp3`)
- **Durum:** **PASS**
- **Kaynak URL:** `https://www.youtube.com/watch?v=jNQXAC9IVRw`
- **Rota:** Rota 2 (`yt-dlp -f ba/b -x --audio-format mp3 --audio-quality 2`)
- **Üretilen Dosya & `ffprobe` Kanıtı:**
  - Dosya: `Me at the zoo.mp3` (`179,877` bayt)
  - `format`: `mp3`, `duration`: `19.005542s`
  - Ses akışı: `codec=mp3`, `sample_rate=48000`, `bit_rate=75,591 bps` (video akışı yok).

---

### Senaryo 3 — Doğrudan `.mp4` Bağlantısı (`e2e_03_direct_mp4`)
- **Durum:** **PASS**
- **Kaynak URL:** `https://media.w3.org/2010/05/sintel/trailer.mp4`
- **Rota:** Rota 2 (`yt-dlp`)
- **Üretilen Dosya & `ffprobe` Kanıtı:**
  - Dosya: `trailer.mp4` (`4,372,373` bayt)
  - `format`: `mov,mp4,m4a,3gp,3g2,mj2`, `duration`: `52.208333s`
  - Video akışı: `h264`, `854x480`, `537,875 bps`
  - Ses akışı: `aac`, `48000 Hz`, `126,694 bps`

---

### Senaryo 4 — Ham `.m3u8` (Video MP4 + Ayrı Ses MP3 + Tek Parçalı Muxed MP3 + AES-128) → `N_m3u8DL-RE` (`e2e_04_raw_m3u8_video_muxed_mp3_and_aes128`)
- **Durum:** **PASS** — **4 alt senaryonun tamamı doğrudan `N_m3u8DL-RE` üzerinden (sıfır `yt-dlp` fallback, `107` canlı progress olayı)** tamamlandı:

| Alt Senaryo | Kaynak `.m3u8` | Seçilen Yol / Bayraklar | Üretilen Dosya & `ffprobe` Özeti |
|---|---|---|---|
| **4a — Master HLS Video (MP4, 480p)** | `https://storage.googleapis.com/shaka-demo-assets/angel-one-hls/hls.m3u8` | `N_m3u8DL-RE -sv res="640x480":for=best -sa best --drop-subtitle all -M format=mp4:muxer=ffmpeg` | `HLS Master Video.mp4` (`10,587,920` B), `60.000s`, `h264 640x480` + `aac 48000Hz` |
| **4b-1 — Ayrı Sesli HLS → MP3** | `https://storage.googleapis.com/shaka-demo-assets/angel-one-hls/hls.m3u8` | `N_m3u8DL-RE -dv .* -sa best` → `ffmpeg -vn -c:a libmp3lame -q:a 2` | `HLS Separate Audio MP3.mp3` (`1,196,541` B), `60.000s`, `mp3 48000Hz` (`159 kbps`) |
| **4b-2 — Tek Parçalı Muxed `.m3u8` → MP3** | `https://test-streams.mux.dev/x36xhzz/url_2/193039199_mp4_h264_aac_ld_7.m3u8` | `N_m3u8DL-RE --auto-select --drop-subtitle all` → `ffmpeg -vn -c:a libmp3lame -q:a 2` | `HLS Muxed MP3.mp3` (`13,797,830` B), `634.205s`, `mp3 44100Hz` (`174 kbps`) |
| **4c — Gerçek AES-128 Şifreli `.m3u8` → MP4** | `https://demo.unified-streaming.com/k8s/features/stable/video/tears-of-steel/tears-of-steel-aes.ism/.m3u8` | `N_m3u8DL-RE -sv res="784x350":for=best -sa best --drop-subtitle all -M format=mp4:muxer=ffmpeg` *(canlı `aes.key` çözümleme)* | `HLS AES-128 Video.mp4` (`86,461,084` B), `734.043s`, `h264 784x350` + `aac 48000Hz` |

---

### Senaryo 5 — Ham `.mpd` (DASH Test Akışı) → `N_m3u8DL-RE` (`e2e_05_raw_mpd_dash`)
- **Durum:** **PASS** *(sıfır `yt-dlp` fallback, `104` canlı progress olayı)*
- **Kaynak URL:** `https://storage.googleapis.com/shaka-demo-assets/angel-one/dash.mpd`
- **Rota:** Rota 1 (`N_m3u8DL-RE -sv best -sa best --drop-subtitle all -M format=mp4:muxer=ffmpeg`)
- **Üretilen Dosya & `ffprobe` Kanıtı:**
  - Dosya: `DASH Angel One.mp4` (`12,261,817` bayt)
  - `format`: `mov,mp4,m4a,3gp,3g2,mj2`, `duration`: `60.021333s`
  - Video akışı: `h264`, `720x576`, `1,502,084 bps`
  - Ses akışı: `aac`, `48000 Hz`, `126,525 bps`

---

### Senaryo 6 — Akışta Olmayan Yüksek Çözünürlük Seçimi (`1080p`) (`e2e_06_higher_resolution_fallback`)
- **Durum:** **PASS** — Hem Rota 1 (`N_m3u8DL-RE` HLS + DASH, sıfır fallback) hem Rota 2 (`yt-dlp` max 720p YouTube) hata vermeden en yakın uygun akışla indi:

| Alt Senaryo | Kaynak | İstenen Kalite | Otomatik Seçilen En Yakın Akış | `ffprobe` Kanıtı |
|---|---|---|---|---|
| **6a — HLS (max 576p)** | `angel-one-hls/hls.m3u8` | `1080p` | `N_m3u8DL-RE` `meta.json` → `-sv res="768x576":for=best` | `13,690,954` B, `60.000s`, `h264 768x576` + `aac` |
| **6b — DASH (max 576p)** | `angel-one/dash.mpd` | `1080p` | `N_m3u8DL-RE` `meta.json` → `-sv res="720x576":for=best` | `12,261,817` B, `60.021s`, `h264 720x576` + `aac` |
| **6c — YouTube (max 720p)** | `https://www.youtube.com/watch?v=EngW7tLk6R8` | `1080p` | `yt-dlp -f bv*[height<=1080]+ba/...` → `1280x720` | `789,000` B, `5.376s`, `av1 1280x720` + `aac` |

---

### Senaryo 7 — Duraklat → Devam Et & Uygulama Yeniden Başlatma Kurtarması (`e2e_07_pause_and_resume`)
- **Durum:** **PASS**
- **7a — Rota 2 (`yt-dlp`) Duraklat → Devam Et:**
  - Kaynak: `https://test-videos.co.uk/vids/bigbuckbunny/mp4/h264/1080/Big_Buck_Bunny_1080_10s_30MB.mp4` (`2 MB/s` hız sınırı)
  - Duraklatma anı: `%18.88` (`5,796,508` / `30,704,510` bayt); `work_dir/out/media.mp4.part` (`5,796,508` bayt) diskte korundu; `ps` taraması boş (yetim süreç yok).
  - Devam sonrası: `--continue` ile kaldığı yerden (`5,796,508` bayt) sürdürdü, bozulmadan tamamlandı (`30,704,510` bayt) ve `work_dir` silindi.
  - `ffprobe`: `mov,mp4,m4a,3gp,3g2,mj2`, `duration=10.000000s`, `h264 1920x1080`.
- **7b — Rota 1 (`N_m3u8DL-RE` AES-128) Kapanış & Yeniden Başlatma Kurtarması (`Database::open_and_recover`):**
  - `%7.61` ilerlemede kapanış/çökme simüle edildi (`ps` yetim süreç yok), veritabanı `Database::open_and_recover` ile yeniden açıldı → `1` yarım kalan iş otomatik `Duraklatıldı` durumuna geçti ve `work_dir/tmp` segmentleri korundu.
  - Yeni orkestratör örneğiyle `resume_job` çağrıldı → doğrudan `N_m3u8DL-RE` (sıfır fallback) ile tamamlandı (`86,461,084` bayt).
  - `ffprobe`: `mov,mp4,m4a,3gp,3g2,mj2`, `duration=734.042667s`, `h264 784x350` + `aac 48000Hz`.

---

### Senaryo 8 — İptal → Alt Süreç Grubu Kapanışı (`ps` Kanıtı) ve `work_dir` Silinmesi (`e2e_08_cancel_kills_process_group_and_deletes_work_dir`)
- **Durum:** **PASS**
- **8a — Rota 2 (`yt-dlp` PyInstaller 2 süreçli grup):**
  - İptal öncesi canlı `ps -eo pid,ppid,pgid,stat,comm,args` çıktısı:
    ```text
    19400   19395   19400 S    yt-dlp  /home/halil/.local/share/damla/bin/yt-dlp ...
    19404   19400   19400 S    yt-dlp  /home/halil/.local/share/damla/bin/yt-dlp ...
    ```
    *(Ebeveyn ve çocuk süreçlerin tamamı `CommandExt::process_group(0)` sayesinde aynı `PGID=19400` altında.)*
  - `cancel_job` sonrası: durum `Failed` (`"İndirme iptal edildi."`), `ps` taraması **boş (`''`)**, `processes.active_count() == 0`, `work_dir` diskten tamamen silindi.
- **8b — Rota 1 (`N_m3u8DL-RE`):**
  - İptal öncesi canlı `ps` çıktısı:
    ```text
    19438   19395   19438 Sl   N_m3u8DL-RE  /home/halil/.local/share/damla/bin/N_m3u8DL-RE ...
    ```
  - `cancel_job` sonrası: `ps` taraması **boş (`''`)**, `processes.active_count() == 0`, `work_dir` diskten tamamen silindi, hedef indirme klasörü tamamen boş.

---

### Senaryo 9 — Geçersiz Link ve Ulaşılamayan Adresler (`e2e_09_invalid_and_unreachable_urls`)
- **Durum:** **PASS** — Tüm hata mesajları jargonsuz sade Türkçedir; hedef klasörde sıfır dosya oluşmuştur:

| Test Girdisi | Sonuç Mesajı (Kullanıcı Kartı) | Jargon Kontrolü | Hedef Klasör |
|---|---|---|---|
| `""`, `"merhaba-dunya"`, `"ftp://example.com/video.mp4"` | `"Geçerli bir bağlantı girin."` | 0 yasaklı terim | 0 dosya |
| `"https://damla-unreachable-host.invalid/video.mp4"` | `"İnternet bağlantısı kesildi. Tekrar deneyebilirsiniz."` | 0 yasaklı terim | 0 dosya |
| `"http://127.0.0.1:1/nonexistent.m3u8"` | `"İnternet bağlantısı kesildi. Tekrar deneyebilirsiniz."` | 0 yasaklı terim | 0 dosya |
| `"https://media.w3.org/2010/05/sintel/does-not-exist-404.mp4"` | `"Bu bağlantıdaki medya indirilemiyor."` | 0 yasaklı terim | 0 dosya |

---

## 3. Faz A4 Ek Denetim ve Doğrulama Kapısı Kanıtları

- **Statik Güvenlik / Yasak Taramaları:**
  - `PR_SET_PDEATHSIG`: **0 eşleşme**
  - `--cookies-from-browser`: kodda yalnızca yasak doğrulama testinde; argüman üreticisinde **0 kullanım**
  - `#![forbid(unsafe_code)]`: tüm crate ve modüllerde etkin; `unsafe` yalnızca `crates/damla-app/src/platform_process.rs` içinde
  - `ui/src` ve `ui/index.html` AI-Slop & 15 yasaklı teknik jargon `grep`: **0 eşleşme**
- **Windows Koşullu Derleme (`#[cfg(windows)]`) Denetimi:**
  - `platform_process.rs`: `CREATE_NO_WINDOW` + `CreateJobObjectW` + `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` + `AssignProcessToJobObject` + `TerminateJobObject` + `CloseHandle` + `tokio::signal::ctrl_c()` doğrulandı.
  - `paths.rs`: `%LOCALAPPDATA%\Damla` çözümleyici ve `.exe` uzantı eklentisi birim testleriyle doğrulandı.
  - `tools/fs_atomic.rs` ve `engine/fs_output.rs`: Windows AV kilit kodları (`5 | 32 | 33`), `ERROR_NOT_SAME_DEVICE (17)` çapraz disk yedeklemesi ve Windows ayrılmış dosya adları (`CON`, `NUL`, ...) birim testleriyle doğrulandı.
  - `tools/mod.rs`: `TargetPlatform::WindowsX64` (`yt-dlp.exe`, `deno-x86_64-pc-windows-msvc.zip` + PowerShell `Get-FileHash`, `N_m3u8DL-RE` `win-x64` `.zip`, `ffmpeg` `win64-gpl.zip`) mock uçtan uca testi geçti.
- **Zorunlu Doğrulama Kapısı:**
  - `cargo fmt --all -- --check` → **0 fark**
  - `cargo test --workspace` → **tüm birim ve entegrasyon testleri PASS (0 hata)**
  - `cargo clippy --workspace --all-targets -- -D warnings` → **0 hata, 0 uyarı**
  - `cd ui && npx tsc --noEmit && npm run build` → **0 hata, 0 uyarı**
