import type { BootstrapStatusEvent } from "../types";
import { formatPercent } from "../utils/format";

interface BootstrapScreenProps {
  status: BootstrapStatusEvent;
  onRetry: () => void;
}

export function BootstrapScreen({ status, onRetry }: BootstrapScreenProps) {
  const isFailed = status.phase === "failed";
  const hasDeterminateProgress =
    status.phase === "preparing" && status.progress_percent > 0 && status.progress_percent < 100;

  return (
    <main className="mx-auto flex w-full max-w-[680px] flex-1 flex-col items-center justify-center px-4 py-16">
      <div className="w-full max-w-[380px] space-y-3">
        <div className="flex items-center justify-between gap-3">
          <p
            className={
              isFailed
                ? "text-sm text-[var(--damla-error)]"
                : "text-sm text-[var(--damla-text)]"
            }
          >
            {status.message || "Damla ilk kullanım için hazırlanıyor..."}
          </p>
          {hasDeterminateProgress && (
            <span className="shrink-0 text-xs text-[var(--damla-text-secondary)] tabular-nums">
              {formatPercent(status.progress_percent)}
            </span>
          )}
        </div>

        <div
          role="progressbar"
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={Math.round(status.progress_percent)}
          className="h-[3px] w-full overflow-hidden rounded-sm bg-[var(--damla-border)]"
        >
          {isFailed ? (
            <div className="h-full w-full bg-[var(--damla-error)]" />
          ) : hasDeterminateProgress ? (
            <div
              className="h-full bg-[var(--damla-accent)] transition-[width] duration-200"
              style={{ width: `${Math.min(100, Math.max(2, status.progress_percent))}%` }}
            />
          ) : (
            <div className="damla-indeterminate-bar h-full bg-[var(--damla-accent)]" />
          )}
        </div>

        {isFailed && (
          <div className="pt-2">
            <button
              type="button"
              onClick={onRetry}
              className="inline-flex h-8 cursor-pointer items-center rounded-md border border-[var(--damla-border)] bg-[var(--damla-surface)] px-3 text-xs font-medium text-[var(--damla-text)] transition-colors hover:bg-[var(--damla-bg)]"
            >
              Tekrar Dene
            </button>
          </div>
        )}
      </div>
    </main>
  );
}
