# Damla — Teknik Sözleşme (`SPEC.md`)

**Sürüm Tarihi:** 29 Aralık 2026  
**Hedef Platformlar:** Linux (`x86_64-unknown-linux-gnu`) ve Windows (`x86_64-pc-windows-msvc`)  
**Hedef Kitle:** Teknik bilgisi olmayan son kullanıcılar için tek tıkla çalışan, en yüksek başarı oranlı, sıfır jargonlu ve AI-slop olmayan masaüstü video/ses indirici.

---

## 1. Mimari ve Teknoloji Yığını

### 1.1 Workspace ve Dizin Yapısı
Depo yalnızca 3 temiz Rust crate'i ve 1 frontend klasörü üzerine kurulur:
- `crates/damla-shared`: Platformdan bağımsız veri modelleri, indirme durumları, ayarlar şeması, Türkçe hata sözlüğü, progress parser ve paylaşılan doğrulama yardımcıları (`#![forbid(unsafe_code)]`).
- `crates/damla-app`: Tauri v2 masaüstü uygulaması, süreç izolasyonu (`platform_process`), SQLite katmanı, 4 yönetilen araç bootstrap/güncelleyici, kuyruk yöneticisi ve Rota 1 / Rota 2 indirme motoru sarmalayıcıları (`#![forbid(unsafe_code)]`, yalnızca `platform_process` modülü hariç).
- `crates/damla-bridge` *(Faz B1)*: Tarayıcı Native Messaging protokolü için portsuz köprü ikilisi (`#![forbid(unsafe_code)]`).
- `ui/`: Frontend uygulaması (React 19 + TypeScript + Vite + Tailwind CSS v4 + `lucide-react`).
- `extension/` *(Faz B2)*: Chrome Web Store 2026 uyumlu Manifest V3 tarayıcı eklentisi.
- `installer/` *(Faz B2)*: Windows Inno Setup betiği (`installer/damla.iss`).
- `docs/`: `SPEC.md`, `PHASES.md`, `AUDIT_CHECKLIST.md`, `VERIFIED_FLAGS.md` *(Faz A2'de gerçek `--help` çıktılarıyla üretilir)*.

### 1.2 Sabit Teknoloji Seçimleri
- **Masaüstü Çatısı:** Kararlı **Tauri v2 (`2.13.x`)** — `v3-alpha` veya kararsız sürümler yasaktır.
- **Rust:** Stable `>= 1.92` (`clippy`, `rustfmt` zorunlu).
- **Frontend:** React 19, TypeScript (strict), Vite, Tailwind CSS v4, `lucide-react`, Node.js `>= 22.12.0` LTS.
- **Veritabanı:** SQLite (`WAL` modu, `foreign_keys = ON`, `busy_timeout`), tüm erişimler yalnızca `tokio::task::spawn_blocking` içinde.
- **Kural:** Özel HLS/DASH/AES/Range/Regülatör indirme motoru **yazılmaz**. Hiçbir crate/npm sürümü veya CLI bayrağı tahmin edilmez.

---

## 2. Veri, Araç ve İndirme Dizinleri

| Amaç | Linux (`x86_64`) | Windows (`x64`) |
|---|---|---|
| Uygulama Veri Kökü | `$XDG_DATA_HOME/damla` (varsayılan `~/.local/share/damla`) | `%LOCALAPPDATA%\Damla` |
| Yönetilen Araçlar (`bin`) | `$XDG_DATA_HOME/damla/bin` | `%LOCALAPPDATA%\Damla\bin` |
| SQLite Veritabanı | `$XDG_DATA_HOME/damla/damla.db` | `%LOCALAPPDATA%\Damla\damla.db` |
| Tanılama Günlüğü | `$XDG_DATA_HOME/damla/app.log` | `%LOCALAPPDATA%\Damla\app.log` |
| Geçici Çalışma Klasörleri | `$XDG_DATA_HOME/damla/work/<job_id>` | `%LOCALAPPDATA%\Damla\work\<job_id>` |
| Varsayılan İndirme Klasörü | OS standart İndirilenler (`dirs::download_dir()`) | OS standart İndirilenler (`dirs::download_dir()`) |

- `dirs::download_dir()` `None` dönerse kullanıcı ev dizini altındaki `Downloads` / `İndirilenler` veya ev dizini güvenli yedek olarak seçilir ve klasör otomatik oluşturulur.
- Kullanıcı, Ayarlar ekranından varsayılan indirme klasörünü değiştirebilir.

---

## 3. Otomatik Yönetilen 4 Araç (Bootstrap & Güncelleyici)

### 3.1 Genel Kurulum ve Güvenlik İlkeleri
- Dört araç (ve bunların bağımlılıkları) kurulum paketlerine (`.AppImage`, `.deb`, Windows installer) **gömülmez**.
- İlk açılışta (veya eksiklik tespitinde) uygulama tarafından HTTPS üzerinden indirilir ve kurulum öncesi **SHA-256** doğrulamasından geçirilir. Hash eşleşmezse geçici dosya derhal silinir.
- Arşiv (`.zip`, `.tar.gz`, `.tar.xz`) içindeki ikili dosyalar sabit klasör adına bağlı kalmadan **dosya adına göre özyinelemeli (recursive)** olarak aranır. Arşiv açımında `..` veya mutlak yol içeren girişler (path traversal) kesinlikle reddedilir.
- Yazma güvenliği: İndirilen veya çıkarılan her ikili önce hedef dizinde `.tmp` uzantısıyla yazılır, ardından atomik `rename` ile son adına taşınır. Windows'ta antivirüs/dizinleyici kilitlerine karşı üstel geri çekilmeli (exponential backoff) rename yeniden denemesi uygulanır.
- Unix (Linux) sistemlerinde kurulan her çalıştırılabilir ikiliye `chmod 0o755` uygulanır.
- `yt-dlp` ve `N_m3u8DL-RE` sarmalayıcıları yazılmadan önce kurulu gerçek ikililer `--help` ile sorgulanıp kullanılan tüm bayraklar `docs/VERIFIED_FLAGS.md` dosyasına kaydedilir.

### 3.2 Araç Bazlı Kaynak ve Doğrulama Sözleşmesi

1. **`yt-dlp`**
   - **Varlıklar:** Linux için `yt-dlp_linux`, Windows için `yt-dlp.exe`; doğrulama dosyası `SHA2-256SUMS`.
   - **Yasak:** `yt-dlp -U` / `--update` **kesinlikle yasaktır**.
   - **Kendi Rust Güncelleyicimiz:**
     - Günde en fazla **1 kez** arka planda (veya kullanıcı Ayarlar → *Araçları Güncelle* dediğinde) yeni sürüm kontrolü yapar.
     - İndirilen yeni dosya `.tmp` olarak yazılır, `SHA2-256SUMS` ile doğrulanır, Unix'te `0o755` verilir.
     - Canlıya almadan önce yeni ikili üzerinde `<yeni_tmp> --version` duman testi çalıştırılır.
     - Mevcut çalışan ikili `.bak` olarak yedeklenir, yeni ikili atomik olarak yerine taşınır; herhangi bir adımda hata olursa `.bak` dosyasından otomatik **rollback** yapılır.

2. **`deno`** *(2026 YouTube JS çözümlemesi için zorunlu — `denort` değil, tam `deno` ikilisi)*
   - **Varlıklar:**
     - Linux: `deno-x86_64-unknown-linux-gnu.zip` + `deno-x86_64-unknown-linux-gnu.zip.sha256sum`
     - Windows: `deno-x86_64-pc-windows-msvc.zip` + `deno-x86_64-pc-windows-msvc.zip.sha256sum`
   - **Checksum Ayrıştırıcı Sözleşmesi (Unit Test Zorunlu):**
     - Hem Unix formatını (`<64-hex>  <dosya>` veya `<64-hex> *<dosya>`) hem de Windows PowerShell `Get-FileHash` çıktısını (`Hash : <64-hex>`, büyük/küçük harf ve fazla boşluk toleranslı) destekler.
     - Ayrıştırılan özetin tam olarak 64 ASCII onaltılık karakter (`[0-9a-fA-F]{64}`) olduğu zorunlu olarak doğrulanır; kısa, uzun veya geçersiz özetler hata verir.

3. **`N_m3u8DL-RE`** *(MIT lisanslı, .NET Native AOT)*
   - **Kaynak:** GitHub Releases API — `https://api.github.com/repos/nilaoda/N_m3u8DL-RE/releases/latest` (geçerli `User-Agent` başlığı ile).
   - **Varlık Seçimi:**
     - Linux: Dosya adında `linux-x64` ve `.tar.gz` geçen varlık (`musl`, `arm64`, `aarch64`, `android` içerenler kesinlikle dışlanır).
     - Windows: Dosya adında `win-x64` ve `.zip` geçen varlık (`arm64` dışlanır).
   - **Doğrulama:** GitHub API asset nesnesindeki `digest` alanından (`sha256:<64-hex>`) özet ayrıştırılır ve indirilen arşiv SHA-256 ile doğrulanır. `digest` alanı yoksa veya geçersizse kurulum reddedilir.

4. **`ffmpeg` + `ffprobe`**
   - **Kaynak:** `yt-dlp/FFmpeg-Builds` `latest` sürümü.
   - **Varlıklar:**
     - Linux: `linux64-gpl.tar.xz` + `checksums.sha256`
     - Windows: `win64-gpl.zip` + `checksums.sha256`
   - **Çıkarma:** Arşiv içinden hem `ffmpeg` hem `ffprobe` (Windows'ta `.exe`) dosya adına göre özyinelemeli bulunup `bin/` dizinine `.tmp` → atomik rename ile kurulur.

---

## 4. Alt Süreç İzolasyonu, Bellek Güvenliği ve Veritabanı

### 4.1 Bellek Güvenliği
- Workspace genelinde tüm crate'lerde `#![forbid(unsafe_code)]` uygulanır.
- Yalnızca `crates/damla-app` içindeki `platform_process` modülü (OS süreç grubu / Win32 Job Object çağrıları için) sınırlı ve denetlenmiş şekilde `unsafe` kullanabilir.

### 4.2 Alt Süreç İzolasyonu (`platform_process`)
- **Ortak:** Başlatılan her alt süreçte `stdin(Stdio::null())` zorunludur (etkileşimli istemlerde donmayı önler).
- **Linux:**
  - `std::os::unix::process::CommandExt::process_group(0)` ile her alt süreç kendi process group lideri olarak başlatılır (`pgid == child.id()`).
  - Süreç tutacağının `Drop` uygulamasında, uygulama kapanışında ve `SIGINT`/`SIGTERM` sinyal yakalayıcısında tüm süreç grubuna önce `killpg(pgid, SIGTERM)` gönderilir, en fazla **2 saniye** zarif kapanma beklenir, hâlâ hayattaysa `killpg(pgid, SIGKILL)` ile zorla sonlandırılır.
  - **Tokio worker thread'lerinden `PR_SET_PDEATHSIG` çağrısı KESİNLİKLE YASAKTIR.**
- **Windows:**
  - Süreç `CREATE_NO_WINDOW` (`0x08000000`) bayrağıyla başlatılır.
  - Süreç bir Win32 Job Object'e (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) bağlanır; böylece iptal, kapanış veya ana süreç çökmesinde tüm alt süreç ağacı anında temizlenir.

### 4.3 SQLite ve Eşzamanlılık
- Veritabanı `WAL` günlüğü ve makul `busy_timeout` ile açılır.
- **Tüm SQLite okuma/yazma işlemleri yalnızca `tokio::task::spawn_blocking` içinde yürütülür.** Async Tokio worker thread'lerinde doğrudan bloklayıcı DB çağrısı yapılamaz.
- Başlangıç kurtarması: Uygulama her açıldığında veritabanında aktif durumda kalmış (`Hazırlanıyor`, `İndiriliyor`, `Birleştiriliyor`) kayıtlar otomatik olarak `Duraklatıldı` durumuna geçirilir ve `work_dir` klasörleri korunur.

---

## 5. Yönlendirme, Kuyruk Yönetimi ve Sessiz Kurtarma

### 5.1 Kuyruk ve Ön Kontroller
- **Eşzamanlılık Sınırı:** Aynı anda en fazla **2** aktif indirme çalışır; 3. ve sonraki işler `Sırada` durumunda bekler, aktif bir iş bittiğinde veya duraklatıldığında sıradaki iş otomatik başlar.
- **Disk Alanı Kontrolü:** Her indirme başlatılmadan önce hedef indirme klasörünün bulunduğu dosya sisteminde en az **200 MB** boş alan bulunduğu doğrulanır. Alan yetersizse iş başlatılmaz ve kullanıcıya sade Türkçe uyarı verilir.

### 5.2 Rota Seçimi

#### Rota 1 — Akış Manifestleri (`N_m3u8DL-RE`)
- **Tetikleyici:** `.m3u8`, `.mpd`, `.ism` bağlantıları veya tarayıcı köprüsünden gelen `blob:` / inline manifest içerikleri.
- **Zorunlu Temel Bayraklar** *(Faz A2'de `--help` ile doğrulanır)*:
  - `--no-config`
  - `--no-ansi-color`
  - `--ui-language en-US`
  - `--disable-update-check`
  - `--no-log`
  - `--ffmpeg-binary-path <ffmpeg_tam_yolu>`
  - `--tmp-dir <work_dir>/tmp`
  - `--save-dir <work_dir>/out`
  - `--save-name media`
  - `--check-segments-count`
  - `-mt`
  - `stdin(Stdio::null())`
- **Girdi ve Başlıklar:**
  - `blob:` / inline manifest ise manifest içeriği `<work_dir>/input.m3u8` (veya `.mpd`) geçici dosyasına yazılır ve çözümlenecek kaynak kök adresi `--base-url <base_url>` ile verilir.
  - Gerekli HTTP başlıkları (`Referer`, `Origin`, `User-Agent`, `Cookie` vb. — yalnızca eklenti isteğinden gelen oturum bağlamı) `-H "Ad: Değer"` biçiminde aktarılır.
  - Altyazı ayarı **Kapalı** ise `--drop-subtitle all` eklenir.
- **Özel Çözünürlük Seçimi (`1080p` / `720p` / `480p`):**
  - Önce `--skip-download --write-meta-json true --auto-select --no-config` çalıştırılarak `<work_dir>/meta.json` elde edilir.
  - `meta.json` içindeki video akışları incelenerek `height <= hedef` koşulunu sağlayan **en yüksek mevcut çözünürlük** seçilir; hedefe uyan akış bulunamazsa `best` ile devam edilir.
- **Ses (MP3) Modu:**
  - `meta.json` analiz edilir:
    - Ayrı ses akışı mevcutsa `-dv ".*" -sa best` ile yalnızca en iyi ses akışı indirilir ve `ffmpeg -vn -c:a libmp3lame -q:a 2` ile MP3'e dönüştürülür.
    - Tek parçalı birleşik (muxed) `.m3u8` akışıysa (ayrı ses akışı yoksa) `--auto-select` ile indirilir, ardından `ffmpeg -vn -c:a libmp3lame -q:a 2` ile ses çıkarılır.
- **Sessiz Fallback:**
  - `N_m3u8DL-RE` başarısız olursa — **DRM koruması tespit edilen durumlar hariç** — yalnızca elimizde geçerli bir `http://` veya `https://` URL (`source_url` veya `page_url`) varsa sessizce **Rota 2 (`yt-dlp`)** denenir.
  - Geçerli bir `http(s)://` bağlantısı olmayan saf yerel `blob:` dosyası kesinlikle `yt-dlp`'ye gönderilmez.

#### Rota 2 — Web Siteleri ve Doğrudan Medya (`yt-dlp`)
- **Tetikleyici:** Genel video/ses siteleri, doğrudan medya bağlantıları ve Rota 1'den geçerli `http(s)://` fallback'leri.
- **Zorunlu Temel Bayraklar** *(Faz A2'de `--help` ile doğrulanır)*:
  - `--ignore-config`
  - `--js-runtimes deno:<deno_tam_yolu>`
  - `--ffmpeg-location <bin_dizini>`
  - `--continue`
  - `--newline`
  - `--no-playlist`
  - `--windows-filenames`
  - `--no-overwrites`
  - `--progress-delta 0.2`
  - `--print "before_dl:META|%(title)s|%(thumbnail)s|%(duration)s"`
  - `--progress-template "download:PROG|%(progress.status)s|%(progress.downloaded_bytes)s|%(progress.total_bytes)s|%(progress.total_bytes_estimate)s|%(progress.speed)s|%(progress.eta)s"`
  - `--print-to-file after_move:filepath <work_dir>/final_path.txt`
  - `-o "<work_dir>/out/media.%(ext)s"` *(mutlaka uzantı şablonlu)*
  - `stdin(Stdio::null())`
- **Ön Temizlik Zorunluluğu:** Her `yt-dlp` başlatması öncesinde `<work_dir>/final_path.txt` dosyası varsa **mutlaka silinir**; böylece önceki çalışmadan kalma bayat dosya yolu asla okunmaz.
- **Yasak Bayrak:** `--cookies-from-browser chrome` / `edge` (ve tarayıcı profilinden çerez çekimi) **kesinlikle yasaktır**.
- **Sessiz 403 / WAF / Bot Kurtarma:** HTTP 403, WAF veya bot doğrulama engeli tespit edildiğinde kullanıcıya hata göstermeden önce sessizce `--impersonate chrome` bayrağıyla tekrar denenir.

### 5.3 Ortak Çıkış, Doğrulama ve Yaşam Döngüsü Garantileri
1. **FFmpeg Otomatik Yeniden Kodlama Kurtarması:** Kapsayıcı dönüştürme veya birleştirmede `-c copy` başarısız olursa otomatik olarak uyumlu H.264/AAC yeniden kodlaması (`-c:v libx264 -c:a aac -movflags +faststart`) uygulanır.
2. **Zorunlu `ffprobe` Doğrulaması:** İndirme tamamlanmadan önce çıktı dosyası `ffprobe` ile denetlenir (dosya mevcut, boyut `> 0`, beklenen video/ses akışı geçerli). Doğrulamadan geçmeyen dosya asla `Tamamlandı` sayılmaz.
3. **Atomik Benzersiz Dosya Adı:** Hedef klasörde çakışmayan nihai dosya adı (`Başlık.mp4`, `Başlık (2).mp4`, ...) `OpenOptions::create_new(true)` ile yarış koşulsuz olarak ayrılır; ardından çıktı dosyası hedefe taşınır (aynı diskte atomik rename + AV retry; farklı disk bölümlerinde güvenli kopya + rename).
4. **Duraklat / Devam / İptal / Retry Kuralları:**
   - **Duraklat:** Alt süreç grubu temiz sonlandırılır, `work_dir` korunur, durum `Duraklatıldı` yapılır.
   - **Devam:** Mevcut `work_dir` üzerinden indirme kaldığı yerden sürdürülür.
   - **İptal:** Alt süreç grubu temiz sonlandırılır, `work_dir` diskten tamamen silinir.
   - **Yeniden Dene (Retry):** Eğer `work_dir` mevcut değilse kayıtlı ilerleme yüzdesi ve indirilen bayt değeri mutlaka `0`'a sıfırlanır.
5. **Monoton ve Paniksiz Progress Parser:** Alt süreçlerden gelen her satır paniksiz ayrıştırılır (bozuk metin, `NA`, taşma, geçersiz UTF-8 tolere edilir). Aynı aşamada yüzde `[0.0, 100.0]` aralığında tutulur ve geriye doğru zıplamaz.
6. **Türkçe Hata Sözlüğü ve Günlükleme:** Ham teknik çıktılar (`stderr`, çıkış kodları, komut satırları — gizli başlık değerleri maskelenerek) yalnızca `app.log` dosyasına yazılır. Kullanıcıya her zaman kısa, anlaşılır Türkçe hata mesajı gösterilir (ör. *"Bu içerik koruma nedeniyle indirilemiyor."*, *"İnternet bağlantısı kesildi. Tekrar deneyebilirsiniz."*, *"Diskte yeterli boş alan yok."*).

---

## 6. Anti-AI-Slop, Ultra Sade Arayüz Sözleşmesi

Damla'nın arayüzü **native masaüstü estetiğini** (GNOME / Windows 11 / Linear sadeliği) benimser. Bir web reklam sayfası gibi değil, sessiz ve güvenilir bir işletim sistemi yardımcı aracı gibi görünür.

### 6.1 Kesin Renk Paleti

| Rol | Açık Tema (Varsayılan) | Koyu Tema (İsteğe Bağlı) |
|---|---|---|
| Zemin (Background) | `#FAFAFA` | `#111214` |
| Yüzey (Surface) | `#FFFFFF` | `#181A1D` |
| İnce 1px Kenarlık (Border) | `#E5E7EB` | `#2A2D32` |
| Ana Metin (Primary Text) | `#111827` | `#F3F4F6` |
| İkincil Metin (Secondary Text) | `#6B7280` | `#9CA3AF` |
| Tek Vurgu Rengi (Accent)* | `#2563EB` | `#3B82F6` |
| Hata (Error) | `#DC2626` | `#DC2626` *(metin/ikonlarda kontrast uyumlu)* |
| Başarı (Success) | `#16A34A` | `#16A34A` *(metin/ikonlarda kontrast uyumlu)* |

*\*Tek Vurgu Rengi yalnızca ana **`İndir`** düğmesinde ve ince ilerleme çubuğunda kullanılır.*

### 6.2 Anti-AI-Slop Kesin Yasaklar
Aşağıdakilerin tamamı CSS, Tailwind ve JSX kodlarında **kesinlikle yasaktır**:
- Dekoratif gradyanlar (`bg-gradient-`, `linear-gradient`, `radial-gradient`)
- Glassmorphism (`backdrop-blur`)
- Neon, mor, pembe veya turkuaz parlama efektleri (`purple`, `violet`, `fuchsia`, `indigo`, `cyan`, renkli `shadow-*`)
- Büyük pazarlama/hero başlıkları, sloganlar, alt başlıklar, rozetler, sekmeler, sahte istatistik kutuları
- Emoji ikonları *(yalnızca tek çizgi kalınlığında `lucide-react` ikonları kullanılır)*
- `animate-bounce` ve `animate-pulse` *(yalnızca sakin yükleme çubuğu hariç)*
- `rounded-lg` üstünde abartılı köşe yuvarlatmaları

### 6.3 Tipografi ve Yerleşim
- **Font:** Sistem fontu (`system-ui, -apple-system, "Segoe UI", sans-serif`).
- **Sayısal Hizalama:** Yüzde, hız, kalan süre ve boyut gibi tüm sayısal değerlerde `tabular-nums` zorunludur.
- **Yerleşim:** Tek sütun, maksimum genişlik **`680px`**, yatayda ortalı, bol beyaz alan, düz yüzeyler, `1px` sade kenarlıklar, en fazla `rounded-lg` köşe yarıçapı.

### 6.4 Bileşen Bazlı Arayüz Sözleşmesi
1. **Üst Bar (Tam `48px` yükseklik):**
   - Solda düz metin **`Damla`**.
   - Sağda tek bir sade **Ayarlar** ikonu.
   - Slogan, alt başlık, rozet, sekme, istatistik **YOK**.
2. **Akıllı Pano Öneri Bandı:**
   - Sürekli arka plan zamanlayıcısı/polling **YOK**.
   - Yalnızca pencere odaklandığında (`focus` ve `visibilitychange` olaylarında) `capabilities/default.json` içindeki `clipboard-manager:allow-read-text` yetkisiyle pano okunur (Wayland uyumlu).
   - Geçerli bir medya/sayfa bağlantısı algılanırsa giriş kutusunun hemen üstünde tek satırlık sade öneri bandı görünür (tek tıkla kullan veya kapat).
3. **Giriş Alanı:**
   - Tek temiz bağlantı giriş kutusu.
   - Altında tek satırda:
     - Kompakt biçim seçici: **`[ Video (MP4) | Ses (MP3) ]`**
     - Kompakt kalite seçici: **`En İyi`** / **`1080p`** / **`720p`** / **`480p`** *(Ses seçildiğinde gizli veya pasif)*
     - Tek sade mavi **`İndir`** butonu.
4. **İndirme Listesi:**
   - **Boş Durum:** Yalnızca 1 satır sakin metin: *"İndirmek için bir video bağlantısı yapıştırın."* — süslü illüstrasyon, ikon yığını ve kart çerçevesi **YOK**.
   - **Dolu Satırlar:** Her öğede:
     - Küçük `16:9` önizleme görseli
     - Tek satır başlık (`truncate`)
     - İnce **`3px`** ilerleme çubuğu
     - `tabular-nums` yüzde / hız / kalan süre bilgisi
     - Kesin **6 sade durum**: **`Sırada`** · **`Hazırlanıyor`** · **`İndiriliyor`** · **`Birleştiriliyor`** · **`Duraklatıldı`** · **`Tamamlandı`** *(hata durumunda kısa sade Türkçe açıklama + Tekrar Dene)*
     - Minimal ikon butonları: Aktif/duraklatılmışken **Duraklat / Devam** ve **İptal**; tamamlandığında **Oynat** ve **Klasörde Göster**.
5. **Ayarlar (Sade Modal veya Çekmece):**
   - **Tema:** `Sistem` / `Açık` / `Koyu`
   - **İndirme Klasörü:** Geçerli klasör yolu ve değiştirme düğmesi
   - **Hız Sınırı:** `Sınırsız` / `2 MB/s` / `5 MB/s` / `10 MB/s`
   - **Altyazı:** `Kapalı` / `Otomatik (TR+EN)`
   - **Araçları Güncelle:** Arka planda güvenli güncelleme denetimi
   - **Açık Kaynak Lisansları:** Kullanılan açık kaynak projelerin lisans bildirimleri
   - **Tarayıcı Eklentisi** *(Faz B2)*: Köprü kayıt durumu ve tek tık eşleştirme

### 6.5 Ana Arayüz Sıfır Jargon Yasak Listesi
Aşağıdaki terimler ana ekranda, durumlarda, araç ipuçlarında ve hata mesajlarında **asla kullanılmaz**:
`HLS`, `DASH`, `MKV`, `M3U8`, `MPD`, `FFmpeg`, `yt-dlp`, `Deno`, `N_m3u8DL-RE`, `Muxing`, `Sidecar`, `HTTP 206`, `stderr`, `exit code`, `RPS`.

---

## 7. Aşama B — Tarayıcı Köprüsü, Eklenti ve Paketleme

### 7.1 Portsuz Native Messaging Köprüsü (`crates/damla-bridge`)
- **Protokol:** Yerel HTTP/WebSocket portu açılmaz. Standart tarayıcı Native Messaging çerçevelemesi kullanılır: **4-byte little-endian (LE)** uzunluk başlığı + UTF-8 JSON gövdesi.
- **Güvenlik ve Dayanıklılık:**
  - Yanıt boyutu kesin olarak en fazla **`1 MiB`** (`1_048_576` bayt).
  - Bozuk, eksik veya şemaya uymayan JSON girişlerinde süreç asla paniklemez/çökmez; standart `BridgeResponse::Error` nesnesi döndürür.
- **CLI Arayüzü:**
  - `--register`: Desteklenen tarayıcılar için Native Messaging manifest kaydını yapar.
  - `--register-extension <extension_id>`: İzin verilen eklenti kimliğini manifeste yazar.
  - Bilinmeyen herhangi bir bayrakta net yardım metni yazıp sıfır dışı çıkış koduyla sonlanır.
- **Kayıt Doğrulama (`is_registered()`):**
  - Yalnızca manifest/kayıt defteri girişinin varlığına bakmaz; işaret edilen köprü ikilisinin diskte gerçekten var olduğunu doğrular.
  - Windows'ta `canonicalize()` kaynaklı `\\?\` uzun yol öneki temizlenerek manifeste temiz standart yol yazılır.
- **Platform Kayıt Yolları:**
  - **Linux:**
    - `~/.config/google-chrome/NativeMessagingHosts/com.damla.bridge.json`
    - `~/.config/chromium/NativeMessagingHosts/com.damla.bridge.json`
    - `~/.config/microsoft-edge/NativeMessagingHosts/com.damla.bridge.json`
    - `~/.config/BraveSoftware/Brave-Browser/NativeMessagingHosts/com.damla.bridge.json`
  - **Windows:** `HKCU` altında Chrome / Edge / Brave `NativeMessagingHosts\com.damla.bridge` kayıt defteri anahtarları (manifest yolu `%LOCALAPPDATA%\Damla\com.damla.bridge.json`).
- **Uygulama Uyandırma:** Masaüstü uygulaması kapalıysa `Damla --bridge-wakeup` komutuyla uyandırılır ve aktarılan iş doğrudan kuyruğa alınır.

### 7.2 Tarayıcı Eklentisi (`extension/` — CWS 2026 Uyumlu MV3)
- **Politika Uyumu:** Chrome Web Store 2026 politikası gereği YouTube alan adları (`youtube.com`, `youtu.be`, `googlevideo.com` vb.) kesinlikle hariç tutulur.
- **Durum Yönetimi:** Geçici tespit listesi yalnızca `chrome.storage.session` içinde tutulur.
- **Arayüz:** Popup tek ana videoyu ve tek **`İndir`** düğmesini gösterir; çift tık kilidi (in-flight lock) ile aynı gönderimin yinelenmesi engellenir. Anti-AI-Slop ve sıfır jargon kuralları eklenti popup'ı için de aynen geçerlidir.

### 7.3 Paketleme ve CI/CD
- **Linux Paketleri:** `.AppImage` ve `.deb` (Tauri bundler).
- **Windows Kurulum Paketi:** `installer/damla.iss` (Inno Setup).
- **CI/CD İş Akışları:**
  - `.github/workflows/ci.yml`: Linux ve Windows üzerinde `cargo test`, `cargo clippy -D warnings`, `ui` `tsc --noEmit` + `npm run build` ve sözleşme/jargon/anti-slop kontrolleri.
  - `.github/workflows/release.yml`: Sürüm etiketiyle Linux (`.AppImage`, `.deb`) ve Windows (Inno Setup `.exe`) paketlerini üretip yayınlar.
