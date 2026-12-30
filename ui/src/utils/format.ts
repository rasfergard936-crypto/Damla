import type { DownloadJob, DownloadStatus } from "../types";

export function formatStatusLabel(status: DownloadStatus): string {
  switch (status) {
    case "queued":
      return "Sırada";
    case "preparing":
      return "Hazırlanıyor";
    case "downloading":
      return "İndiriliyor";
    case "merging":
      return "Birleştiriliyor";
    case "paused":
      return "Duraklatıldı";
    case "completed":
      return "Tamamlandı";
    case "failed":
      return "İndirilemedi";
  }
}

export function formatPercent(percent: number): string {
  const safe = Number.isFinite(percent) ? Math.min(100, Math.max(0, percent)) : 0;
  return `%${Math.round(safe)}`;
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) {
    return "0 B";
  }
  const units = ["B", "KB", "MB", "GB", "TB"];
  let value = bytes;
  let unitIdx = 0;
  while (value >= 1024 && unitIdx < units.length - 1) {
    value /= 1024;
    unitIdx += 1;
  }
  const decimals = unitIdx <= 1 ? 0 : 1;
  return `${value.toFixed(decimals).replace(".", ",")} ${units[unitIdx]}`;
}

export function formatSpeed(bytesPerSec: number | null): string | null {
  if (bytesPerSec === null || !Number.isFinite(bytesPerSec) || bytesPerSec <= 0) {
    return null;
  }
  return `${formatBytes(bytesPerSec)}/s`;
}

export function formatEta(etaSecs: number | null): string | null {
  if (etaSecs === null || !Number.isFinite(etaSecs) || etaSecs <= 0) {
    return null;
  }
  const total = Math.round(etaSecs);
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const seconds = total % 60;

  if (hours > 0) {
    return `${hours} sa ${minutes} dk`;
  }
  if (minutes > 0) {
    return `${minutes} dk ${seconds} sn`;
  }
  return `${seconds} sn`;
}

export function displayTitleForJob(job: DownloadJob): string {
  if (job.title && job.title.trim().length > 0) {
    return job.title.trim();
  }
  try {
    const parsed = new URL(job.url);
    const host = parsed.hostname.replace(/^www\./, "");
    const pathPart = parsed.pathname.length > 1 ? parsed.pathname : "";
    return `${host}${pathPart}`;
  } catch {
    return job.url;
  }
}

export function extractClipboardUrl(raw: string | null): string | null {
  if (!raw) {
    return null;
  }
  const trimmed = raw.trim();
  if (trimmed.length === 0 || trimmed.length > 2048 || /\s/.test(trimmed)) {
    return null;
  }
  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
      return null;
    }
    const host = parsed.hostname;
    if (!host || (!host.includes(".") && host !== "localhost")) {
      return null;
    }
    return trimmed;
  } catch {
    return null;
  }
}

export function formatErrorMessage(err: unknown): string {
  if (typeof err === "string" && err.trim().length > 0) {
    return err.trim();
  }
  if (err instanceof Error && err.message.trim().length > 0) {
    return err.message.trim();
  }
  return "İşlem sırasında bir sorun oluştu. Tekrar deneyebilirsiniz.";
}
