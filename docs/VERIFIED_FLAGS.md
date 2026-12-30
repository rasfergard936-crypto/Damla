# Damla — Doğrulanmış CLI Bayrakları (`VERIFIED_FLAGS.md`)

Bu belge, **Faz A2** indirme motoru sarmalayıcıları yazılmadan önce Linux x64 üzerinde `ToolManager` tarafından SHA-256 doğrulamasıyla indirilen gerçek ikililerin (`yt-dlp` ve `N_m3u8DL-RE`) `--help`, `--morehelp` ve yerel manifest test çıktılarıyla doğrulanmış CLI bayrak sözleşmesidir.

## Doğrulama Ortamı ve İkili Özetleri

- **Doğrulama Tarihi:** 2026-12-29
- **Platform:** Linux `x86_64`
- **`yt-dlp`:**
  - **Sürüm:** `2026.12.12` (`yt-dlp --version`)
  - **Kaynak Varlık:** `yt-dlp_linux` (`SHA2-256SUMS` ile doğrulandı)
  - **SHA-256:** `57fb976d662123be366065e364f0f4a8924007c2988c7b1ca3b309201333cc7a`
  - **Kurulu Yol (Linux):** `~/.local/share/damla/bin/yt-dlp` (`0o755`)
- **`N_m3u8DL-RE`:**
  - **Sürüm:** `0.6.0+df70f0b3da0c630bd413bf617e758051f6b64757` (`v0.6.0-beta`, `20260628`)
  - **Kaynak Varlık:** `N_m3u8DL-RE_v0.6.0-beta_linux-x64_20260629.tar.gz` (GitHub API `digest` ile doğrulandı)
  - **Arşiv SHA-256:** `2ebcd450594a08c0de0bcd502a80c5d3f89a702a0fa6604199527bb8d6eee4db`
  - **Kurulu Yol (Linux):** `~/.local/share/damla/bin/N_m3u8DL-RE` (`0o755`)

---

## 1. Rota 1 — `N_m3u8DL-RE` (`v0.6.0-beta` / `20260628`)

### Kritik Gerçek İkili Bulguları (Faz A2 İçin Zorunlu Notlar)

1. **`--no-config` BU SÜRÜMDE YOKTUR:**
   - Gerçek test: `N_m3u8DL-RE master.m3u8 --no-config ...` → çıkış kodu `1` ve hata:
     `Unrecognized command or argument '--no-config'.`
   - `N_m3u8DL-RE --help | grep -i config` sıfır sonuç döndürür.
   - **Karar:** Faz A2 `N_m3u8DL-RE` çağrılarında `--no-config` bayrağı **kesinlikle gönderilmez**.
2. **`--ffmpeg-binary-path` `--skip-download` modunda bile gereklidir:**
   - `--skip-download` ile çağrılsa dahi sistemde `ffmpeg` bulunmazsa `System.IO.FileNotFoundException: ffmpeg not found` fırlatır.
   - **Karar:** Meta tarama (`--skip-download`) dahil her `N_m3u8DL-RE` çağrısında `--ffmpeg-binary-path <ffmpeg_tam_yolu>` her zaman verilir.
3. **`meta.json` konumu ve UTF-8 BOM:**
   - `--skip-download --write-meta-json` (veya `--write-meta-json true`) çağrıldığında çıktı `<tmp_dir>/<save_name>/meta.json` (seçilenler `<tmp_dir>/<save_name>/meta_selected.json`) yoluna yazılır.
   - Dosya **UTF-8 BOM (`\u{feff}`)** ile başlar; Faz A2 ayrıştırıcısı JSON okurken BOM önekini temizlemelidir.
   - Video akışlarında `"Resolution": "1920x1080"` bulunur ve `"MediaType"` alanı genellikle yoktur/boştur; ayrı ses akışlarında `"MediaType": "AUDIO"`, altyazılarda `"MediaType": "SUBTITLES"` yer alır.
4. **Hem `-dv ".*"` hem `-dv all` ile `--drop-subtitle all` çalışır (`EXIT=0`):**
   - Yerel master `.m3u8` (1080p + 720p + ayrı ses + TR altyazı) testinde:
     - `--drop-subtitle all` altyazıyı dışladı (`EXIT=0`).
     - `-dv ".*" -sa best` yalnızca ses akışını seçti (`EXIT=0`).
     - `-sv 'res="1280x720":for=best' -sa best` tam olarak `1280x720` video + sesi seçti (`EXIT=0`).
5. **Faz A4 Gerçek Borulanmış `stdout` Bulgusu (`TERM` / `LINES` / `COLUMNS` ve Satırsız Akış):**
   - `N_m3u8DL-RE v0.6.0-beta` (`Spectre.Console`), `stdout` borulandığında ve `TERM=dumb` veya `LINES`/`COLUMNS` tanımsız olduğunda `LiveRenderable.RemoveRange` (`System.ArgumentException`, `SIGABRT`) ile çöker.
   - **Karar:** Her `N_m3u8DL-RE` alt sürecine `TERM=xterm-256color`, `LINES=40`, `COLUMNS=160` ortam değişkenleri verilir; ayrıca `--no-ansi-color` ile satır sonu (`\n`/`\r`) olmadan basılan canlı ilerleme ve `Binary merging...`/`Muxing to ...` çıktıları `StreamFraming::LineOrConsoleFrames` çerçeve ayırıcısı ve bitişik sütun normalleştiricisiyle ayrıştırılır.
   - İndirme başında basılan `WARN : MuxAfterDone is detected, binary merging is automatically enabled` uyarısı erken `Birleştiriliyor` durumuna geçilmemesi için dışlanır.

### Doğrulanmış `N_m3u8DL-RE` Bayrak Tablosu

| Bayrak | Durum | Gerçek `--help` Çıktısı | Faz A2 Kullanımı |
|---|---|---|---|
| `--no-config` | **YOK (KULLANMA)** | `Unrecognized command or argument '--no-config'.` | Gönderilmez |
| `--no-ansi-color` | Doğrulandı | `--no-ansi-color                     Remove ANSI colors` | Her çağrıda zorunlu |
| `--ui-language` | Doğrulandı | `--ui-language <en-US\|zh-CN\|zh-TW>   Set UI language` | `--ui-language en-US` |
| `--disable-update-check` | Doğrulandı | `--disable-update-check              Disable version update check [default: False]` | Her çağrıda zorunlu |
| `--no-log` | Doğrulandı | `--no-log                            Disable log file output [default: False]` | Her çağrıda zorunlu |
| `--ffmpeg-binary-path` | Doğrulandı | `--ffmpeg-binary-path <PATH>         Full path to the ffmpeg binary, like C:\Tools\ffmpeg.exe` | Her çağrıda zorunlu |
| `--tmp-dir` | Doğrulandı | `--tmp-dir <tmp-dir>                 Set temporary file directory` | `<work_dir>/tmp` |
| `--save-dir` | Doğrulandı | `--save-dir <save-dir>               Set output directory` | `<work_dir>/out` |
| `--save-name` | Doğrulandı | `--save-name <save-name>             Set output filename` | `media` |
| `--check-segments-count` | Doğrulandı | `--check-segments-count              Check if the actual number of segments downloaded matches the expected number [default: True]` | Her indirmede aktif |
| `-mt`, `--concurrent-download` | Doğrulandı | `-mt, --concurrent-download          Concurrently download the selected audio, video and subtitles [default: False]` | Her indirmede `-mt` |
| `--base-url` | Doğrulandı | `--base-url <base-url>               Set BaseURL` | `blob:` / yerel manifest için |
| `-H`, `--header` | Doğrulandı | `-H, --header <header>               Pass custom header(s) to server, Example: -H "Cookie: mycookie" -H "User-Agent: iOS"` | Eklenti oturum başlıkları |
| `--skip-download` | Doğrulandı | `--skip-download                     Skip download [default: False]` | `meta.json` ön keşfi |
| `--write-meta-json` | Doğrulandı | `--write-meta-json                   Write meta json after parsed [default: True]` | `--write-meta-json true` (veya yalın bayrak) |
| `--auto-select` | Doğrulandı | `--auto-select                       Automatically selects the best tracks of all types [default: False]` | Meta keşfi / en iyi seçim / muxed MP3 |
| `-sv`, `--select-video` | Doğrulandı | `-sv, --select-video <OPTIONS>       Select video streams by regular expressions.` | `res="<W>x<H>":for=best` veya `best` |
| `-sa`, `--select-audio` | Doğrulandı | `-sa, --select-audio <OPTIONS>       Select audio streams by regular expressions.` | `-sa best` |
| `-ss`, `--select-subtitle` | Doğrulandı | `-ss, --select-subtitle <OPTIONS>    Select subtitle streams by regular expressions.` | Altyazı `AutoTrEn` seçimi (`lang="tr\|en":for=all`) |
| `-dv`, `--drop-video` | Doğrulandı | `-dv, --drop-video <OPTIONS>         Drop video streams by regular expressions.` | Ayrı sesli MP3 modunda `-dv ".*"` |
| `-ds`, `--drop-subtitle` | Doğrulandı | `-ds, --drop-subtitle <OPTIONS>      Drop subtitle streams by regular expressions.` | Altyazı kapalıysa `--drop-subtitle all` |
| `-M`, `--mux-after-done` | Doğrulandı | `-M, --mux-after-done <OPTIONS>      When all works is done, try to mux the downloaded streams.` | `-M format=mp4:muxer=ffmpeg` |
| `-R`, `--max-speed` | Doğrulandı | `-R, --max-speed <SPEED>             Set speed limit, Mbps or Kbps, for example: 15M 100K.` | Hız sınırı ayarı (`2M`, `5M`, `10M`) |

### Gerçek `N_m3u8DL-RE --morehelp select-video` Çıktısı

```text
More Help:

  --select-video

Select video streams by regular expressions. OPTIONS is a colon (:) separated list of the following sub-keys.
The same sub-keys also work for --select-audio/-sa, --select-subtitle/-ss and the matching --drop-video/--drop-audio/--drop-subtitle options.

* id=REGEX: match by group/stream id
* lang=REGEX: match by language code
* name=REGEX: match by stream name
* codecs=REGEX: match by codecs (e.g. hvc1, avc1, mp4a)
* res=REGEX: match by resolution (e.g. 1920*, 3840*)
* frame=REGEX: match by frame rate
* channel=REGEX: match by audio channel count (e.g. 6, 2)
* range=REGEX: match by video range (e.g. SDR, HDR, PQ)
* url=REGEX: match by segment url
* period=REGEX: match by DASH Period id (multi-Period MPD, e.g. ads/chapters)
* segsMin=number: keep streams with at least number segments
* segsMax=number: keep streams with at most number segments
* plistDurMin=hms: keep streams whose playlist duration >= hms (e.g. 1h20m30s, 90s)
* plistDurMax=hms: keep streams whose playlist duration <= hms
* bwMin=int: keep streams with bandwidth >= int Kbps
* bwMax=int: keep streams with bandwidth <= int Kbps
* role=string: match by DASH role (Subtitle, Main, Alternate, Supplementary, Commentary, Dub, Description, Sign, Metadata, ForcedSubtitle)
* for=FOR: how many of the matched streams to keep. best[number], worst[number], all (Default: best)

Examples:
# select best video
-sv best
# select 4K+HEVC video
-sv res="3840*":codecs=hvc1:for=best
# Select best video with duration longer than 1 hour 20 minutes 30 seconds
-sv plistDurMin="1h20m30s":for=best
-sv role="main":for=best
# Select video with bandwidth between 800Kbps and 1Mbps
-sv bwMin=800:bwMax=1000
# Drop subtitle streams that have at most 2 segments (e.g. trick-play/ad playlists)
-ds segsMax=2:for=all --auto-select
# Keep only the main content Period (exclude ad Periods)
-sv period="main":for=best
# Drop video from the ad Period
-dv period="ad":for=all
```

### Gerçek `N_m3u8DL-RE --morehelp select-audio` ve `--morehelp mux-after-done` Çıktıları

```text
  --select-audio
Select audio streams by regular expressions. ref --select-video
Examples:
-sa all
-sa lang=en:for=best
-sa lang="ja|en":for=best2
-sa role="main":for=best

  --mux-after-done
When all works is done, try to mux the downloaded streams. OPTIONS is a colon separated list of:
* format=FORMAT: set container. mkv, mp4, ts
* muxer=MUXER: set muxer. ffmpeg, mkvmerge (Default: ffmpeg)
* bin_path=PATH: set binary file path. (Default: auto)
* skip_sub=BOOL: set whether or not skip subtitle files (Default: false)
* keep=BOOL: set whether or not keep files. true, false (Default: false)
```

---

## 2. Rota 2 — `yt-dlp` (`2026.12.12`)

### Kritik Gerçek İkili Bulguları (Faz A2 İçin Zorunlu Notlar)

1. **`--print` sessiz modu (`--quiet`) ima eder — `--progress` zorunlu eklenmelidir:**
   - Gerçek `--help` satır 489: `Implies --quiet. Implies --simulate unless --no-simulate or later stages of WHEN are used.`
   - Gerçek `--help` satır 513: `--progress  Show progress bar, even if in quiet mode`
   - **Karar:** `--print "before_dl:META|..."` ile birlikte `--progress` ve `--no-simulate` bayrakları da verilerek `PROG|...` satırlarının sessiz mod nedeniyle bastırılması önlenir.
2. **`--impersonate chrome` doğrulandı:**
   - `yt-dlp --list-impersonate-targets` çıktısı `curl_cffi` destekli `Chrome-133`, `Chrome-136`, `Chrome-99`, `Chrome-131` hedeflerinin gömülü olduğunu doğruladı.
3. **`--print-to-file` ekleme (append) yapar:**
   - Gerçek `--help` satır 492: `Append given template to the file.`
   - Bu nedenle `SPEC.md` gereği her `yt-dlp` çalıştırmasından önce `<work_dir>/final_path.txt` dosyasının mutlaka silinmesi zorunludur.

### Doğrulanmış `yt-dlp` Bayrak Tablosu

| Bayrak | Durum | Gerçek `--help` Çıktısı (Özet) | Faz A2 Kullanımı |
|---|---|---|---|
| `--ignore-config` | Doğrulandı | `Don't load any more configuration files except those given to --config-locations. (Alias: --no-config)` | Her çağrıda zorunlu |
| `--js-runtimes` | Doğrulandı | `--js-runtimes RUNTIME[:PATH]` (`deno, node, quickjs, bun`; yalnızca `deno` varsayılan etkin) | `--js-runtimes deno:<deno_tam_yolu>` |
| `--ffmpeg-location` | Doğrulandı | `--ffmpeg-location PATH  Location of the ffmpeg binary; either the path to the binary or its containing directory` | `--ffmpeg-location <bin_dizini>` |
| `--continue` (`-c`) | Doğrulandı | `-c, --continue  Resume partially downloaded files/fragments (default)` | Kaldığı yerden devam |
| `--newline` | Doğrulandı | `--newline  Output progress bar as new lines` | Satır bazlı progress parse |
| `--progress` | Doğrulandı | `--progress  Show progress bar, even if in quiet mode` | `--print` ile progress akışını korur |
| `--no-simulate` | Doğrulandı | `--no-simulate  Download the video even if printing/listing options are used` | `--print` ile indirmeyi garanti eder |
| `--no-playlist` | Doğrulandı | `--no-playlist  Download only the video, if the URL refers to a video and a playlist` | Tek video indirme |
| `--windows-filenames` | Doğrulandı | `--windows-filenames  Force filenames to be Windows-compatible` | Güvenli çapraz platform adlandırma |
| `--no-overwrites` (`-w`) | Doğrulandı | `-w, --no-overwrites  Do not overwrite any files` | Mevcut dosyayı ezmeme |
| `--progress-delta` | Doğrulandı | `--progress-delta SECONDS  Time between progress output (default: 0)` | `--progress-delta 0.2` |
| `--print` (`-O`) | Doğrulandı | `-O, --print [WHEN:]TEMPLATE` | `--print "before_dl:META\|%(title)s\|%(thumbnail)s\|%(duration)s"` |
| `--progress-template` | Doğrulandı | `--progress-template [TYPES:]TEMPLATE` (`download:`, `postprocess:` vb.) | `--progress-template "download:PROG\|%(progress.status)s\|%(progress.downloaded_bytes)s\|%(progress.total_bytes)s\|%(progress.total_bytes_estimate)s\|%(progress.speed)s\|%(progress.eta)s"` |
| `--print-to-file` | Doğrulandı | `--print-to-file [WHEN:]TEMPLATE FILE  Append given template to the file.` | `--print-to-file after_move:filepath <work_dir>/final_path.txt` |
| `-o`, `--output` | Doğrulandı | `-o, --output [TYPES:]TEMPLATE` | `-o "<work_dir>/out/media.%(ext)s"` |
| `--impersonate` | Doğrulandı | `--impersonate CLIENT[:OS]  Client to impersonate for requests. E.g. chrome...` (`curl_cffi` hedefleri mevcut) | 403/WAF/bot kurtarmasında sessiz `--impersonate chrome` |
| `-f`, `--format` | Doğrulandı | `-f, --format FORMAT  Video format code` | Kalite/biçim seçimi (`<= 1080/720/480` veya en iyi) |
| `--merge-output-format` | Doğrulandı | `--merge-output-format FORMAT` (`mp4`, `mkv`, ...) | Video MP4 birleştirme |
| `--remux-video` | Doğrulandı | `--remux-video FORMAT` (`mp4`, ...) | Gerekirse kapsayıcı dönüştürme |
| `-x`, `--extract-audio` | Doğrulandı | `-x, --extract-audio  Convert video files to audio-only files (requires ffmpeg and ffprobe)` | Ses (MP3) modu |
| `--audio-format` | Doğrulandı | `--audio-format FORMAT` (`mp3` destekli) | `--audio-format mp3` |
| `--audio-quality` | Doğrulandı | `--audio-quality QUALITY` (`0` en iyi .. `10` en kötü VBR veya bitrate) | `--audio-quality 2` |
| `-r`, `--limit-rate` | Doğrulandı | `-r, --limit-rate RATE  Maximum download rate in bytes per second, e.g. 50K or 4.2M` | Hız sınırı ayarı (`2M`, `5M`, `10M`) |
| `--write-subs` | Doğrulandı | `--write-subs  Write subtitle file` | Altyazı `AutoTrEn` modu |
| `--write-auto-subs` | Doğrulandı | `--write-auto-subs  Write automatically generated subtitle file` | Altyazı `AutoTrEn` modu |
| `--sub-langs` | Doğrulandı | `--sub-langs LANGS` (`tr.*,en.*`) | Altyazı `AutoTrEn` modu |
| `--embed-subs` | Doğrulandı | `--embed-subs  Embed subtitles in the video (only for mp4, webm and mkv videos)` | Altyazı gömme |
| `--add-headers` | Doğrulandı | `--add-headers FIELD:VALUE  Specify a custom HTTP header and its value, separated by a colon ":"` | Rota 1 → Rota 2 fallback başlıkları |

### Yasaklı `yt-dlp` Bayrakları (Sözleşme Gereği ASLA Kullanılmaz)

| Bayrak | `--help` Kaydı | Yasak Nedeni |
|---|---|---|
| `-U`, `--update` | `Update this program to the latest stable version` | Güncelleme yalnızca kendi SHA-256 + `--version` + `.bak` rollback'li Rust güncelleyicimizle yapılır |
| `--cookies-from-browser` | `The name of the browser to load cookies from` | Tarayıcı profilinden çerez çekimi kesinlikle yasaktır |
