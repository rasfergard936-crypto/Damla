#![forbid(unsafe_code)]

use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use damla_shared::decode_output_line;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio::sync::{mpsc, watch};

use crate::engine::media::JobControlSignal;
use crate::logging::AppLogger;
use crate::platform_process::{ProcessError, ProcessRegistry};

const MAX_LINE_BYTES: usize = 64 * 1024;
const MAX_TAIL_BYTES: usize = 16 * 1024;
const POST_EXIT_DRAIN_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamSource {
    Stdout,
    Stderr,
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

    let mut child = processes.spawn(cmd)?;
    let stdout = child.take_stdout();
    let stderr = child.take_stderr();

    let (tx, mut rx) = mpsc::channel::<StreamLine>(256);

    let stdout_task = stdout.map(|out| {
        let tx_out = tx.clone();
        tokio::spawn(async move {
            pump_reader_lines(out, StreamSource::Stdout, tx_out).await;
        })
    });
    let stderr_task = stderr.map(|err| {
        let tx_err = tx.clone();
        tokio::spawn(async move {
            pump_reader_lines(err, StreamSource::Stderr, tx_err).await;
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
