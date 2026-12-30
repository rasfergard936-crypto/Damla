import type { DownloadJob } from "../types";
import { DownloadRow } from "./DownloadRow";

interface DownloadListProps {
  jobs: DownloadJob[];
  busyIds: ReadonlySet<string>;
  rowErrors: Readonly<Record<string, string>>;
  onPause: (jobId: string) => void;
  onResume: (jobId: string) => void;
  onCancel: (jobId: string) => void;
  onRetry: (jobId: string) => void;
  onRemove: (jobId: string) => void;
  onPlay: (jobId: string) => void;
  onReveal: (jobId: string) => void;
}

export function DownloadList({
  jobs,
  busyIds,
  rowErrors,
  onPause,
  onResume,
  onCancel,
  onRetry,
  onRemove,
  onPlay,
  onReveal,
}: DownloadListProps) {
  if (jobs.length === 0) {
    return (
      <p className="py-16 text-center text-sm text-[var(--damla-text-secondary)]">
        İndirmek için bir video bağlantısı yapıştırın.
      </p>
    );
  }

  return (
    <ul className="divide-y divide-[var(--damla-border)] overflow-hidden rounded-lg border border-[var(--damla-border)] bg-[var(--damla-surface)]">
      {jobs.map((job) => (
        <DownloadRow
          key={job.id}
          job={job}
          rowError={rowErrors[job.id] ?? null}
          busy={busyIds.has(job.id)}
          onPause={onPause}
          onResume={onResume}
          onCancel={onCancel}
          onRetry={onRetry}
          onRemove={onRemove}
          onPlay={onPlay}
          onReveal={onReveal}
        />
      ))}
    </ul>
  );
}
