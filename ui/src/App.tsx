import { useCallback, useEffect, useRef, useState } from "react";

import {
  cancelDownload,
  enqueueDownload,
  ensureToolsReady,
  getBootstrapStatus,
  getSettings,
  listDownloads,
  listenBootstrapStatus,
  listenDownloadProgress,
  listenDownloadStatus,
  listenDownloadsRefresh,
  openDownloadedFile,
  pauseDownload,
  removeDownload,
  resumeDownload,
  retryDownload,
  revealDownloadedFile,
  saveSettings,
} from "./api";
import { BootstrapScreen } from "./components/BootstrapScreen";
import { ClipboardBanner } from "./components/ClipboardBanner";
import { DownloadForm } from "./components/DownloadForm";
import { DownloadList } from "./components/DownloadList";
import { SettingsModal } from "./components/SettingsModal";
import { TopBar } from "./components/TopBar";
import { useSmartClipboard } from "./hooks/useSmartClipboard";
import type {
  AppSettings,
  BootstrapStatusEvent,
  DownloadJob,
  MediaFormat,
  ProgressUpdate,
  VideoQuality,
} from "./types";
import { formatErrorMessage } from "./utils/format";

const INITIAL_BOOTSTRAP: BootstrapStatusEvent = {
  phase: "checking",
  progress_percent: 0,
  message: "Damla ilk kullanım için hazırlanıyor...",
  missing_count: 0,
  completed_count: 0,
  total_count: 4,
};

const DEFAULT_SETTINGS: AppSettings = {
  theme: "system",
  download_dir: "",
  speed_limit: "unlimited",
  subtitle_mode: "off",
};

const ACTIVE_RANK: Record<DownloadJob["status"], number> = {
  queued: 0,
  preparing: 1,
  downloading: 2,
  merging: 3,
  paused: 4,
  completed: 5,
  failed: 5,
};

function upsertJob(
  list: DownloadJob[],
  incoming: DownloadJob,
  source: "event" | "ipc" = "event",
): DownloadJob[] {
  const index = list.findIndex((item) => item.id === incoming.id);
  if (index === -1) {
    return [incoming, ...list];
  }
  const existing = list[index];
  if (source === "ipc") {
    const existingTs = Date.parse(existing.updated_at);
    const incomingTs = Date.parse(incoming.updated_at);
    if (Number.isFinite(existingTs) && Number.isFinite(incomingTs) && incomingTs < existingTs) {
      return list;
    }
    if (
      incoming.status === "queued" &&
      ACTIVE_RANK[existing.status] > ACTIVE_RANK.queued &&
      existing.status !== "paused" &&
      existing.status !== "failed"
    ) {
      return list;
    }
  }
  const next = list.slice();
  next[index] = incoming;
  return next;
}

function applyProgressUpdate(list: DownloadJob[], update: ProgressUpdate): DownloadJob[] {
  const index = list.findIndex((item) => item.id === update.job_id);
  if (index === -1) {
    return list;
  }
  const current = list[index];
  if (current.status === "completed" || current.status === "paused" || current.status === "failed") {
    return list;
  }
  const next = list.slice();
  next[index] = {
    ...current,
    status: update.status,
    progress_percent: Math.max(current.progress_percent, update.progress_percent),
    downloaded_bytes: Math.max(current.downloaded_bytes, update.downloaded_bytes),
    total_bytes: update.total_bytes ?? current.total_bytes,
    speed_bytes_per_sec: update.speed_bytes_per_sec,
    eta_secs: update.eta_secs,
  };
  return next;
}

export function App() {
  const [bootstrap, setBootstrap] = useState<BootstrapStatusEvent>(INITIAL_BOOTSTRAP);
  const [settings, setSettings] = useState<AppSettings>(DEFAULT_SETTINGS);
  const settingsRef = useRef<AppSettings>(DEFAULT_SETTINGS);
  const settingsSaveChainRef = useRef<Promise<void>>(Promise.resolve());
  const [settingsOpen, setSettingsOpen] = useState(false);

  const [urlInput, setUrlInput] = useState("");
  const [format, setFormat] = useState<MediaFormat>("video_mp4");
  const [quality, setQuality] = useState<VideoQuality>("best");
  const [submitting, setSubmitting] = useState(false);
  const [formError, setFormError] = useState<string | null>(null);

  const [jobs, setJobs] = useState<DownloadJob[]>([]);
  const [busyIds, setBusyIds] = useState<Set<string>>(() => new Set());
  const [rowErrors, setRowErrors] = useState<Record<string, string>>({});

  const isReady = bootstrap.phase === "ready";

  useEffect(() => {
    document.documentElement.setAttribute("data-theme", settings.theme);
  }, [settings.theme]);

  const refreshDownloads = useCallback(async () => {
    try {
      const items = await listDownloads();
      setJobs(items);
    } catch {
      // Başlangıç listesi yüklenemezse mevcut durum korunur.
    }
  }, []);

  const runBootstrap = useCallback(async (forceRetry = false) => {
    setBootstrap(INITIAL_BOOTSTRAP);
    try {
      if (!forceRetry) {
        const initial = await getBootstrapStatus();
        if (initial.phase === "ready") {
          setBootstrap(initial);
          return;
        }
        if (initial.phase === "preparing") {
          setBootstrap(initial);
        }
      }
      const result = await ensureToolsReady();
      setBootstrap(result);
    } catch (err) {
      setBootstrap({
        phase: "failed",
        progress_percent: 0,
        message: formatErrorMessage(err),
        missing_count: 0,
        completed_count: 0,
        total_count: 4,
      });
    }
  }, []);

  useEffect(() => {
    let active = true;
    const unlisteners: Array<() => void> = [];

    const setup = async () => {
      const [uBootstrap, uProgress, uStatus, uRefresh] = await Promise.all([
        listenBootstrapStatus((ev) => {
          if (active) {
            setBootstrap(ev);
          }
        }),
        listenDownloadProgress((update) => {
          if (active) {
            setJobs((prev) => applyProgressUpdate(prev, update));
          }
        }),
        listenDownloadStatus((job) => {
          if (active) {
            setJobs((prev) => upsertJob(prev, job));
            setRowErrors((prev) => {
              if (!(job.id in prev)) {
                return prev;
              }
              const copy = { ...prev };
              delete copy[job.id];
              return copy;
            });
          }
        }),
        listenDownloadsRefresh(() => {
          if (active) {
            void refreshDownloads();
          }
        }),
      ]);

      if (!active) {
        uBootstrap();
        uProgress();
        uStatus();
        uRefresh();
        return;
      }

      unlisteners.push(uBootstrap, uProgress, uStatus, uRefresh);

      try {
        const loadedSettings = await getSettings();
        if (active) {
          settingsRef.current = loadedSettings;
          setSettings(loadedSettings);
        }
      } catch {
        // Varsayılan ayarlar kullanılır.
      }

      if (active) {
        await runBootstrap();
      }
    };

    void setup();

    return () => {
      active = false;
      for (const unlisten of unlisteners) {
        unlisten();
      }
    };
  }, [refreshDownloads, runBootstrap]);

  useEffect(() => {
    if (isReady) {
      void refreshDownloads();
    }
  }, [isReady, refreshDownloads]);

  const { suggestedUrl, dismissSuggestion, consumeSuggestion, markHandledUrl } =
    useSmartClipboard({
      enabled: isReady && !settingsOpen,
      currentInput: urlInput,
    });

  const handleUseClipboard = () => {
    const value = consumeSuggestion();
    if (value) {
      setUrlInput(value);
      setFormError(null);
    }
  };

  const handleEnqueue = async () => {
    const trimmed = urlInput.trim();
    if (trimmed.length === 0) {
      return;
    }
    setSubmitting(true);
    setFormError(null);
    try {
      const created = await enqueueDownload(trimmed, format, quality);
      setJobs((prev) => upsertJob(prev, created, "ipc"));
      markHandledUrl(trimmed);
      setUrlInput("");
    } catch (err) {
      setFormError(formatErrorMessage(err));
    } finally {
      setSubmitting(false);
    }
  };

  const runRowAction = useCallback(
    async (jobId: string, action: () => Promise<unknown>) => {
      setBusyIds((prev) => {
        const next = new Set(prev);
        next.add(jobId);
        return next;
      });
      setRowErrors((prev) => {
        if (!(jobId in prev)) {
          return prev;
        }
        const copy = { ...prev };
        delete copy[jobId];
        return copy;
      });

      try {
        await action();
      } catch (err) {
        setRowErrors((prev) => ({
          ...prev,
          [jobId]: formatErrorMessage(err),
        }));
      } finally {
        setBusyIds((prev) => {
          const next = new Set(prev);
          next.delete(jobId);
          return next;
        });
      }
    },
    [],
  );

  const handlePause = useCallback(
    (jobId: string) => {
      void runRowAction(jobId, async () => {
        const updated = await pauseDownload(jobId);
        setJobs((prev) => upsertJob(prev, updated, "ipc"));
      });
    },
    [runRowAction],
  );

  const handleResume = useCallback(
    (jobId: string) => {
      void runRowAction(jobId, async () => {
        const updated = await resumeDownload(jobId);
        setJobs((prev) => upsertJob(prev, updated, "ipc"));
      });
    },
    [runRowAction],
  );

  const handleCancel = useCallback(
    (jobId: string) => {
      void runRowAction(jobId, async () => {
        const updated = await cancelDownload(jobId);
        setJobs((prev) => upsertJob(prev, updated, "ipc"));
      });
    },
    [runRowAction],
  );

  const handleRetry = useCallback(
    (jobId: string) => {
      void runRowAction(jobId, async () => {
        const updated = await retryDownload(jobId);
        setJobs((prev) => upsertJob(prev, updated, "ipc"));
      });
    },
    [runRowAction],
  );

  const handleRemove = useCallback(
    (jobId: string) => {
      void runRowAction(jobId, async () => {
        await removeDownload(jobId);
        setJobs((prev) => prev.filter((item) => item.id !== jobId));
      });
    },
    [runRowAction],
  );

  const handlePlay = useCallback(
    (jobId: string) => {
      void runRowAction(jobId, () => openDownloadedFile(jobId));
    },
    [runRowAction],
  );

  const handleReveal = useCallback(
    (jobId: string) => {
      void runRowAction(jobId, () => revealDownloadedFile(jobId));
    },
    [runRowAction],
  );

  const handleCloseSettings = useCallback(() => {
    setSettingsOpen(false);
  }, []);

  const handleUpdateSettings = useCallback((patch: Partial<AppSettings>): Promise<void> => {
    const task = settingsSaveChainRef.current.catch(() => {}).then(async () => {
      const merged: AppSettings = { ...settingsRef.current, ...patch };
      const saved = await saveSettings(merged);
      settingsRef.current = saved;
      setSettings(saved);
    });
    settingsSaveChainRef.current = task.catch(() => {});
    return task;
  }, []);

  return (
    <div className="flex min-h-full flex-col bg-[var(--damla-bg)] text-[var(--damla-text)]">
      <TopBar showSettingsButton={isReady} onOpenSettings={() => setSettingsOpen(true)} />

      {!isReady ? (
        <BootstrapScreen status={bootstrap} onRetry={() => void runBootstrap(true)} />
      ) : (
        <main className="mx-auto w-full max-w-[680px] flex-1 space-y-6 px-4 py-6">
          <section className="space-y-2.5">
            {suggestedUrl && (
              <ClipboardBanner
                url={suggestedUrl}
                onUse={handleUseClipboard}
                onDismiss={dismissSuggestion}
              />
            )}
            <DownloadForm
              url={urlInput}
              format={format}
              quality={quality}
              submitting={submitting}
              errorMessage={formError}
              onUrlChange={(value) => {
                setUrlInput(value);
                if (formError) {
                  setFormError(null);
                }
              }}
              onFormatChange={setFormat}
              onQualityChange={setQuality}
              onSubmit={() => void handleEnqueue()}
            />
          </section>

          <section aria-label="İndirmeler">
            <DownloadList
              jobs={jobs}
              busyIds={busyIds}
              rowErrors={rowErrors}
              onPause={handlePause}
              onResume={handleResume}
              onCancel={handleCancel}
              onRetry={handleRetry}
              onRemove={handleRemove}
              onPlay={handlePlay}
              onReveal={handleReveal}
            />
          </section>
        </main>
      )}

      <SettingsModal
        open={settingsOpen}
        settings={settings}
        onClose={handleCloseSettings}
        onUpdateSettings={handleUpdateSettings}
      />
    </div>
  );
}

export default App;
