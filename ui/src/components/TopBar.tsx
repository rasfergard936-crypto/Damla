import { Settings } from "lucide-react";

interface TopBarProps {
  onOpenSettings: () => void;
  showSettingsButton: boolean;
}

export function TopBar({ onOpenSettings, showSettingsButton }: TopBarProps) {
  return (
    <header className="h-12 shrink-0 border-b border-[var(--damla-border)] bg-[var(--damla-surface)]">
      <div className="mx-auto flex h-full max-w-[680px] items-center justify-between px-4">
        <span className="text-[15px] font-semibold tracking-tight text-[var(--damla-text)]">
          Damla
        </span>
        {showSettingsButton ? (
          <button
            type="button"
            onClick={onOpenSettings}
            aria-label="Ayarlar"
            title="Ayarlar"
            className="inline-flex h-8 w-8 cursor-pointer items-center justify-center rounded-md text-[var(--damla-text-secondary)] transition-colors hover:bg-[var(--damla-bg)] hover:text-[var(--damla-text)]"
          >
            <Settings className="h-4 w-4" strokeWidth={1.75} />
          </button>
        ) : (
          <span className="h-8 w-8" aria-hidden="true" />
        )}
      </div>
    </header>
  );
}
