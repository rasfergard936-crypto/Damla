import { useEffect, useState } from "react";
import {
  ChevronDown,
  ChevronRight,
  ExternalLink,
  FolderOpen,
  Link2,
  RefreshCw,
  X,
} from "lucide-react";

import {
  checkToolUpdates,
  getBrowserExtensionStatus,
  getOpenSourceLicenses,
  openExternalUrl,
  pickDownloadFolder,
  registerBrowserExtension,
} from "../api";
import type {
  AppSettings,
  BrowserExtensionStatus,
  OpenSourceLicense,
  SpeedLimit,
  SubtitleMode,
  ThemeMode,
} from "../types";
import { formatErrorMessage } from "../utils/format";

interface SettingsModalProps {
  open: boolean;
  settings: AppSettings;
  onClose: () => void;
  onUpdateSettings: (patch: Partial<AppSettings>) => Promise<void>;
}

const THEME_OPTIONS: ReadonlyArray<{ value: ThemeMode; label: string }> = [
  { value: "system", label: "Sistem" },
  { value: "light", label: "Açık" },
  { value: "dark", label: "Koyu" },
];

const SPEED_OPTIONS: ReadonlyArray<{ value: SpeedLimit; label: string }> = [
  { value: "unlimited", label: "Sınırsız" },
  { value: "mbps2", label: "2 MB/s" },
  { value: "mbps5", label: "5 MB/s" },
  { value: "mbps10", label: "10 MB/s" },
];

const SUBTITLE_OPTIONS: ReadonlyArray<{ value: SubtitleMode; label: string }> = [
  { value: "off", label: "Kapalı" },
  { value: "auto_tr_en", label: "Otomatik (TR+EN)" },
];

export function SettingsModal({
  open,
  settings,
  onClose,
  onUpdateSettings,
}: SettingsModalProps) {
  const [savingError, setSavingError] = useState<string | null>(null);
  const [updatingTools, setUpdatingTools] = useState(false);
  const [updateMessage, setUpdateMessage] = useState<string | null>(null);
  const [updateIsError, setUpdateIsError] = useState(false);
  const [showLicenses, setShowLicenses] = useState(false);
  const [licenses, setLicenses] = useState<OpenSourceLicense[]>([]);
  const [extStatus, setExtStatus] = useState<BrowserExtensionStatus | null>(null);
  const [extIdInput, setExtIdInput] = useState("");
  const [extBusy, setExtBusy] = useState(false);
  const [extFeedback, setExtFeedback] = useState<string | null>(null);
  const [extFeedbackError, setExtFeedbackError] = useState(false);

  useEffect(() => {
    if (!open) {
      setSavingError(null);
      setUpdateMessage(null);
      setUpdateIsError(false);
      setExtFeedback(null);
      setExtFeedbackError(false);
      return;
    }
    let cancelled = false;
    void getBrowserExtensionStatus()
      .then((status) => {
        if (cancelled) {
          return;
        }
        setExtStatus(status);
        if (status.extension_id) {
          setExtIdInput((prev) => (prev.trim().length === 0 ? status.extension_id ?? "" : prev));
        }
      })
      .catch(() => {});

    return () => {
      cancelled = true;
    };
  }, [open]);

  useEffect(() => {
    if (!open) {
      return;
    }
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        onClose();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [open, onClose]);

  useEffect(() => {
    if (!open || !showLicenses || licenses.length > 0) {
      return;
    }
    void getOpenSourceLicenses().then(setLicenses).catch(() => {});
  }, [open, showLicenses, licenses.length]);

  if (!open) {
    return null;
  }

  const applyPatch = async (patch: Partial<AppSettings>) => {
    setSavingError(null);
    try {
      await onUpdateSettings(patch);
    } catch (err) {
      setSavingError(formatErrorMessage(err));
    }
  };

  const handlePickFolder = async () => {
    setSavingError(null);
    try {
      const picked = await pickDownloadFolder(settings.download_dir);
      if (picked) {
        await applyPatch({ download_dir: picked });
      }
    } catch (err) {
      setSavingError(formatErrorMessage(err));
    }
  };

  const handleCheckUpdates = async () => {
    setUpdatingTools(true);
    setUpdateMessage(null);
    setUpdateIsError(false);
    try {
      const report = await checkToolUpdates();
      setUpdateMessage(report.message);
      setUpdateIsError(false);
    } catch (err) {
      setUpdateMessage(formatErrorMessage(err));
      setUpdateIsError(true);
    } finally {
      setUpdatingTools(false);
    }
  };

  const handleRegisterExtension = async () => {
    const cleaned = extIdInput
      .trim()
      .toLowerCase()
      .replace(/^chrome-extension:\/\//, "")
      .replace(/\/+$/, "");

    if (!/^[a-p]{32}$/.test(cleaned)) {
      setExtFeedback("Eklenti kimliği 32 küçük harften (a-p) oluşmalıdır.");
      setExtFeedbackError(true);
      return;
    }

    setExtBusy(true);
    setExtFeedback(null);
    setExtFeedbackError(false);
    try {
      const updated = await registerBrowserExtension(cleaned);
      setExtStatus(updated);
      setExtIdInput(updated.extension_id ?? cleaned);
      setExtFeedback(updated.message);
      setExtFeedbackError(false);
    } catch (err) {
      setExtFeedback(formatErrorMessage(err));
      setExtFeedbackError(true);
    } finally {
      setExtBusy(false);
    }
  };

  const segmentBtn = (active: boolean) =>
    active
      ? "flex-1 cursor-pointer rounded-sm border border-[var(--damla-border)] bg-[var(--damla-surface)] px-2.5 py-1.5 text-xs font-medium text-[var(--damla-text)]"
      : "flex-1 cursor-pointer rounded-sm border border-transparent px-2.5 py-1.5 text-xs font-medium text-[var(--damla-text-secondary)] hover:text-[var(--damla-text)]";

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-labelledby="settings-modal-title"
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/40 p-4"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) {
          onClose();
        }
      }}
    >
      <div className="flex max-h-[85vh] w-full max-w-[460px] flex-col overflow-hidden rounded-lg border border-[var(--damla-border)] bg-[var(--damla-surface)]">
        <div className="flex h-12 shrink-0 items-center justify-between border-b border-[var(--damla-border)] px-4">
          <h2
            id="settings-modal-title"
            className="text-sm font-semibold text-[var(--damla-text)]"
          >
            Ayarlar
          </h2>
          <button
            type="button"
            onClick={onClose}
            aria-label="Ayarları kapat"
            title="Kapat"
            className="inline-flex h-8 w-8 cursor-pointer items-center justify-center rounded-md text-[var(--damla-text-secondary)] hover:bg-[var(--damla-bg)] hover:text-[var(--damla-text)]"
          >
            <X className="h-4 w-4" strokeWidth={1.75} />
          </button>
        </div>

        <div className="divide-y divide-[var(--damla-border)] overflow-y-auto px-4">
          <section className="space-y-2 py-3.5">
            <span className="block text-xs font-medium text-[var(--damla-text)]">Tema</span>
            <div
              role="radiogroup"
              aria-label="Tema"
              className="flex rounded-md border border-[var(--damla-border)] bg-[var(--damla-bg)] p-0.5"
            >
              {THEME_OPTIONS.map((opt) => (
                <button
                  key={opt.value}
                  type="button"
                  role="radio"
                  aria-checked={settings.theme === opt.value}
                  onClick={() => void applyPatch({ theme: opt.value })}
                  className={segmentBtn(settings.theme === opt.value)}
                >
                  {opt.label}
                </button>
              ))}
            </div>
          </section>

          <section className="space-y-2 py-3.5">
            <span className="block text-xs font-medium text-[var(--damla-text)]">
              İndirme Klasörü
            </span>
            <div className="flex items-center gap-2">
              <div
                className="min-w-0 flex-1 truncate rounded-md border border-[var(--damla-border)] bg-[var(--damla-bg)] px-2.5 py-2 text-xs text-[var(--damla-text-secondary)]"
                title={settings.download_dir}
              >
                {settings.download_dir || "Varsayılan klasör"}
              </div>
              <button
                type="button"
                onClick={() => void handlePickFolder()}
                className="inline-flex h-8 shrink-0 cursor-pointer items-center gap-1.5 rounded-md border border-[var(--damla-border)] bg-[var(--damla-surface)] px-3 text-xs font-medium text-[var(--damla-text)] transition-colors hover:bg-[var(--damla-bg)]"
              >
                <FolderOpen className="h-3.5 w-3.5" strokeWidth={1.75} />
                Değiştir
              </button>
            </div>
          </section>

          <section className="space-y-2 py-3.5">
            <span className="block text-xs font-medium text-[var(--damla-text)]">Hız Sınırı</span>
            <div
              role="radiogroup"
              aria-label="Hız Sınırı"
              className="flex rounded-md border border-[var(--damla-border)] bg-[var(--damla-bg)] p-0.5 tabular-nums"
            >
              {SPEED_OPTIONS.map((opt) => (
                <button
                  key={opt.value}
                  type="button"
                  role="radio"
                  aria-checked={settings.speed_limit === opt.value}
                  onClick={() => void applyPatch({ speed_limit: opt.value })}
                  className={segmentBtn(settings.speed_limit === opt.value)}
                >
                  {opt.label}
                </button>
              ))}
            </div>
          </section>

          <section className="space-y-2 py-3.5">
            <span className="block text-xs font-medium text-[var(--damla-text)]">Altyazı</span>
            <div
              role="radiogroup"
              aria-label="Altyazı"
              className="flex rounded-md border border-[var(--damla-border)] bg-[var(--damla-bg)] p-0.5"
            >
              {SUBTITLE_OPTIONS.map((opt) => (
                <button
                  key={opt.value}
                  type="button"
                  role="radio"
                  aria-checked={settings.subtitle_mode === opt.value}
                  onClick={() => void applyPatch({ subtitle_mode: opt.value })}
                  className={segmentBtn(settings.subtitle_mode === opt.value)}
                >
                  {opt.label}
                </button>
              ))}
            </div>
          </section>

          <section className="space-y-2.5 py-3.5">
            <div className="flex items-center justify-between gap-3">
              <span className="text-xs font-medium text-[var(--damla-text)]">
                Tarayıcı Eklentisi
              </span>
              <span className="inline-flex items-center gap-1.5 text-xs text-[var(--damla-text-secondary)]">
                <span
                  aria-hidden="true"
                  className={
                    extStatus?.connected
                      ? "h-2 w-2 rounded-full bg-[var(--damla-success)]"
                      : "h-2 w-2 rounded-full bg-[var(--damla-border)]"
                  }
                />
                <span
                  className={
                    extStatus?.connected
                      ? "font-medium text-[var(--damla-success)]"
                      : "text-[var(--damla-text-secondary)]"
                  }
                >
                  {extStatus ? extStatus.message : "Kontrol ediliyor..."}
                </span>
              </span>
            </div>

            <ol className="space-y-1 text-xs leading-relaxed text-[var(--damla-text-secondary)]">
              <li>1. İndirdiğiniz eklenti arşivini bir klasöre çıkarın.</li>
              <li>
                2. Tarayıcınızda uzantılar sayfasını açıp Geliştirici Modu&apos;nu etkinleştirin ve
                &quot;Paketsiz öğe yükle&quot; ile klasörü seçin.
              </li>
              <li>
                3. Oluşan 32 karakterli Eklenti Kimliğini aşağıya yapıştırıp &quot;Bağla / Onar&quot;
                düğmesine basın.
              </li>
            </ol>

            <div className="flex items-center gap-2">
              <input
                type="text"
                value={extIdInput}
                onChange={(event) => {
                  setExtIdInput(event.target.value);
                  if (extFeedback) {
                    setExtFeedback(null);
                  }
                }}
                onKeyDown={(event) => {
                  if (event.key === "Enter" && !extBusy) {
                    event.preventDefault();
                    void handleRegisterExtension();
                  }
                }}
                placeholder="32 karakterli eklenti kimliği"
                aria-label="Eklenti Kimliği"
                spellCheck={false}
                autoComplete="off"
                maxLength={64}
                className="h-8 min-w-0 flex-1 rounded-md border border-[var(--damla-border)] bg-[var(--damla-bg)] px-2.5 font-mono text-xs text-[var(--damla-text)] placeholder:font-sans placeholder:text-[var(--damla-text-secondary)] focus:border-[var(--damla-text)] focus:outline-none tabular-nums"
              />
              <button
                type="button"
                disabled={extBusy}
                onClick={() => void handleRegisterExtension()}
                className="inline-flex h-8 shrink-0 cursor-pointer items-center gap-1.5 rounded-md border border-[var(--damla-border)] bg-[var(--damla-surface)] px-3 text-xs font-medium text-[var(--damla-text)] transition-colors hover:bg-[var(--damla-bg)] disabled:cursor-not-allowed disabled:opacity-50"
              >
                <Link2 className="h-3.5 w-3.5" strokeWidth={1.75} />
                {extBusy ? "Bağlanıyor..." : "Bağla / Onar"}
              </button>
            </div>

            {extFeedback && (
              <p
                role={extFeedbackError ? "alert" : "status"}
                className={
                  extFeedbackError
                    ? "text-xs text-[var(--damla-error)]"
                    : "text-xs text-[var(--damla-success)]"
                }
              >
                {extFeedback}
              </p>
            )}
          </section>

          <section className="space-y-2 py-3.5">
            <div className="flex items-center justify-between gap-3">
              <span className="text-xs font-medium text-[var(--damla-text)]">Bileşenler</span>
              <button
                type="button"
                disabled={updatingTools}
                onClick={() => void handleCheckUpdates()}
                className="inline-flex h-8 cursor-pointer items-center gap-1.5 rounded-md border border-[var(--damla-border)] bg-[var(--damla-surface)] px-3 text-xs font-medium text-[var(--damla-text)] transition-colors hover:bg-[var(--damla-bg)] disabled:cursor-not-allowed disabled:opacity-50"
              >
                <RefreshCw className="h-3.5 w-3.5" strokeWidth={1.75} />
                {updatingTools ? "Kontrol ediliyor..." : "Araçları Güncelle"}
              </button>
            </div>
            {updateMessage && (
              <p
                className={
                  updateIsError
                    ? "text-xs text-[var(--damla-error)]"
                    : "text-xs text-[var(--damla-text-secondary)]"
                }
              >
                {updateMessage}
              </p>
            )}
          </section>

          <section className="py-3.5">
            <button
              type="button"
              onClick={() => setShowLicenses((prev) => !prev)}
              aria-expanded={showLicenses}
              className="flex w-full cursor-pointer items-center justify-between text-left text-xs font-medium text-[var(--damla-text)]"
            >
              <span>Açık Kaynak Lisansları</span>
              {showLicenses ? (
                <ChevronDown
                  className="h-4 w-4 text-[var(--damla-text-secondary)]"
                  strokeWidth={1.75}
                />
              ) : (
                <ChevronRight
                  className="h-4 w-4 text-[var(--damla-text-secondary)]"
                  strokeWidth={1.75}
                />
              )}
            </button>

            {showLicenses && (
              <ul className="mt-2.5 divide-y divide-[var(--damla-border)] rounded-md border border-[var(--damla-border)] bg-[var(--damla-bg)]">
                {licenses.map((item) => (
                  <li key={item.name} className="space-y-0.5 px-3 py-2 text-xs">
                    <div className="flex items-center justify-between gap-2">
                      <span className="font-medium text-[var(--damla-text)]">{item.name}</span>
                      <span className="text-[var(--damla-text-secondary)]">{item.license}</span>
                    </div>
                    <p className="text-[var(--damla-text-secondary)]">{item.summary}</p>
                    <button
                      type="button"
                      onClick={() => {
                        setSavingError(null);
                        void openExternalUrl(item.url).catch((err) => {
                          setSavingError(formatErrorMessage(err));
                        });
                      }}
                      className="inline-flex cursor-pointer items-center gap-1 pt-0.5 text-[11px] text-[var(--damla-text-secondary)] underline hover:text-[var(--damla-text)]"
                    >
                      <span>{item.url}</span>
                      <ExternalLink className="h-3 w-3" strokeWidth={1.75} />
                    </button>
                  </li>
                ))}
              </ul>
            )}
          </section>

          {savingError && (
            <p role="alert" className="py-2.5 text-xs text-[var(--damla-error)]">
              {savingError}
            </p>
          )}
        </div>
      </div>
    </div>
  );
}
