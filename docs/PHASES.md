# Damla — Faz Planı ve Kabul Kriterleri (`PHASES.md`)

Proje **Aşama A** (A1–A4: çekirdek masaüstü uygulaması) ve **Aşama B** (B1–B2: tarayıcı köprüsü, eklenti ve dağıtım) olmak üzere **6 sıralı fazda** geliştirilir.

> **Evrensel Faz Kapısı:** Her faz tamamlanmadan önce aşağıdaki üç doğrulama komutu sıfır hata ve sıfır uyarıyla geçmelidir:
> ```bash
> cargo test --workspace
> cargo clippy --workspace --all-targets -- -D warnings
> cd ui && npx tsc --noEmit && npm run build
> ```

---

## Faz A1 — Workspace İskeleti, Süreç İzolasyonu, SQLite ve Araç Yönetimi

### Kapsam
- Cargo workspace (`crates/damla-shared`, `crates/damla-app`) ve kararlı **Tauri v2 (`2.13.x`)** iskeleti.
- `ui/` altında React 19 + TypeScript + Vite + Tailwind CSS v4 + `lucide-react` temel kurulumu.
- Tüm workspace'te `#![forbid(unsafe_code)]` (yalnızca `platform_process` hariç).
- Platform dizin çözümleyici (Linux `$XDG_DATA_HOME/damla`, Windows `%LOCALAPPDATA%\Damla`, `dirs::download_dir()`).
- `platform_process` modülü:
  - Linux: `CommandExt::process_group(0)` + `Drop`/kapanış/`SIGINT`/`SIGTERM` yakalayıcısında `killpg(SIGTERM → 2s → SIGKILL)` (`PR_SET_PDEATHSIG` yasak).
  - Windows: Job Object (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) + `CREATE_NO_WINDOW`.
  - Her iki platformda `stdin(Stdio::null())`.
- SQLite katmanı (`WAL`, şema migration, tüm erişimler `tokio::task::spawn_blocking` içinde, başlangıçta yarım kalan işleri `Duraklatıldı` yapma ve `work_dir` koruma).
- 4 yönetilen araç bootstrap indiricisi (`yt-dlp`, tam `deno`, `N_m3u8DL-RE`, `ffmpeg`+`ffprobe`):
  - SHA-256 doğrulama (Deno için Unix + Windows PowerShell `Get-FileHash` ayrıştırıcısı ve 64-hex kontrolü).
  - `N_m3u8DL-RE` GitHub `releases/latest` varlık seçimi (`linux-x64`+`.tar.gz` hariç `musl`/`arm64`/`android`, `win-x64`+`.zip`) ve asset `digest` (`sha256:...`) doğrulaması.
  - Özyinelemeli güvenli arşiv çıkarma (path traversal korumalı), `.tmp` → atomik rename (AV retry), Unix `chmod 0o755`.
  - `yt-dlp` için günde en fazla 1 kez çalışan, `--version` duman testli ve `.bak` rollback'li Rust güncelleyicisi (`yt-dlp -U` yasak).

### Kesin Kabul Kriterleri
- [ ] `crates/damla-shared` ve `crates/damla-app` derleniyor, `ui/` temiz kurulup build alıyor.
- [ ] `platform_process` alt süreç grubu sonlandırma (SIGTERM → SIGKILL) testleri geçiyor ve kodda `PR_SET_PDEATHSIG` geçmiyor.
- [ ] Deno checksum ayrıştırıcısı hem Unix hem Windows PowerShell `Get-FileHash` biçimleri ile bozuk/eksik hash örnekleri için unit testlerden geçiyor.
- [ ] `N_m3u8DL-RE` varlık seçici ve `digest` doğrulayıcı unit testleri (`musl`/`arm64`/`android` elemesi dahil) geçiyor.
- [ ] Arşiv özyinelemeli çıkarma + path traversal reddi + `.tmp` atomik rename + `.bak` rollback unit testleri geçiyor.
- [ ] SQLite açılış kurtarma testi (aktif iş → `Duraklatıldı`, `work_dir` korunur) ve `spawn_blocking` izolasyonu doğrulanıyor.
- [ ] Evrensel faz kapısı sıfır hata/uyarıyla geçiyor.

---

## Faz A2 — İndirme Motoru Sarmalayıcıları, Yönlendirme, Kuyruk ve Kurtarma

### Kapsam
- **Zorunlu Ön Adım:** Kurulu gerçek `yt-dlp` ve `N_m3u8DL-RE` ikililerini `--help` ile doğrulayıp kullanılan tüm bayrakları `docs/VERIFIED_FLAGS.md` dosyasına yazma.
- Kuyruk yöneticisi: en fazla 2 eşzamanlı indirme, fazlası `Sırada`; başlatma öncesi hedef diskte `>= 200 MB` boş alan kontrolü.
- **Rota 1 (`N_m3u8DL-RE`):** Tüm doğrulanmış bayraklar, `blob:` geçici dosya + `--base-url`, `-H`, altyazı kapalıysa `--drop-subtitle all`, özel çözünürlükte `meta.json` analizi (`<= hedef` en yüksek mevcut, yoksa `best`), MP3 modunda ayrı ses (`-dv ".*" -sa best`) ve tek parçalı muxed `.m3u8` (`--auto-select` + `ffmpeg -vn -c:a libmp3lame -q:a 2`), DRM dışı hatalarda yalnızca geçerli `http(s)://` URL varsa Rota 2 fallback.
- **Rota 2 (`yt-dlp`):** `--ignore-config`, `--js-runtimes deno:<tam_yol>`, `--ffmpeg-location`, `--continue`, `--newline`, `--no-playlist`, `--windows-filenames`, `--no-overwrites`, `--progress-delta 0.2`, `META|...`, `PROG|...`, `--print-to-file after_move:filepath <work_dir>/final_path.txt` (çalıştırma öncesi zorunlu silme), `-o "<work_dir>/out/media.%(ext)s"`, `--cookies-from-browser` yasağı, 403/WAF'ta sessiz `--impersonate chrome` denemesi.
- Ortak çıkış hattı: `-c copy` hatasında `libx264`+`aac` (`-movflags +faststart`) kurtarma, zorunlu `ffprobe` doğrulaması, `create_new(true)` atomik benzersiz dosya adı, Duraklat (`work_dir` korur) / Devam / İptal (`work_dir` siler) / `work_dir` olmayan Retry'da yüzde ve bayt sıfırlama, monoton & paniksiz progress parser, Türkçe hata sözlüğü ve `app.log`.

### Kesin Kabul Kriterleri
- [ ] `docs/VERIFIED_FLAGS.md` gerçek `--help` çıktılarıyla doldurulmuş ve sarmalayıcılardaki her bayrak bu dosyayla birebir örtüşüyor.
- [ ] Kuyruk eşzamanlılık sınırı (`<= 2`) ve `< 200 MB` boş disk engel testleri geçiyor.
- [ ] `meta.json` çözünürlük seçici (`<= hedef` en yüksek, yoksa `best`), ayrı ses vs. muxed `.m3u8` MP3 kararı ve `blob:` fallback koruması (saf `blob:` asla `yt-dlp`'ye gitmez) unit testlerle kanıtlanıyor.
- [ ] `yt-dlp` başlatma öncesi `final_path.txt` temizliği ve 403/WAF `--impersonate chrome` kurtarma akışı testlerle doğrulanıyor.
- [ ] Monoton & paniksiz progress parser (bozuk, `NA`, geri zıplayan, taşan, geçersiz UTF-8 girdiler), `create_new(true)` benzersiz dosya adı üretimi, Duraklat/Devam/İptal/Retry state geçişleri ve Türkçe hata sözlüğü unit testleri geçiyor.
- [ ] `-c copy` → `libx264`+`aac` kurtarma ve `ffprobe` doğrulama hattı gerçek/sahte medya dosyalarıyla test ediliyor.
- [ ] Evrensel faz kapısı sıfır hata/uyarıyla geçiyor.

---

## Faz A3 — Ultra Sade, Anti-AI-Slop Arayüz ve Tauri IPC

### Kapsam
- Tauri v2 IPC komutları, olay yayınları (`download-progress`, `download-status`, `bootstrap-status`) ve en az yetkili `capabilities/default.json` (`clipboard-manager:allow-read-text`, klasör seçici, dosya/klasör açma).
- `ui/` tasarım sistemi:
  - Açık/koyu tema değişkenleri (`docs/SPEC.md` §6.1 kesin hex değerleri), sistem fontu, `tabular-nums`, maksimum `680px` tek sütun, `1px` kenarlık, en fazla `rounded-lg`.
  - Anti-AI-Slop kurallarına tam uyum (sıfır gradyan, sıfır `backdrop-blur`, sıfır neon/mor/pembe/turkuaz parlama, sıfır hero/slogan/emoji/sahte istatistik).
- Ekran bileşenleri:
  - 48px üst bar (`Damla` + Ayarlar ikonu).
  - `focus` / `visibilitychange` tetikli Akıllı Pano öneri bandı (polling yok).
  - Giriş alanı (bağlantı kutusu + `[ Video (MP4) | Ses (MP3) ]` + `En İyi`/`1080p`/`720p`/`480p` + mavi `İndir`).
  - İndirme listesi (sakin tek satır boş durum, 16:9 görsel, tek satır başlık, 3px çubuk, 6 sade Türkçe durum, Duraklat/Devam, İptal, Oynat, Klasörde Göster).
  - İlk açılışta jargonsuz, sakin araç hazırlama görünümü.
  - Sade Ayarlar modalı/çekmecesi (Tema, İndirme klasörü, Hız sınırı, Altyazı, Araçları Güncelle, Açık Kaynak Lisansları).

### Kesin Kabul Kriterleri
- [ ] Ana arayüzde yasaklı 15 teknik jargon teriminden hiçbiri yer almıyor.
- [ ] `ui/` altında Anti-AI-Slop yasaklı CSS/Tailwind sınıflarından hiçbiri bulunmuyor (`bg-gradient-`, `linear-gradient`, `backdrop-blur`, `purple`, `violet`, `fuchsia`, `indigo`, `cyan`, renkli `shadow-`, `animate-bounce`, `animate-pulse` istisna dışı).
- [ ] Açık ve koyu tema renk değerleri `docs/SPEC.md` §6.1 ile birebir örtüşüyor; üst bar `48px`, ana içerik `<= 680px` ortalı.
- [ ] Akıllı Pano yalnızca `focus`/`visibilitychange` olaylarında okuyor; arka planda periyodik timer yok.
- [ ] Tüm indirme yaşam döngüsü (ekle, sırada bekle, duraklat, devam et, iptal et, tekrar dene, oynat, klasörde göster) ve Ayarlar kalıcılığı uçtan uca çalışıyor.
- [ ] Evrensel faz kapısı sıfır hata/uyarıyla geçiyor.

---

## Faz A4 — Aşama A Sertleştirme, Çapraz Platform Doğrulama ve Denetim

### Kapsam
- `docs/AUDIT_CHECKLIST.md` içindeki tüm Aşama A maddelerinin eksiksiz gözden geçirilmesi ve eksiklerin kapatılması.
- Yetim süreç (orphan process) sızdırmazlık testleri (iptal, duraklatma, pencere kapatma, `SIGINT`/`SIGTERM`).
- Kenar durum testleri: ağ kopması sonrası devam, bozuk çıktı `ffprobe` reddi, disk dolu senaryosu, aynı başlıklı çoklu indirmede dosya adı çakışması, uygulama kapatıp açtıktan sonra duraklatılmış işi sürdürme.
- Linux üzerinde tam masaüstü duman testi ve Windows hedefli koşullu derleme (`#[cfg(windows)]`) kontrolü.

### Kesin Kabul Kriterleri
- [ ] `docs/AUDIT_CHECKLIST.md` Aşama A maddelerinin tamamı işaretlenip kanıtlandı.
- [ ] İptal ve kapanış sonrası sistemde yetim `yt-dlp`, `N_m3u8DL-RE`, `ffmpeg`, `ffprobe` veya `deno` süreci kalmadığı doğrulandı.
- [ ] Uygulama yeniden başlatıldığında yarım kalan işler `Duraklatıldı` olarak açılıyor ve tek tıkla kaldığı yerden devam ediyor.
- [ ] Evrensel faz kapısı sıfır hata/uyarıyla geçiyor.

---

## Faz B1 — Portsuz Native Messaging Köprüsü (`crates/damla-bridge`)

### Kapsam
- Workspace'e 3. ve son crate olarak `crates/damla-bridge` eklenmesi (`#![forbid(unsafe_code)]`).
- 4-byte LE uzunluk önekli Native Messaging çerçeveleme, `1 MiB` yanıt sınırı, bozuk JSON'da paniksiz `BridgeResponse::Error`.
- `--register`, `--register-extension <id>` ve bilinmeyen bayrakta yardım + sıfır dışı çıkış.
- `is_registered()` işlevi (manifest + hedef exe varlığı + Windows `\\?\` temizliği).
- Linux (`google-chrome`, `chromium`, `microsoft-edge`, `BraveSoftware/Brave-Browser`) ve Windows (`HKCU`) kayıt desteği.
- `Damla --bridge-wakeup` ile kapalı masaüstü uygulamasını uyandırma ve isteği kuyruğa güvenli aktarma.

### Kesin Kabul Kriterleri
- [ ] `crates/damla-bridge` hiçbir TCP/UDP portu açmadan yalnızca stdin/stdout 4-byte LE framing ile çalışıyor.
- [ ] Bozuk JSON, aşırı büyük yük (`> 1 MiB`) ve kesik akış testlerinde çökmeden `BridgeResponse::Error` döndürülüyor.
- [ ] `--register`, `--register-extension`, bilinmeyen bayrak yardımı ve `is_registered()` (`\\?\` temizliği dahil) unit/entegrasyon testleri geçiyor.
- [ ] `Damla --bridge-wakeup` ile kapalı uygulama açılıp gönderilen bağlantıyı kuyruğa alıyor.
- [ ] Evrensel faz kapısı sıfır hata/uyarıyla geçiyor.

---

## Faz B2 — CWS 2026 Uyumlu MV3 Eklentisi, Paketleme ve CI/CD

### Kapsam
- `extension/`: Chrome Web Store 2026 uyumlu Manifest V3 eklentisi — YouTube alan adları kesin hariç, `chrome.storage.session`, tek ana video + tek `İndir` düğmesi, çift tık kilidi, sıfır jargon ve Anti-AI-Slop popup.
- Ayarlar ekranında **Tarayıcı Eklentisi** bölümü (köprü kayıt durumu, tek tık kayıt/yenileme).
- Linux paketleme (`.AppImage`, `.deb`) ve Windows Inno Setup kurulum betiği (`installer/damla.iss`).
- `.github/workflows/ci.yml` ve `.github/workflows/release.yml` (Linux + Windows matrisi, lint, test, anti-slop/jargon denetimi, sürüm paketleme).
- `docs/AUDIT_CHECKLIST.md` tam final denetimi.

### Kesin Kabul Kriterleri
- [ ] `extension/` YouTube sayfalarında hiçbir akış yakalamıyor ve listelemiyor; diğer desteklenen sayfalarda `chrome.storage.session` üzerinden tek ana video + tek `İndir` + çift tık kilidi ile çalışıyor.
- [ ] Ayarlar ekranı köprü durumunu doğru gösteriyor ve kayıt işlemini tetikleyebiliyor.
- [ ] Linux `.AppImage` ve `.deb` paketleri harici 4 aracı gömmeden başarıyla üretiliyor; `installer/damla.iss` sözdizimi ve dosya eşlemeleri doğrulanıyor.
- [ ] `.github/workflows/ci.yml` ve `.github/workflows/release.yml` geçerli ve tam kapsamlı.
- [ ] `docs/AUDIT_CHECKLIST.md` içindeki tüm maddeler %100 onaylandı ve evrensel faz kapısı sıfır hata/uyarıyla geçti.
