import { useState } from "react";
import { Film, FolderOpen, Music, Pause, Play, RotateCw, X } from "lucide-react";

import type { DownloadJob } from "../types";
import {
  displayTitleForJob,
  formatBytes,
  formatEta,
  formatPercent,
  formatSpeed,
  formatStatusLabel,
} from "../utils/format";

interface DownloadRowProps {
  job: DownloadJob;
  rowError: string | null;
  busy: boolean;
  onPause: (jobId: string) => void;
  onResume: (jobId: string) => void;
  onCancel: (jobId: string) => void;
  onRetry: (jobId: string) => void;
  onRemove: (jobId: string) => void;
  onPlay: (jobId: string) => void;
  onReveal: (jobId: string) => void;
}

export function DownloadRow({
  job,
  rowError,
  busy,
  onPause,
  onResume,
  onCancel,
  onRetry,
  onRemove,
  onPlay,
  onReveal,
}: DownloadRowProps) {
  const [brokenThumbUrl, setBrokenThumbUrl] = useState<string | null>(null);
  const thumbBroken =
    brokenThumbUrl !== null && brokenThumbUrl === job.thumbnail_url;

  const title = displayTitleForJob(job);
  const clampedPercent = Number.isFinite(job.progress_percent)
    ? Math.min(100, Math.max(0, job.progress_percent))
    : 0;

  const isRunning =
    job.status === "queued" ||
    job.status === "preparing" ||
    job.status === "downloading" ||
    job.status === "merging";
  const isIndeterminate = job.status === "preparing" || job.status === "merging";

  const speedText = job.status === "downloading" ? formatSpeed(job.speed_bytes_per_sec) : null;
  const etaText = job.status === "downloading" ? formatEta(job.eta_secs) : null;
  const completedSize =
    job.status === "completed" && job.total_bytes && job.total_bytes > 0
      ? formatBytes(job.total_bytes)
      : null;
  const formatTag = job.format === "audio_mp3" ? "MP3" : "MP4";

  const actionButtonClass =
    "inline-flex h-8 w-8 cursor-pointer items-center justify-center rounded-md text-[var(--damla-text-secondary)] transition-colors hover:bg-[var(--damla-bg)] hover:text-[var(--damla-text)] disabled:cursor-not-allowed disabled:opacity-40";

  return (
    <li className="flex items-center gap-3 px-3 py-3">
      <div className="flex aspect-video w-24 shrink-0 items-center justify-center overflow-hidden rounded-sm border border-[var(--damla-border)] bg-[var(--damla-bg)]">
        {job.thumbnail_url && !thumbBroken ? (
          <img
            src={job.thumbnail_url}
            alt=""
            loading="lazy"
            referrerPolicy="no-referrer"
            onError={() => setBrokenThumbUrl(job.thumbnail_url)}
            className="h-full w-full object-cover"
          />
        ) : job.format === "audio_mp3" ? (
          <Music
            className="h-4 w-4 text-[var(--damla-text-secondary)]"
            strokeWidth={1.75}
            aria-hidden="true"
          />
        ) : (
          <Film
            className="h-4 w-4 text-[var(--damla-text-secondary)]"
            strokeWidth={1.75}
            aria-hidden="true"
          />
        )}
      </div>

      <div className="min-w-0 flex-1 space-y-1.5">
        <p className="truncate text-sm font-medium text-[var(--damla-text)]" title={title}>
          {title}
        </p>

        <div
          role="progressbar"
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={isIndeterminate ? undefined : Math.round(clampedPercent)}
          className="h-[3px] w-full overflow-hidden rounded-sm bg-[var(--damla-border)]"
        >
          {isIndeterminate ? (
            <div className="damla-indeterminate-bar h-full bg-[var(--damla-accent)]" />
          ) : job.status === "completed" ? (
            <div className="h-full w-full bg-[var(--damla-success)]" />
          ) : job.status === "failed" ? (
            <div className="h-full w-full bg-[var(--damla-error)]" />
          ) : job.status === "paused" ? (
            <div
              className="h-full bg-[var(--damla-text-secondary)]"
              style={{ width: `${clampedPercent}%` }}
            />
          ) : (
            <div
              className="h-full bg-[var(--damla-accent)] transition-[width] duration-150"
              style={{ width: `${clampedPercent}%` }}
            />
          )}
        </div>

        <div className="flex min-w-0 items-center gap-1.5 text-xs tabular-nums">
          {rowError ? (
            <span className="truncate text-[var(--damla-error)]" title={rowError}>
              {rowError}
            </span>
          ) : job.status === "failed" ? (
            <span
              className="truncate text-[var(--damla-error)]"
              title={job.error_message ?? "İndirme sırasında bir sorun oluştu."}
            >
              {job.error_message ?? "İndirme sırasında bir sorun oluştu."}
            </span>
          ) : (
            <>
              <span
                className={
                  job.status === "completed"
                    ? "shrink-0 font-medium text-[var(--damla-success)]"
                    : "shrink-0 text-[var(--damla-text-secondary)]"
                }
              >
                {formatStatusLabel(job.status)}
              </span>

              {job.status === "downloading" && (
                <>
                  <span className="text-[var(--damla-text-secondary)]">·</span>
                  <span className="text-[var(--damla-text-secondary)]">
                    {formatPercent(clampedPercent)}
                  </span>
                  {speedText && (
                    <>
                      <span className="text-[var(--damla-text-secondary)]">·</span>
                      <span className="text-[var(--damla-text-secondary)]">{speedText}</span>
                    </>
                  )}
                  {etaText && (
                    <>
                      <span className="text-[var(--damla-text-secondary)]">·</span>
                      <span className="truncate text-[var(--damla-text-secondary)]">{etaText}</span>
                    </>
                  )}
                </>
              )}

              {job.status === "paused" && clampedPercent > 0 && (
                <>
                  <span className="text-[var(--damla-text-secondary)]">·</span>
                  <span className="text-[var(--damla-text-secondary)]">
                    {formatPercent(clampedPercent)}
                  </span>
                </>
              )}

              {job.status === "completed" && (
                <>
                  {completedSize && (
                    <>
                      <span className="text-[var(--damla-text-secondary)]">·</span>
                      <span className="text-[var(--damla-text-secondary)]">{completedSize}</span>
                    </>
                  )}
                  <span className="text-[var(--damla-text-secondary)]">·</span>
                  <span className="text-[var(--damla-text-secondary)]">{formatTag}</span>
                </>
              )}
            </>
          )}
        </div>
      </div>

      <div className="flex shrink-0 items-center gap-0.5">
        {isRunning && (
          <>
            <button
              type="button"
              disabled={busy}
              onClick={() => onPause(job.id)}
              aria-label="Duraklat"
              title="Duraklat"
              className={actionButtonClass}
            >
              <Pause className="h-4 w-4" strokeWidth={1.75} />
            </button>
            <button
              type="button"
              disabled={busy}
              onClick={() => onCancel(job.id)}
              aria-label="İptal Et"
              title="İptal Et"
              className={actionButtonClass}
            >
              <X className="h-4 w-4" strokeWidth={1.75} />
            </button>
          </>
        )}

        {job.status === "paused" && (
          <>
            <button
              type="button"
              disabled={busy}
              onClick={() => onResume(job.id)}
              aria-label="Devam Et"
              title="Devam Et"
              className={actionButtonClass}
            >
              <Play className="h-4 w-4" strokeWidth={1.75} />
            </button>
            <button
              type="button"
              disabled={busy}
              onClick={() => onCancel(job.id)}
              aria-label="İptal Et"
              title="İptal Et"
              className={actionButtonClass}
            >
              <X className="h-4 w-4" strokeWidth={1.75} />
            </button>
          </>
        )}

        {job.status === "failed" && (
          <>
            <button
              type="button"
              disabled={busy}
              onClick={() => onRetry(job.id)}
              aria-label="Tekrar Dene"
              title="Tekrar Dene"
              className={actionButtonClass}
            >
              <RotateCw className="h-4 w-4" strokeWidth={1.75} />
            </button>
            <button
              type="button"
              disabled={busy}
              onClick={() => onRemove(job.id)}
              aria-label="Listeden Kaldır"
              title="Listeden Kaldır"
              className={actionButtonClass}
            >
              <X className="h-4 w-4" strokeWidth={1.75} />
            </button>
          </>
        )}

        {job.status === "completed" && (
          <>
            <button
              type="button"
              disabled={busy}
              onClick={() => onPlay(job.id)}
              aria-label="Oynat"
              title="Oynat"
              className={actionButtonClass}
            >
              <Play className="h-4 w-4" strokeWidth={1.75} />
            </button>
            <button
              type="button"
              disabled={busy}
              onClick={() => onReveal(job.id)}
              aria-label="Klasörde Göster"
              title="Klasörde Göster"
              className={actionButtonClass}
            >
              <FolderOpen className="h-4 w-4" strokeWidth={1.75} />
            </button>
            <button
              type="button"
              disabled={busy}
              onClick={() => onRemove(job.id)}
              aria-label="Listeden Kaldır"
              title="Listeden Kaldır"
              className={actionButtonClass}
            >
              <X className="h-4 w-4" strokeWidth={1.75} />
            </button>
          </>
        )}
      </div>
    </li>
  );
}
