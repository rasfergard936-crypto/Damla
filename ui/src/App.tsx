import { Settings } from "lucide-react";

export function App() {
  return (
    <div className="min-h-full bg-[var(--damla-bg)] text-[var(--damla-text)]">
      <header className="h-12 border-b border-[var(--damla-border)] bg-[var(--damla-surface)]">
        <div className="mx-auto flex h-full max-w-[680px] items-center justify-between px-4">
          <span className="text-sm font-semibold tracking-tight">Damla</span>
          <button
            type="button"
            aria-label="Ayarlar"
            className="inline-flex h-8 w-8 items-center justify-center rounded-md text-[var(--damla-text-secondary)] hover:bg-[var(--damla-bg)] hover:text-[var(--damla-text)]"
          >
            <Settings className="h-4 w-4" strokeWidth={1.75} />
          </button>
        </div>
      </header>

      <main className="mx-auto max-w-[680px] px-4 py-12">
        <p className="text-center text-sm text-[var(--damla-text-secondary)]">
          İndirmek için bir video bağlantısı yapıştırın.
        </p>
      </main>
    </div>
  );
}

export default App;
