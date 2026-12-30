#![forbid(unsafe_code)]

use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use damla_shared::{decode_output_line, strip_ansi_codes};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio::sync::{mpsc, watch};

use crate::engine::media::JobControlSignal;
use crate::logging::AppLogger;
use crate::platform_process::{ProcessError, ProcessRegistry};

const MAX_LINE_BYTES: usize = 64 * 1024;
const MAX_TAIL_BYTES: usize = 16 * 1024;
const POST_EXIT_DRAIN_TIMEOUT: Duration = Duration::from_secs(2);
const CONSOLE_FRAME_IDLE_FLUSH: Duration = Duration::from_millis(150);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamSource {
    Stdout,
    Stderr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamFraming {
    /// Satır sonu (`\n` veya `\r`) ile ayrılmış çıktılar (`yt-dlp --newline`).
    LineDelimited,
    /// Satır sonunun yanında Spectre.Console tarzı satırsız canlı ilerleme/günlük çerçeveleri
    /// (`N_m3u8DL-RE --no-ansi-color`) için sınır tabanlı canlı ayırma.
    LineOrConsoleFrames,
}

#[derive(Debug)]
pub struct StreamLine {
    pub source: StreamSource,
    pub text: String,
}

#[derive(Debug)]
pub enum StreamRunOutcome {
    Exited {
        status: ExitStatus,
        combined_tail: String,
    },
    Interrupted(JobControlSignal),
}

#[derive(Debug, Clone, Copy)]
pub struct StreamCommandSpec<'a> {
    pub program: &'a Path,
    pub args: &'a [String],
    pub env: &'a [(&'a str, &'a str)],
    pub framing: StreamFraming,
    pub work_dir: &'a Path,
    pub job_id: &'a str,
}

/// İzole bir alt süreci (`ProcessRegistry` üzerinden `stdin=null` + süreç grubu/Job Object)
/// çalıştırır, stdout/stderr satırlarını paniksiz ve canlı olarak `on_line` geri çağrısına iletir
/// ve `Pause` / `Cancel` sinyalinde tüm alt süreç grubunu anında temiz sonlandırır.
pub async fn run_streaming_command<F>(
    processes: &ProcessRegistry,
    spec: StreamCommandSpec<'_>,
    logger: &AppLogger,
    control_rx: &mut watch::Receiver<JobControlSignal>,
    mut on_line: F,
) -> Result<StreamRunOutcome, ProcessError>
where
    F: FnMut(&StreamLine),
{
    let initial = *control_rx.borrow();
    if initial != JobControlSignal::Running {
        return Ok(StreamRunOutcome::Interrupted(initial));
    }

    logger.command(spec.job_id, spec.program, spec.args).await;

    let mut cmd = Command::new(spec.program);
    cmd.args(spec.args)
        .current_dir(spec.work_dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for &(key, val) in spec.env {
        cmd.env(key, val);
    }

    let mut child = processes.spawn(cmd)?;
    let stdout = child.take_stdout();
    let stderr = child.take_stderr();

    let (tx, mut rx) = mpsc::channel::<StreamLine>(256);
    let framing = spec.framing;

    let stdout_task = stdout.map(|out| {
        let tx_out = tx.clone();
        tokio::spawn(async move {
            match framing {
                StreamFraming::LineDelimited => {
                    pump_reader_lines(out, StreamSource::Stdout, tx_out).await;
                }
                StreamFraming::LineOrConsoleFrames => {
                    pump_reader_console_frames(out, StreamSource::Stdout, tx_out).await;
                }
            }
        })
    });
    let stderr_task = stderr.map(|err| {
        let tx_err = tx.clone();
        tokio::spawn(async move {
            match framing {
                StreamFraming::LineDelimited => {
                    pump_reader_lines(err, StreamSource::Stderr, tx_err).await;
                }
                StreamFraming::LineOrConsoleFrames => {
                    pump_reader_console_frames(err, StreamSource::Stderr, tx_err).await;
                }
            }
        })
    });
    drop(tx);

    let mut tail = String::new();
    let mut exit_status: Option<ExitStatus> = None;
    let mut pipes_closed = false;

    loop {
        if exit_status.is_some() {
            break;
        }

        if pipes_closed {
            tokio::select! {
                biased;
                changed = control_rx.changed() => {
                    let sig = if changed.is_ok() {
                        *control_rx.borrow()
                    } else {
                        JobControlSignal::Cancel
                    };
                    if sig != JobControlSignal::Running {
                        child.terminate_async().await;
                        if let Some(t) = stdout_task { t.abort(); }
                        if let Some(t) = stderr_task { t.abort(); }
                        return Ok(StreamRunOutcome::Interrupted(sig));
                    }
                }
                wait_res = child.wait() => {
                    exit_status = Some(wait_res.map_err(ProcessError::Spawn)?);
                    break;
                }
            }
            continue;
        }

        tokio::select! {
            biased;
            changed = control_rx.changed() => {
                let sig = if changed.is_ok() {
                    *control_rx.borrow()
                } else {
                    JobControlSignal::Cancel
                };
                if sig != JobControlSignal::Running {
                    child.terminate_async().await;
                    if let Some(t) = stdout_task { t.abort(); }
                    if let Some(t) = stderr_task { t.abort(); }
                    return Ok(StreamRunOutcome::Interrupted(sig));
                }
            }
            maybe_line = rx.recv() => {
                match maybe_line {
                    Some(line) => {
                        append_tail(&mut tail, &line.text);
                        on_line(&line);
                    }
                    None => {
                        // Her iki akış da kapandı; çıkış beklenirken kontrol sinyalleri dinlenmeye devam eder.
                        pipes_closed = true;
                    }
                }
            }
            wait_res = child.wait() => {
                exit_status = Some(wait_res.map_err(ProcessError::Spawn)?);
                break;
            }
        }
    }

    // Süreç çıktıktan sonra tamponda kalan son satırları kısa bir zaman aşımıyla tüket.
    let drain_deadline = tokio::time::Instant::now() + POST_EXIT_DRAIN_TIMEOUT;
    loop {
        let remaining = drain_deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        match tokio::time::timeout(remaining, rx.recv()).await {
            Ok(Some(line)) => {
                append_tail(&mut tail, &line.text);
                on_line(&line);
            }
            Ok(None) | Err(_) => break,
        }
    }

    if let Some(t) = stdout_task {
        t.abort();
    }
    if let Some(t) = stderr_task {
        t.abort();
    }

    let status = match exit_status {
        Some(s) => s,
        None => child.wait().await.map_err(ProcessError::Spawn)?,
    };

    Ok(StreamRunOutcome::Exited {
        status,
        combined_tail: tail,
    })
}

async fn pump_reader_lines<R>(mut reader: R, source: StreamSource, tx: mpsc::Sender<StreamLine>)
where
    R: AsyncRead + Unpin,
{
    let mut chunk = [0u8; 4096];
    let mut pending = Vec::<u8>::with_capacity(512);

    loop {
        let read_n = match reader.read(&mut chunk).await {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => break,
        };

        for &byte in &chunk[..read_n] {
            if byte == b'\n' || byte == b'\r' {
                if !pending.is_empty() {
                    let decoded = decode_output_line(&pending);
                    pending.clear();
                    if !decoded.is_empty()
                        && tx
                            .send(StreamLine {
                                source,
                                text: decoded,
                            })
                            .await
                            .is_err()
                    {
                        return;
                    }
                }
            } else if pending.len() < MAX_LINE_BYTES {
                pending.push(byte);
            }
        }
    }

    if !pending.is_empty() {
        let decoded = decode_output_line(&pending);
        if !decoded.is_empty() {
            let _ = tx
                .send(StreamLine {
                    source,
                    text: decoded,
                })
                .await;
        }
    }
}

fn append_tail(tail: &mut String, line: &str) {
    if !tail.is_empty() {
        tail.push('\n');
    }
    tail.push_str(line);
    if tail.len() > MAX_TAIL_BYTES {
        let mut cut = tail.len() - MAX_TAIL_BYTES;
        while cut < tail.len() && !tail.is_char_boundary(cut) {
            cut += 1;
        }
        tail.drain(..cut);
    }
}

async fn pump_reader_console_frames<R>(
    mut reader: R,
    source: StreamSource,
    tx: mpsc::Sender<StreamLine>,
) where
    R: AsyncRead + Unpin,
{
    let mut chunk = [0u8; 4096];
    let mut raw_tail = Vec::<u8>::with_capacity(8);
    let mut pending = String::with_capacity(1024);

    loop {
        let read_outcome = if pending.is_empty() {
            Some(reader.read(&mut chunk).await)
        } else {
            tokio::time::timeout(CONSOLE_FRAME_IDLE_FLUSH, reader.read(&mut chunk))
                .await
                .ok()
        };

        let read_n = match read_outcome {
            None => {
                // Akış kısa süre durakladı; bekleyen son çerçeveyi canlı ilet.
                let flushed = pending.trim().to_owned();
                pending.clear();
                if !flushed.is_empty()
                    && tx
                        .send(StreamLine {
                            source,
                            text: flushed,
                        })
                        .await
                        .is_err()
                {
                    return;
                }
                continue;
            }
            Some(Ok(0)) | Some(Err(_)) => break,
            Some(Ok(n)) => n,
        };

        raw_tail.extend_from_slice(&chunk[..read_n]);
        let decoded_piece = decode_utf8_streaming(&mut raw_tail);
        if decoded_piece.is_empty() {
            continue;
        }

        let cleaned = strip_ansi_codes(&decoded_piece);
        pending.push_str(&cleaned);

        for frame in extract_complete_console_frames(&mut pending) {
            if tx
                .send(StreamLine {
                    source,
                    text: frame,
                })
                .await
                .is_err()
            {
                return;
            }
        }

        if pending.len() >= MAX_LINE_BYTES {
            let forced = pending.trim().to_owned();
            pending.clear();
            if !forced.is_empty()
                && tx
                    .send(StreamLine {
                        source,
                        text: forced,
                    })
                    .await
                    .is_err()
            {
                return;
            }
        }
    }

    if !raw_tail.is_empty() {
        let lossy = String::from_utf8_lossy(&raw_tail);
        pending.push_str(&strip_ansi_codes(&lossy));
        raw_tail.clear();
    }

    for frame in extract_complete_console_frames(&mut pending) {
        if tx
            .send(StreamLine {
                source,
                text: frame,
            })
            .await
            .is_err()
        {
            return;
        }
    }

    let remaining = pending.trim().to_owned();
    if !remaining.is_empty() {
        let _ = tx
            .send(StreamLine {
                source,
                text: remaining,
            })
            .await;
    }
}

/// Çok baytlı UTF-8 karakterleri (`━` gibi) `read()` sınırında bölmeden çözer;
/// sonda kalan en fazla 3 eksik UTF-8 baytını sonraki okuma için `buf` içinde bırakır.
fn decode_utf8_streaming(buf: &mut Vec<u8>) -> String {
    let mut out = String::new();
    let mut consumed = 0;

    while consumed < buf.len() {
        match std::str::from_utf8(&buf[consumed..]) {
            Ok(valid) => {
                out.push_str(valid);
                consumed = buf.len();
                break;
            }
            Err(err) => {
                let valid_len = err.valid_up_to();
                if valid_len > 0 {
                    if let Ok(valid) = std::str::from_utf8(&buf[consumed..consumed + valid_len]) {
                        out.push_str(valid);
                    }
                    consumed += valid_len;
                }
                if let Some(invalid_len) = err.error_len() {
                    out.push('\u{FFFD}');
                    consumed += invalid_len;
                } else {
                    // Eksik çok-baytlı UTF-8 dizisi; bir sonraki chunk ile tamamlanacak.
                    break;
                }
            }
        }
    }

    if consumed > 0 {
        buf.drain(..consumed);
    }
    out
}

/// `pending` içindeki tamamlanmış satır ve `N_m3u8DL-RE` konsol çerçevelerini ayırır;
/// en sondaki henüz bitmemiş kısmi çerçeveyi `pending` içinde bırakır.
fn extract_complete_console_frames(pending: &mut String) -> Vec<String> {
    let mut frames = Vec::new();

    loop {
        if let Some(nl_pos) = pending.find(['\n', '\r']) {
            let candidate = pending[..nl_pos].trim().to_owned();
            pending.drain(..=nl_pos);
            if !candidate.is_empty() {
                frames.push(candidate);
            }
            continue;
        }

        if let Some(split_pos) = find_next_console_frame_boundary(pending) {
            let candidate = pending[..split_pos].trim().to_owned();
            pending.drain(..split_pos);
            if !candidate.is_empty() {
                frames.push(candidate);
            }
            continue;
        }

        break;
    }

    frames
}

/// `N_m3u8DL-RE --no-ansi-color` akışında `\n` olmadan birleşen yeni kayıt başlangıçlarını bulur:
/// - `HH:MM:SS.mmm ` günlük zaman damgası (ör. `12:24:36.075 INFO : ...`)
/// - Yeni akış ilerleme satırı başlangıcı (`Vid `, `Aud `, `Sub ` — `INFO : Vid ...` ve
///   `Start downloading...Vid ...` gibi günlük içi bağlamlar hariç).
fn find_next_console_frame_boundary(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    if bytes.len() < 5 {
        return None;
    }

    for (idx, _) in text.char_indices() {
        if idx == 0 {
            continue;
        }
        let rest = &text[idx..];
        if starts_with_log_timestamp(rest) {
            return Some(idx);
        }
        if (rest.starts_with("Vid ") || rest.starts_with("Aud ") || rest.starts_with("Sub "))
            && !is_embedded_track_description(&text[..idx])
        {
            return Some(idx);
        }
    }

    None
}

fn starts_with_log_timestamp(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 13
        && b[0].is_ascii_digit()
        && b[1].is_ascii_digit()
        && b[2] == b':'
        && b[3].is_ascii_digit()
        && b[4].is_ascii_digit()
        && b[5] == b':'
        && b[6].is_ascii_digit()
        && b[7].is_ascii_digit()
        && b[8] == b'.'
        && b[9].is_ascii_digit()
        && b[10].is_ascii_digit()
        && b[11].is_ascii_digit()
        && b[12] == b' '
}

fn is_embedded_track_description(prefix: &str) -> bool {
    let trimmed = prefix.trim_end();
    trimmed.ends_with(':') || trimmed.ends_with("...")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn console_frame_splitter_separates_real_nm3u8dl_newline_free_stream() {
        let mut buf = String::from(
            "12:24:32.312 INFO : Start downloading...Vid 192x144 | 482 Kbps\
             12:24:32.440 INFO : [0x1]: Audio, aac (mp4a), 379 kb/s\
             Vid 192x144 | 482 Kbps  ━━━ 1/16 6.25% -0.00Bps00:00:00\
             Aud stream_6 | en | 6CH ━━━   6/16 37.50% 2.41MB/6.42MB615.54KBps00:00:04\
             12:24:36.075 INFO : Binary merging...\
             12:24:36.088 WARN : Muxing to media.MUX.mp4",
        );

        let frames = extract_complete_console_frames(&mut buf);
        assert_eq!(
            frames,
            vec![
                "12:24:32.312 INFO : Start downloading...Vid 192x144 | 482 Kbps",
                "12:24:32.440 INFO : [0x1]: Audio, aac (mp4a), 379 kb/s",
                "Vid 192x144 | 482 Kbps  ━━━ 1/16 6.25% -0.00Bps00:00:00",
                "Aud stream_6 | en | 6CH ━━━   6/16 37.50% 2.41MB/6.42MB615.54KBps00:00:04",
                "12:24:36.075 INFO : Binary merging...",
            ]
        );
        assert_eq!(buf, "12:24:36.088 WARN : Muxing to media.MUX.mp4");
    }

    #[test]
    fn decode_utf8_streaming_preserves_split_multibyte_progress_bar_chars() {
        // `━` = E2 94 81; iki parça halinde gelince bozulmamalı.
        let mut raw = vec![b'a', 0xE2, 0x94];
        assert_eq!(decode_utf8_streaming(&mut raw), "a");
        assert_eq!(raw, vec![0xE2, 0x94]);

        raw.extend_from_slice(&[0x81, b'b']);
        assert_eq!(decode_utf8_streaming(&mut raw), "━b");
        assert!(raw.is_empty());
    }
}
