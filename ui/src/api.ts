import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { readText } from "@tauri-apps/plugin-clipboard-manager";
import { open } from "@tauri-apps/plugin-dialog";
import { openUrl } from "@tauri-apps/plugin-opener";

import type {
  AppSettings,
  BootstrapStatusEvent,
  BrowserExtensionStatus,
  DownloadJob,
  MediaFormat,
  OpenSourceLicense,
  ProgressUpdate,
  ToolUpdateReport,
  VideoQuality,
} from "./types";

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export async function getBootstrapStatus(): Promise<BootstrapStatusEvent> {
  if (!isTauriRuntime()) {
    return {
      phase: "ready",
      progress_percent: 100,
      message: "Hazır",
      missing_count: 0,
      completed_count: 4,
      total_count: 4,
    };
  }
  return invoke<BootstrapStatusEvent>("get_bootstrap_status");
}

export async function ensureToolsReady(): Promise<BootstrapStatusEvent> {
  if (!isTauriRuntime()) {
    return getBootstrapStatus();
  }
  return invoke<BootstrapStatusEvent>("ensure_tools_ready");
}

export async function checkToolUpdates(): Promise<ToolUpdateReport> {
  if (!isTauriRuntime()) {
    return { updated_count: 0, message: "Tüm bileşenler güncel." };
  }
  return invoke<ToolUpdateReport>("check_tool_updates");
}

export async function listDownloads(): Promise<DownloadJob[]> {
  if (!isTauriRuntime()) {
    return [];
  }
  return invoke<DownloadJob[]>("list_downloads");
}

export async function enqueueDownload(
  url: string,
  format: MediaFormat,
  quality: VideoQuality,
): Promise<DownloadJob> {
  return invoke<DownloadJob>("enqueue_download", { url, format, quality });
}

export async function pauseDownload(jobId: string): Promise<DownloadJob> {
  return invoke<DownloadJob>("pause_download", { jobId });
}

export async function resumeDownload(jobId: string): Promise<DownloadJob> {
  return invoke<DownloadJob>("resume_download", { jobId });
}

export async function cancelDownload(jobId: string): Promise<DownloadJob> {
  return invoke<DownloadJob>("cancel_download", { jobId });
}

export async function retryDownload(jobId: string): Promise<DownloadJob> {
  return invoke<DownloadJob>("retry_download", { jobId });
}

export async function removeDownload(jobId: string): Promise<boolean> {
  return invoke<boolean>("remove_download", { jobId });
}

export async function openDownloadedFile(jobId: string): Promise<void> {
  await invoke<void>("open_downloaded_file", { jobId });
}

export async function revealDownloadedFile(jobId: string): Promise<void> {
  await invoke<void>("reveal_downloaded_file", { jobId });
}

export async function getSettings(): Promise<AppSettings> {
  if (!isTauriRuntime()) {
    return {
      theme: "system",
      download_dir: "",
      speed_limit: "unlimited",
      subtitle_mode: "off",
    };
  }
  return invoke<AppSettings>("get_settings");
}

export async function saveSettings(settings: AppSettings): Promise<AppSettings> {
  if (!isTauriRuntime()) {
    return settings;
  }
  return invoke<AppSettings>("save_settings", { settings });
}

export async function getOpenSourceLicenses(): Promise<OpenSourceLicense[]> {
  if (!isTauriRuntime()) {
    return [];
  }
  return invoke<OpenSourceLicense[]>("get_open_source_licenses");
}

export async function getBrowserExtensionStatus(): Promise<BrowserExtensionStatus> {
  if (!isTauriRuntime()) {
    return {
      connected: false,
      extension_id: null,
      bridge_available: false,
      browsers_registered: 0,
      message: "Bağlı değil",
    };
  }
  return invoke<BrowserExtensionStatus>("get_browser_extension_status");
}

export async function registerBrowserExtension(
  extensionId?: string,
): Promise<BrowserExtensionStatus> {
  return invoke<BrowserExtensionStatus>("register_browser_extension", {
    extensionId: extensionId ?? null,
  });
}

export async function readClipboardText(): Promise<string | null> {
  if (!isTauriRuntime()) {
    return null;
  }
  try {
    const text = await readText();
    return typeof text === "string" ? text : null;
  } catch {
    return null;
  }
}

export async function pickDownloadFolder(defaultPath?: string): Promise<string | null> {
  if (!isTauriRuntime()) {
    return null;
  }
  try {
    const selected = await open({
      directory: true,
      multiple: false,
      defaultPath: defaultPath && defaultPath.trim().length > 0 ? defaultPath : undefined,
      title: "İndirme Klasörü Seçin",
    });
    return typeof selected === "string" && selected.trim().length > 0 ? selected : null;
  } catch {
    throw new Error("Klasör seçici açılamadı.");
  }
}

export async function openExternalUrl(url: string): Promise<void> {
  if (!isTauriRuntime()) {
    window.open(url, "_blank", "noopener,noreferrer");
    return;
  }
  try {
    await openUrl(url);
  } catch {
    throw new Error("Bağlantı varsayılan tarayıcıda açılamadı.");
  }
}

export async function listenBootstrapStatus(
  handler: (event: BootstrapStatusEvent) => void,
): Promise<UnlistenFn> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  return listen<BootstrapStatusEvent>("bootstrap-status", (ev) => handler(ev.payload));
}

export async function listenDownloadProgress(
  handler: (update: ProgressUpdate) => void,
): Promise<UnlistenFn> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  return listen<ProgressUpdate>("download-progress", (ev) => handler(ev.payload));
}

export async function listenDownloadStatus(
  handler: (job: DownloadJob) => void,
): Promise<UnlistenFn> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  return listen<DownloadJob>("download-status", (ev) => handler(ev.payload));
}

export async function listenDownloadsRefresh(
  handler: () => void,
): Promise<UnlistenFn> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  return listen("downloads-refresh", () => handler());
}
