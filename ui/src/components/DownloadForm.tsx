import type { FormEvent } from "react";
import { X } from "lucide-react";

import type { MediaFormat, VideoQuality } from "../types";

interface DownloadFormProps {
  url: string;
  format: MediaFormat;
  quality: VideoQuality;
  submitting: boolean;
  errorMessage: string | null;
  onUrlChange: (value: string) => void;
  onFormatChange: (format: MediaFormat) => void;
  onQualityChange: (quality: VideoQuality) => void;
  onSubmit: () => void;
}

const QUALITY_OPTIONS: ReadonlyArray<{ value: VideoQuality; label: string }> = [
  { value: "best", label: "En İyi" },
  { value: "p1080", label: "1080p" },
  { value: "p720", label: "720p" },
  { value: "p480", label: "480p" },
];

export function DownloadForm({
  url,
  format,
  quality,
  submitting,
  errorMessage,
  onUrlChange,
  onFormatChange,
  onQualityChange,
  onSubmit,
}: DownloadFormProps) {
  const isAudio = format === "audio_mp3";

  const handleSubmit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (!submitting && url.trim().length > 0) {
      onSubmit();
    }
  };

  return (
    <form onSubmit={handleSubmit} className="space-y-2.5">
      <div className="relative">
        <input
          type="text"
          inputMode="url"
          value={url}
          onChange={(e) => onUrlChange(e.target.value)}
          placeholder="Video veya ses bağlantısını yapıştırın..."
          aria-label="Bağlantı adresi"
          autoComplete="off"
          spellCheck={false}
          className="h-10 w-full rounded-lg border border-[var(--damla-border)] bg-[var(--damla-surface)] pr-9 pl-3 text-sm text-[var(--damla-text)] placeholder:text-[var(--damla-text-secondary)] focus:border-[var(--damla-text-secondary)] focus:outline-none"
        />
        {url.length > 0 && (
          <button
            type="button"
            onClick={() => onUrlChange("")}
            aria-label="Bağlantıyı temizle"
            title="Temizle"
            className="absolute top-1/2 right-2 inline-flex h-6 w-6 -translate-y-1/2 cursor-pointer items-center justify-center rounded-md text-[var(--damla-text-secondary)] hover:bg-[var(--damla-bg)] hover:text-[var(--damla-text)]"
          >
            <X className="h-3.5 w-3.5" strokeWidth={1.75} />
          </button>
        )}
      </div>

      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <div
            role="radiogroup"
            aria-label="Biçim"
            className="inline-flex h-9 items-center rounded-md border border-[var(--damla-border)] bg-[var(--damla-bg)] p-0.5"
          >
            <button
              type="button"
              role="radio"
              aria-checked={format === "video_mp4"}
              onClick={() => onFormatChange("video_mp4")}
              className={
                format === "video_mp4"
                  ? "h-full cursor-pointer rounded-sm border border-[var(--damla-border)] bg-[var(--damla-surface)] px-2.5 text-xs font-medium text-[var(--damla-text)]"
                  : "h-full cursor-pointer rounded-sm border border-transparent px-2.5 text-xs font-medium text-[var(--damla-text-secondary)] hover:text-[var(--damla-text)]"
              }
            >
              Video (MP4)
            </button>
            <button
              type="button"
              role="radio"
              aria-checked={format === "audio_mp3"}
              onClick={() => onFormatChange("audio_mp3")}
              className={
                format === "audio_mp3"
                  ? "h-full cursor-pointer rounded-sm border border-[var(--damla-border)] bg-[var(--damla-surface)] px-2.5 text-xs font-medium text-[var(--damla-text)]"
                  : "h-full cursor-pointer rounded-sm border border-transparent px-2.5 text-xs font-medium text-[var(--damla-text-secondary)] hover:text-[var(--damla-text)]"
              }
            >
              Ses (MP3)
            </button>
          </div>

          <select
            aria-label="Kalite"
            value={quality}
            disabled={isAudio}
            onChange={(e) => onQualityChange(e.target.value as VideoQuality)}
            className="h-9 cursor-pointer rounded-md border border-[var(--damla-border)] bg-[var(--damla-surface)] px-2.5 text-xs font-medium text-[var(--damla-text)] focus:border-[var(--damla-text-secondary)] focus:outline-none disabled:cursor-not-allowed disabled:opacity-45"
          >
            {QUALITY_OPTIONS.map((opt) => (
              <option key={opt.value} value={opt.value}>
                {opt.label}
              </option>
            ))}
          </select>
        </div>

        <button
          type="submit"
          disabled={submitting || url.trim().length === 0}
          className="h-9 cursor-pointer rounded-md bg-[var(--damla-accent)] px-4 text-sm font-medium text-white transition-opacity hover:opacity-90 disabled:cursor-not-allowed disabled:opacity-50"
        >
          {submitting ? "Ekleniyor..." : "İndir"}
        </button>
      </div>

      {errorMessage && (
        <p role="alert" className="text-xs text-[var(--damla-error)]">
          {errorMessage}
        </p>
      )}
    </form>
  );
}
