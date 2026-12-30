import { Clipboard, X } from "lucide-react";

interface ClipboardBannerProps {
  url: string;
  onUse: () => void;
  onDismiss: () => void;
}

export function ClipboardBanner({ url, onUse, onDismiss }: ClipboardBannerProps) {
  return (
    <div className="flex items-center justify-between gap-2 rounded-lg border border-[var(--damla-border)] bg-[var(--damla-surface)] px-3 py-2 text-xs">
      <div className="flex min-w-0 flex-1 items-center gap-2">
        <Clipboard
          className="h-3.5 w-3.5 shrink-0 text-[var(--damla-text-secondary)]"
          strokeWidth={1.75}
        />
        <span className="shrink-0 text-[var(--damla-text-secondary)]">Panoda bağlantı var:</span>
        <span className="truncate text-[var(--damla-text)]" title={url}>
          {url}
        </span>
      </div>
      <div className="flex shrink-0 items-center gap-1">
        <button
          type="button"
          onClick={onUse}
          className="h-6 cursor-pointer rounded-md border border-[var(--damla-border)] bg-[var(--damla-bg)] px-2 text-xs font-medium text-[var(--damla-text)] transition-colors hover:bg-[var(--damla-border)]"
        >
          Yapıştır
        </button>
        <button
          type="button"
          onClick={onDismiss}
          aria-label="Öneriyi kapat"
          title="Kapat"
          className="inline-flex h-6 w-6 cursor-pointer items-center justify-center rounded-md text-[var(--damla-text-secondary)] transition-colors hover:bg-[var(--damla-bg)] hover:text-[var(--damla-text)]"
        >
          <X className="h-3.5 w-3.5" strokeWidth={1.75} />
        </button>
      </div>
    </div>
  );
}
