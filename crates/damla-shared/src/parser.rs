#![forbid(unsafe_code)]

use crate::models::MediaMeta;

/// Alt süreçten (`yt-dlp` veya `N_m3u8DL-RE`) ayrıştırılmış tek bir ham ilerleme örneği.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ParsedProgress {
    pub percent: Option<f64>,
    pub downloaded_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
    pub speed_bytes_per_sec: Option<u64>,
    pub eta_secs: Option<u64>,
    pub is_finished: bool,
}

/// Monoton olarak ilerleyen (geriye zıplamayan) indirme ilerleme anlık görüntüsü.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProgressSnapshot {
    pub percent: f64,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub speed_bytes_per_sec: Option<u64>,
    pub eta_secs: Option<u64>,
}

/// Tek bir indirme aşamasında yüzde ve indirilen bayt değerlerinin
/// `[0.0, 100.0]` aralığında ve kesinlikle monoton (geriye düşmeden) kalmasını sağlar.
#[derive(Debug, Clone, Default)]
pub struct MonotonicProgressTracker {
    percent: f64,
    downloaded_bytes: u64,
    total_bytes: Option<u64>,
    speed_bytes_per_sec: Option<u64>,
    eta_secs: Option<u64>,
}

impl MonotonicProgressTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Duraklatılmış bir işi sürdürürken önceki kayıtlı değerlerden taban oluşturur.
    pub fn seed_from_persisted(
        percent: f64,
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
    ) -> Self {
        let clamped_percent = if percent.is_finite() {
            percent.clamp(0.0, 100.0)
        } else {
            0.0
        };
        Self {
            percent: clamped_percent,
            downloaded_bytes,
            total_bytes: total_bytes.map(|t| t.max(downloaded_bytes)),
            speed_bytes_per_sec: None,
            eta_secs: None,
        }
    }

    /// Yeni ilerleme örneğini monotonluk ve taşma korumalarıyla uygular (paniksiz).
    pub fn apply(&mut self, sample: ParsedProgress) -> ProgressSnapshot {
        if let Some(bytes) = sample.downloaded_bytes
            && bytes > self.downloaded_bytes
        {
            self.downloaded_bytes = bytes;
        }

        if let Some(total) = sample.total_bytes
            && total > 0
        {
            let merged = self
                .total_bytes
                .map_or(total, |prev| prev.max(total))
                .max(self.downloaded_bytes);
            self.total_bytes = Some(merged);
        }

        let computed_percent = sample.percent.or_else(|| {
            let total = sample.total_bytes.or(self.total_bytes)?;
            if total == 0 {
                return None;
            }
            let downloaded = sample.downloaded_bytes.unwrap_or(self.downloaded_bytes);
            let ratio = (downloaded as f64 / total as f64) * 100.0;
            ratio.is_finite().then(|| ratio.clamp(0.0, 100.0))
        });

        if let Some(pct) = computed_percent
            && pct.is_finite()
        {
            let clamped = pct.clamp(0.0, 100.0);
            if clamped > self.percent {
                self.percent = clamped;
            }
        }

        if sample.is_finished {
            self.speed_bytes_per_sec = None;
            self.eta_secs = Some(0);
        } else {
            if sample.speed_bytes_per_sec.is_some() {
                self.speed_bytes_per_sec = sample.speed_bytes_per_sec;
            }
            if sample.eta_secs.is_some() {
                self.eta_secs = sample.eta_secs;
            }
        }

        self.snapshot()
    }

    pub fn snapshot(&self) -> ProgressSnapshot {
        ProgressSnapshot {
            percent: self.percent,
            downloaded_bytes: self.downloaded_bytes,
            total_bytes: self.total_bytes,
            speed_bytes_per_sec: self.speed_bytes_per_sec,
            eta_secs: self.eta_secs,
        }
    }

    /// `work_dir` olmayan yeniden denemelerde tüm sayaçları kesin olarak `0`'a sıfırlar.
    pub fn reset_to_zero(&mut self) {
        self.percent = 0.0;
        self.downloaded_bytes = 0;
        self.total_bytes = None;
        self.speed_bytes_per_sec = None;
        self.eta_secs = None;
    }
}

/// Ham alt süreç bayt satırını geçersiz UTF-8 ve ANSI kaçış kodlarına karşı paniksiz temizler.
pub fn decode_output_line(raw: &[u8]) -> String {
    let text = String::from_utf8_lossy(raw);
    strip_ansi_codes(&text).trim().to_owned()
}

/// ANSI CSI (`\x1b[...<final>`) kaçış dizilerini paniksiz temizler.
pub fn strip_ansi_codes(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(ch);
    }
    out
}

/// `yt-dlp --print "before_dl:META|%(title)s|%(thumbnail)s|%(duration)s"` satırını ayrıştırır.
///
/// Başlık içinde `|` karakteri bulunması ihtimaline karşı sağdan 2 ayırıcı (`rsplitn(3, '|')`)
/// kullanarak başlığı bozmadan korur. Bozuk girdilerde paniklemez ve `None` döndürür.
pub fn parse_meta_line(line: &str) -> Option<MediaMeta> {
    let trimmed = line.trim();
    let payload = trimmed.strip_prefix("META|")?;

    let mut rev_parts = payload.rsplitn(3, '|');
    let duration_raw = rev_parts.next()?;
    let thumbnail_raw = rev_parts.next()?;
    let title_raw = rev_parts.next()?;

    let title = clean_meta_field(title_raw);
    let thumbnail_url = clean_meta_field(thumbnail_raw).filter(|url| {
        let lower = url.to_ascii_lowercase();
        lower.starts_with("http://") || lower.starts_with("https://")
    });
    let duration_secs = clean_meta_field(duration_raw).and_then(|raw| parse_nonneg_u64(&raw));

    if title.is_none() && thumbnail_url.is_none() && duration_secs.is_none() {
        return None;
    }

    Some(MediaMeta {
        title,
        thumbnail_url,
        duration_secs,
    })
}

/// `yt-dlp --progress-template "download:PROG|%(progress.status)s|%(progress.downloaded_bytes)s|%(progress.total_bytes)s|%(progress.total_bytes_estimate)s|%(progress.speed)s|%(progress.eta)s"`
/// satırını paniksiz ayrıştırır.
pub fn parse_yt_dlp_progress_line(line: &str) -> Option<ParsedProgress> {
    let trimmed = line.trim();
    let payload = trimmed
        .strip_prefix("PROG|")
        .or_else(|| trimmed.strip_prefix("download:PROG|"))?;

    let parts: Vec<&str> = payload.split('|').collect();
    if parts.len() < 6 {
        return None;
    }

    let status = parts[0].trim();
    let downloaded_bytes = parse_nonneg_u64(parts[1]);
    let total_exact = parse_nonneg_u64(parts[2]);
    let total_estimate = parse_nonneg_u64(parts[3]);
    let speed_bytes_per_sec = parse_nonneg_u64(parts[4]);
    let eta_secs = parse_nonneg_u64(parts[5]);

    let total_bytes = total_exact.or(total_estimate);
    let is_finished = status.eq_ignore_ascii_case("finished");

    let percent = if is_finished {
        Some(100.0)
    } else if let (Some(dl), Some(total)) = (downloaded_bytes, total_bytes)
        && total > 0
    {
        let pct = (dl as f64 / total as f64) * 100.0;
        pct.is_finite().then(|| pct.clamp(0.0, 100.0))
    } else {
        None
    };

    if percent.is_none()
        && downloaded_bytes.is_none()
        && total_bytes.is_none()
        && speed_bytes_per_sec.is_none()
        && eta_secs.is_none()
        && !is_finished
    {
        return None;
    }

    Some(ParsedProgress {
        percent,
        downloaded_bytes,
        total_bytes,
        speed_bytes_per_sec,
        eta_secs,
        is_finished,
    })
}

/// `N_m3u8DL-RE --no-ansi-color --ui-language en-US` ilerleme satırlarını paniksiz ayrıştırır.
///
/// Hem aralıklı hem de Spectre.Console'un bitişik sütun biçimini destekler:
/// - `Vid 1920x1080 | 5000 Kbps ━━━━━ 45/100 45.00% 12.50MB/28.00MB 4.20MBps 00:00:04`
/// - `Aud stream_6 | en | 6CH ━━━━━ 6/16 37.50% 2.41MB/6.42MB615.54KBps00:00:04`
/// - `Vid 224x100 | 494 Kbps | 24 ━━━━━184/184 100.00%43.12MB - 00:00:00`
pub fn parse_nm3u8dl_progress_line(line: &str) -> Option<ParsedProgress> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }

    let normalized = normalize_nm3u8dl_progress_line(trimmed);

    let mut percent: Option<f64> = None;
    let mut segment_percent: Option<f64> = None;
    let mut downloaded_bytes: Option<u64> = None;
    let mut total_bytes: Option<u64> = None;
    let mut standalone_size_bytes: Option<u64> = None;
    let mut speed_bytes_per_sec: Option<u64> = None;
    let mut eta_secs: Option<u64> = None;

    for token in normalized.split_whitespace() {
        let clean = token.trim_matches(|c: char| matches!(c, '[' | ']' | '(' | ')' | ',' | ';'));
        if clean.is_empty() {
            continue;
        }

        if let Some(pct_str) = clean.strip_suffix('%')
            && let Ok(val) = pct_str.parse::<f64>()
            && val.is_finite()
        {
            percent = Some(val.clamp(0.0, 100.0));
            continue;
        }

        if let Some(speed) = parse_attached_speed_token(clean) {
            speed_bytes_per_sec = Some(speed);
            continue;
        }

        if let Some((dl, tot)) = parse_size_pair_token(clean) {
            downloaded_bytes = Some(dl);
            total_bytes = Some(tot);
            continue;
        }

        if (percent.is_some() || segment_percent.is_some())
            && downloaded_bytes.is_none()
            && let Some(single_bytes) = parse_human_bytes(clean)
        {
            standalone_size_bytes = Some(single_bytes);
            continue;
        }

        if let Some((done, total)) = parse_segment_fraction_token(clean)
            && total > 0
        {
            let pct = (done as f64 / total as f64) * 100.0;
            if pct.is_finite() {
                segment_percent = Some(pct.clamp(0.0, 100.0));
            }
            continue;
        }

        if let Some(secs) = parse_hms_duration_token(clean) {
            eta_secs = Some(secs);
        }
    }

    if downloaded_bytes.is_none()
        && let Some(single) = standalone_size_bytes
    {
        downloaded_bytes = Some(single);
        if total_bytes.is_none() && percent.is_some_and(|p| p >= 99.99) {
            total_bytes = Some(single);
        }
    }

    // Normal INFO günlük satırlarındaki zaman damgalarının yanlışlıkla progress sayılmasını önle.
    let final_percent = percent.or_else(|| {
        if downloaded_bytes.is_some() || speed_bytes_per_sec.is_some() {
            segment_percent
        } else {
            None
        }
    });

    if final_percent.is_none() && downloaded_bytes.is_none() && speed_bytes_per_sec.is_none() {
        return None;
    }

    let is_finished = final_percent.is_some_and(|p| (p - 100.0).abs() < 1e-6);

    Some(ParsedProgress {
        percent: final_percent,
        downloaded_bytes,
        total_bytes,
        speed_bytes_per_sec,
        eta_secs,
        is_finished,
    })
}

/// `N_m3u8DL-RE` ilerleme çubuğundaki bitişik sütunları (`━━━184/184`, `100.00%43.12MB`,
/// `2.41MB/6.42MB615.54KBps00:00:04`, `-0.00Bps00:00:00`) güvenli şekilde boşlukla ayırır.
fn normalize_nm3u8dl_progress_line(input: &str) -> String {
    let mut base = String::with_capacity(input.len() + 16);
    for ch in input.chars() {
        if matches!(ch, '━' | '─' | '█' | '▒' | '░') {
            base.push(' ');
        } else {
            base.push(ch);
        }
    }

    let bytes = base.as_bytes();
    let mut out = String::with_capacity(base.len() + 16);
    let mut i = 0;

    while i < bytes.len() {
        let ch = base[i..].chars().next().unwrap_or(' ');
        let ch_len = ch.len_utf8();

        // 1) `%` hemen ardından boşluksuz karakter geliyorsa ayır (`100.00%43.12MB` -> `100.00% 43.12MB`).
        if ch == '%' {
            out.push('%');
            i += 1;
            if i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                out.push(' ');
            }
            continue;
        }

        // 2) Boş sütun yer tutucusu `-` hemen hız sütunuyla bitişikse ayır (`-0.00Bps` -> `- 0.00Bps`).
        if ch == '-'
            && (i == 0 || bytes[i - 1].is_ascii_whitespace())
            && is_attached_speed_start(&base[i + 1..])
        {
            out.push('-');
            out.push(' ');
            i += 1;
            continue;
        }

        // 3) Hız veya boyut biriminden hemen sonra rakam veya `-` geliyorsa ayır.
        if i > 0 && bytes[i - 1].is_ascii_digit() {
            if let Some(unit_len) = match_speed_unit_prefix(&base[i..]) {
                out.push_str(&base[i..i + unit_len]);
                i += unit_len;
                if i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'-') {
                    out.push(' ');
                }
                continue;
            }
            if let Some(unit_len) = match_size_unit_prefix(&base[i..]) {
                let after = i + unit_len;
                out.push_str(&base[i..after]);
                i = after;
                // `32.01MB/45.30MB` çiftini `/` noktasında bölme; ancak `45.30MB15.44MBps` veya `43.12MB-` noktasında ayır.
                if i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'-') {
                    out.push(' ');
                }
                continue;
            }
        }

        out.push(ch);
        i += ch_len;
    }

    out
}

fn match_speed_unit_prefix(rest: &str) -> Option<usize> {
    const UNITS: &[&str] = &[
        "gib/s", "mib/s", "kib/s", "gbps", "mbps", "kbps", "gb/s", "mb/s", "kb/s", "bps", "b/s",
    ];
    let lower_len = rest.len().min(6);
    if !rest.is_char_boundary(lower_len) {
        return None;
    }
    let head = rest[..lower_len].to_ascii_lowercase();
    for unit in UNITS {
        if head.starts_with(unit) {
            let len = unit.len();
            let next_is_alpha = rest
                .as_bytes()
                .get(len)
                .is_some_and(u8::is_ascii_alphabetic);
            if !next_is_alpha {
                return Some(len);
            }
        }
    }
    None
}

fn match_size_unit_prefix(rest: &str) -> Option<usize> {
    const UNITS: &[&str] = &["tib", "gib", "mib", "kib", "tb", "gb", "mb", "kb", "b"];
    let lower_len = rest.len().min(4);
    if !rest.is_char_boundary(lower_len) {
        return None;
    }
    let head = rest[..lower_len].to_ascii_lowercase();
    for unit in UNITS {
        if head.starts_with(unit) {
            let len = unit.len();
            let next_is_alpha = rest
                .as_bytes()
                .get(len)
                .is_some_and(u8::is_ascii_alphabetic);
            if !next_is_alpha {
                return Some(len);
            }
        }
    }
    None
}

fn is_attached_speed_start(rest: &str) -> bool {
    let bytes = rest.as_bytes();
    let mut idx = 0;
    let mut has_digit = false;
    while idx < bytes.len() && (bytes[idx].is_ascii_digit() || bytes[idx] == b'.') {
        if bytes[idx].is_ascii_digit() {
            has_digit = true;
        }
        idx += 1;
    }
    has_digit && match_speed_unit_prefix(&rest[idx..]).is_some()
}

/// Alt süreç satırının birleştirme / dönüştürme aşamasına geçildiğini gösterip göstermediğini belirler.
pub fn is_merging_status_line(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    // `N_m3u8DL-RE` indirme başlamadan önce bilgi uyarısı basar:
    // "WARN : MuxAfterDone is detected, binary merging is automatically enabled"
    // Bu satır henüz birleştirme aşamasına geçildiğini göstermez.
    if lower.contains("automatically enabled") || lower.contains("muxafterdone is detected") {
        return false;
    }
    lower.contains("[merger]")
        || lower.contains("[extractaudio]")
        || lower.contains("[videoremuxer]")
        || lower.contains("[fixup")
        || lower.contains("[embedsubtitle]")
        || lower.contains("start muxing")
        || lower.contains("binary merging...")
        || lower.contains("merging ")
        || lower.contains("muxing to ")
        || lower.contains("muxing ")
}

fn clean_meta_field(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("na")
        || trimmed.eq_ignore_ascii_case("none")
        || trimmed.eq_ignore_ascii_case("null")
        || trimmed.eq_ignore_ascii_case("undefined")
    {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn parse_nonneg_u64(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("na")
        || trimmed.eq_ignore_ascii_case("none")
        || trimmed.eq_ignore_ascii_case("null")
        || trimmed.starts_with('-')
    {
        return None;
    }
    if let Ok(int_val) = trimmed.parse::<u64>() {
        return Some(int_val);
    }
    let float_val = trimmed.parse::<f64>().ok()?;
    if !float_val.is_finite() || float_val < 0.0 {
        return None;
    }
    if float_val >= u64::MAX as f64 {
        return Some(u64::MAX);
    }
    Some(float_val.round() as u64)
}

fn parse_attached_speed_token(token: &str) -> Option<u64> {
    let lower = token.to_ascii_lowercase();
    let suffixes: &[(&str, f64)] = &[
        ("gib/s", 1024.0 * 1024.0 * 1024.0),
        ("mib/s", 1024.0 * 1024.0),
        ("kib/s", 1024.0),
        ("gbps", 1024.0 * 1024.0 * 1024.0),
        ("mbps", 1024.0 * 1024.0),
        ("kbps", 1024.0),
        ("gb/s", 1024.0 * 1024.0 * 1024.0),
        ("mb/s", 1024.0 * 1024.0),
        ("kb/s", 1024.0),
        ("bps", 1.0),
        ("b/s", 1.0),
    ];

    for &(suffix, mult) in suffixes {
        if let Some(num_part) = lower.strip_suffix(suffix) {
            if num_part.is_empty() || !num_part.bytes().any(|b| b.is_ascii_digit()) {
                continue;
            }
            let val = num_part.parse::<f64>().ok()?;
            if !val.is_finite() || val < 0.0 {
                return None;
            }
            let bytes = val * mult;
            if !bytes.is_finite() || bytes < 0.0 {
                return None;
            }
            return Some(if bytes >= u64::MAX as f64 {
                u64::MAX
            } else {
                bytes.round() as u64
            });
        }
    }
    None
}

fn parse_human_bytes(token: &str) -> Option<u64> {
    let lower = token.to_ascii_lowercase();
    let suffixes: &[(&str, f64)] = &[
        ("tib", 1024.0 * 1024.0 * 1024.0 * 1024.0),
        ("gib", 1024.0 * 1024.0 * 1024.0),
        ("mib", 1024.0 * 1024.0),
        ("kib", 1024.0),
        ("tb", 1024.0 * 1024.0 * 1024.0 * 1024.0),
        ("gb", 1024.0 * 1024.0 * 1024.0),
        ("mb", 1024.0 * 1024.0),
        ("kb", 1024.0),
        ("b", 1.0),
    ];

    for &(suffix, mult) in suffixes {
        if let Some(num_part) = lower.strip_suffix(suffix) {
            if num_part.is_empty() || !num_part.bytes().any(|b| b.is_ascii_digit()) {
                continue;
            }
            let val = num_part.parse::<f64>().ok()?;
            if !val.is_finite() || val < 0.0 {
                return None;
            }
            let bytes = val * mult;
            if !bytes.is_finite() || bytes < 0.0 {
                return None;
            }
            return Some(if bytes >= u64::MAX as f64 {
                u64::MAX
            } else {
                bytes.round() as u64
            });
        }
    }
    None
}

fn parse_size_pair_token(token: &str) -> Option<(u64, u64)> {
    let (left, right) = token.split_once('/')?;
    if right.contains('/') {
        return None;
    }
    let dl = parse_human_bytes(left)?;
    let tot = parse_human_bytes(right)?;
    Some((dl, tot))
}

fn parse_segment_fraction_token(token: &str) -> Option<(u64, u64)> {
    let (left, right) = token.split_once('/')?;
    if left.is_empty()
        || right.is_empty()
        || !left.bytes().all(|b| b.is_ascii_digit())
        || !right.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let done = left.parse::<u64>().ok()?;
    let total = right.parse::<u64>().ok()?;
    if total == 0 || done > total {
        return None;
    }
    Some((done, total))
}

fn parse_hms_duration_token(token: &str) -> Option<u64> {
    if token.contains('.') {
        return None;
    }
    let parts: Vec<&str> = token.split(':').collect();
    if parts.len() != 2 && parts.len() != 3 {
        return None;
    }
    if !parts
        .iter()
        .all(|p| !p.is_empty() && p.len() <= 4 && p.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    if parts.len() == 2 {
        let mins = parts[0].parse::<u64>().ok()?;
        let secs = parts[1].parse::<u64>().ok()?;
        if secs >= 60 {
            return None;
        }
        return mins.checked_mul(60)?.checked_add(secs);
    }
    let hours = parts[0].parse::<u64>().ok()?;
    let mins = parts[1].parse::<u64>().ok()?;
    let secs = parts[2].parse::<u64>().ok()?;
    if mins >= 60 || secs >= 60 {
        return None;
    }
    hours
        .checked_mul(3600)?
        .checked_add(mins.checked_mul(60)?)?
        .checked_add(secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meta_parser_preserves_pipes_in_title_and_handles_na() {
        let line = "META|Konser | Bölüm 1|https://cdn.example.com/thumb.jpg|185.4";
        let meta = parse_meta_line(line).expect("geçerli meta");
        assert_eq!(meta.title.as_deref(), Some("Konser | Bölüm 1"));
        assert_eq!(
            meta.thumbnail_url.as_deref(),
            Some("https://cdn.example.com/thumb.jpg")
        );
        assert_eq!(meta.duration_secs, Some(185));

        let partial = parse_meta_line("META|Sade Başlık|NA|NA").expect("kısmi meta");
        assert_eq!(partial.title.as_deref(), Some("Sade Başlık"));
        assert_eq!(partial.thumbnail_url, None);
        assert_eq!(partial.duration_secs, None);

        assert_eq!(parse_meta_line("META|NA|NA|NA"), None);
        assert_eq!(parse_meta_line("META|bozuk_tek_parca"), None);
        assert_eq!(parse_meta_line("NORMAL SATIR"), None);
    }

    #[test]
    fn yt_dlp_progress_parser_handles_valid_na_overflow_and_corrupt_lines() {
        let line = "PROG|downloading|5242880|10485760|NA|1048576.5|5";
        let parsed = parse_yt_dlp_progress_line(line).expect("progress");
        assert!((parsed.percent.expect("pct") - 50.0).abs() < 0.01);
        assert_eq!(parsed.downloaded_bytes, Some(5_242_880));
        assert_eq!(parsed.total_bytes, Some(10_485_760));
        assert_eq!(parsed.speed_bytes_per_sec, Some(1_048_577));
        assert_eq!(parsed.eta_secs, Some(5));
        assert!(!parsed.is_finished);

        // Estimate fallback when exact total is NA
        let est = parse_yt_dlp_progress_line("PROG|downloading|250|NA|1000|NA|NA").expect("est");
        assert!((est.percent.expect("pct") - 25.0).abs() < 0.01);

        // Overflow / negative / NaN / garbage never panics
        for garbage in [
            "PROG|downloading|NA|NA|NA|NA|NA",
            "PROG|downloading|-100|-50|NaN|inf|-1",
            "PROG|downloading|9999999999999999999999999999999999|100|NA|1e309|999999999999999999999",
            "PROG|eksik",
            "not progress at all",
            "",
        ] {
            let _ = parse_yt_dlp_progress_line(garbage);
        }
    }

    #[test]
    fn nm3u8dl_progress_parser_extracts_percent_bytes_speed_and_eta() {
        let line =
            "Vid 1920x1080 | 5000 Kbps ━━━━━ 45/100 45.00% 12.50MB/28.00MB 4.20MBps 00:00:04";
        let parsed = parse_nm3u8dl_progress_line(line).expect("nm3u8dl progress");
        assert!((parsed.percent.expect("pct") - 45.0).abs() < 0.01);
        assert_eq!(parsed.downloaded_bytes, Some(13_107_200));
        assert_eq!(parsed.total_bytes, Some(29_360_128));
        assert_eq!(parsed.speed_bytes_per_sec, Some(4_404_019));
        assert_eq!(parsed.eta_secs, Some(4));

        // Normal INFO log satırı progress sayılmamalı
        let info = "16:30:53.552 INFO : Extracted, there are 4 streams, with 2 basic streams";
        assert_eq!(parse_nm3u8dl_progress_line(info), None);

        // Gerçek N_m3u8DL-RE v0.6.0-beta bitişik sütun biçimleri
        let glued = "Aud stream_6 | en | 6CH ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━   6/16 37.50% 2.41MB/6.42MB615.54KBps00:00:04";
        let g = parse_nm3u8dl_progress_line(glued).expect("bitişik sütunlar ayrıştırılmalı");
        assert!((g.percent.expect("pct") - 37.5).abs() < 0.01);
        assert!(g.downloaded_bytes.expect("dl") > 2_400_000);
        assert!(g.total_bytes.expect("tot") > 6_400_000);
        assert!(g.speed_bytes_per_sec.expect("spd") > 600_000);
        assert_eq!(g.eta_secs, Some(4));

        let done_glued = "Vid 224x100 | 494 Kbps | 24 ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━184/184 100.00%43.12MB - 00:00:00";
        let dg = parse_nm3u8dl_progress_line(done_glued).expect("100% bitişik sütun");
        assert!((dg.percent.expect("pct") - 100.0).abs() < 0.01);
        assert!(dg.downloaded_bytes.expect("dl") > 45_000_000);
        assert_eq!(dg.total_bytes, dg.downloaded_bytes);
        assert!(dg.is_finished);

        let init_dash =
            "Vid 192x144 | 482 Kbps  ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━ 1/16 6.25% -0.00Bps00:00:00";
        let id = parse_nm3u8dl_progress_line(init_dash).expect("başlangıç -0.00Bps satırı");
        assert!((id.percent.expect("pct") - 6.25).abs() < 0.01);
        assert_eq!(id.eta_secs, Some(0));
    }

    #[test]
    fn monotonic_tracker_never_jumps_backward_and_clamps_bounds() {
        let mut tracker = MonotonicProgressTracker::new();

        let s1 = tracker.apply(ParsedProgress {
            percent: Some(35.0),
            downloaded_bytes: Some(3_500),
            total_bytes: Some(10_000),
            speed_bytes_per_sec: Some(500),
            eta_secs: Some(13),
            is_finished: false,
        });
        assert!((s1.percent - 35.0).abs() < 0.001);
        assert_eq!(s1.downloaded_bytes, 3_500);

        // Geriye zıplayan değer yok sayılmalı
        let s2 = tracker.apply(ParsedProgress {
            percent: Some(12.0),
            downloaded_bytes: Some(1_200),
            total_bytes: Some(10_000),
            speed_bytes_per_sec: Some(400),
            eta_secs: Some(20),
            is_finished: false,
        });
        assert!((s2.percent - 35.0).abs() < 0.001);
        assert_eq!(s2.downloaded_bytes, 3_500);

        // Aşırı yüzde 100.0'a kırpılmalı, NaN görmezden gelinmeli
        let s3 = tracker.apply(ParsedProgress {
            percent: Some(f64::NAN),
            downloaded_bytes: None,
            total_bytes: None,
            speed_bytes_per_sec: None,
            eta_secs: None,
            is_finished: false,
        });
        assert!((s3.percent - 35.0).abs() < 0.001);

        let s4 = tracker.apply(ParsedProgress {
            percent: Some(142.5),
            downloaded_bytes: Some(11_000),
            total_bytes: Some(10_000),
            speed_bytes_per_sec: None,
            eta_secs: None,
            is_finished: false,
        });
        assert!((s4.percent - 100.0).abs() < 0.001);
        assert_eq!(s4.downloaded_bytes, 11_000);
        assert_eq!(s4.total_bytes, Some(11_000));

        // Reset -> sıfırlanmalı
        tracker.reset_to_zero();
        let reset = tracker.snapshot();
        assert!((reset.percent - 0.0).abs() < f64::EPSILON);
        assert_eq!(reset.downloaded_bytes, 0);
        assert_eq!(reset.total_bytes, None);
    }

    #[test]
    fn decode_output_line_tolerates_invalid_utf8_and_ansi_codes() {
        let raw = b"\x1b[32mMETA|\xff\xfeBozuk\x1b[0m|NA|42\r\n";
        let decoded = decode_output_line(raw);
        assert!(decoded.starts_with("META|"));
        assert!(decoded.ends_with("|NA|42"));
        assert!(!decoded.contains('\x1b'));
        let meta = parse_meta_line(&decoded).expect("geçersiz utf8 lossy olarak çözülmeli");
        assert_eq!(meta.duration_secs, Some(42));
    }

    #[test]
    fn merging_status_lines_are_detected() {
        assert!(is_merging_status_line(
            "[Merger] Merging formats into \"out.mp4\""
        ));
        assert!(is_merging_status_line(
            "[ExtractAudio] Destination: out.mp3"
        ));
        assert!(is_merging_status_line(
            "16:31:00.100 INFO : Start muxing..."
        ));
        assert!(is_merging_status_line(
            "12:22:58.578 INFO : Binary merging..."
        ));
        assert!(is_merging_status_line(
            "12:22:58.591 WARN : Muxing to media.MUX.mp4"
        ));
        // İndirme başlangıcındaki uyarı satırı erken `Merging` tetiklememeli
        assert!(!is_merging_status_line(
            "12:22:57.632 WARN : MuxAfterDone is detected, binary merging is automatically enabled"
        ));
        assert!(!is_merging_status_line(
            "PROG|downloading|100|1000|NA|50|18"
        ));
    }
}
