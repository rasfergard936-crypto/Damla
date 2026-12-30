export type DownloadStatus =
  | "queued"
  | "preparing"
  | "downloading"
  | "merging"
  | "paused"
  | "completed"
  | "failed";

export type MediaFormat = "video_mp4" | "audio_mp3";

export type VideoQuality = "best" | "p1080" | "p720" | "p480";

export type ThemeMode = "system" | "light" | "dark";

export type SpeedLimit = "unlimited" | "mbps2" | "mbps5" | "mbps10";

export type SubtitleMode = "off" | "auto_tr_en";

export type BootstrapPhase = "checking" | "preparing" | "ready" | "failed";

export interface BootstrapStatusEvent {
  phase: BootstrapPhase;
  progress_percent: number;
  message: string;
  missing_count: number;
  completed_count: number;
  total_count: number;
}

export interface DownloadJob {
  id: string;
  url: string;
  page_url: string | null;
  title: string | null;
  thumbnail_url: string | null;
  duration_secs: number | null;
  format: MediaFormat;
  quality: VideoQuality;
  status: DownloadStatus;
  progress_percent: number;
  downloaded_bytes: number;
  total_bytes: number | null;
  speed_bytes_per_sec: number | null;
  eta_secs: number | null;
  work_dir: string;
  output_path: string | null;
  error_message: string | null;
  created_at: string;
  updated_at: string;
}

export interface ProgressUpdate {
  job_id: string;
  status: DownloadStatus;
  progress_percent: number;
  downloaded_bytes: number;
  total_bytes: number | null;
  speed_bytes_per_sec: number | null;
  eta_secs: number | null;
}

export interface AppSettings {
  theme: ThemeMode;
  download_dir: string;
  speed_limit: SpeedLimit;
  subtitle_mode: SubtitleMode;
}

export interface ToolUpdateReport {
  updated_count: number;
  message: string;
}

export interface OpenSourceLicense {
  name: string;
  license: string;
  url: string;
  summary: string;
}

export interface BrowserExtensionStatus {
  connected: boolean;
  extension_id: string | null;
  bridge_available: boolean;
  browsers_registered: number;
  message: string;
}
