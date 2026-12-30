import { useCallback, useEffect, useRef, useState } from "react";
import { readClipboardText } from "../api";
import { extractClipboardUrl } from "../utils/format";

interface UseSmartClipboardOptions {
  enabled: boolean;
  currentInput: string;
}

/**
 * Wayland / X11 / Windows uyumlu akıllı pano okuyucu.
 * Arka planda zamanlayıcı (polling) kullanmaz; yalnızca pencere odaklandığında
 * (`focus`) veya görünür olduğunda (`visibilitychange`) panoyu tek seferlik okur.
 */
export function useSmartClipboard({ enabled, currentInput }: UseSmartClipboardOptions) {
  const [suggestedUrl, setSuggestedUrl] = useState<string | null>(null);
  const dismissedUrlRef = useRef<string | null>(null);
  const currentInputRef = useRef(currentInput);
  const enabledRef = useRef(enabled);
  const requestSeqRef = useRef(0);

  useEffect(() => {
    enabledRef.current = enabled;
  }, [enabled]);

  useEffect(() => {
    currentInputRef.current = currentInput;
    if (suggestedUrl && currentInput.trim() === suggestedUrl) {
      setSuggestedUrl(null);
    }
  }, [currentInput, suggestedUrl]);

  const checkClipboard = useCallback(async () => {
    if (!enabledRef.current) {
      return;
    }
    const seq = ++requestSeqRef.current;
    const raw = await readClipboardText();
    if (!enabledRef.current || seq !== requestSeqRef.current) {
      return;
    }
    if (raw === null) {
      return;
    }
    const candidate = extractClipboardUrl(raw);
    if (!candidate) {
      setSuggestedUrl(null);
      return;
    }
    if (
      candidate === dismissedUrlRef.current ||
      candidate === currentInputRef.current.trim()
    ) {
      setSuggestedUrl(null);
      return;
    }
    setSuggestedUrl(candidate);
  }, []);

  useEffect(() => {
    if (!enabled) {
      requestSeqRef.current += 1;
      setSuggestedUrl(null);
      return;
    }

    const onFocus = () => {
      void checkClipboard();
    };

    const onVisibilityChange = () => {
      if (document.visibilityState === "visible") {
        void checkClipboard();
      }
    };

    window.addEventListener("focus", onFocus);
    document.addEventListener("visibilitychange", onVisibilityChange);

    if (document.hasFocus()) {
      void checkClipboard();
    }

    return () => {
      requestSeqRef.current += 1;
      window.removeEventListener("focus", onFocus);
      document.removeEventListener("visibilitychange", onVisibilityChange);
    };
  }, [enabled, checkClipboard]);

  const dismissSuggestion = useCallback(() => {
    if (suggestedUrl) {
      dismissedUrlRef.current = suggestedUrl;
    }
    setSuggestedUrl(null);
  }, [suggestedUrl]);

  const consumeSuggestion = useCallback((): string | null => {
    const value = suggestedUrl;
    if (value) {
      dismissedUrlRef.current = value;
    }
    setSuggestedUrl(null);
    return value;
  }, [suggestedUrl]);

  const markHandledUrl = useCallback((url: string) => {
    const trimmed = url.trim();
    if (trimmed.length > 0) {
      dismissedUrlRef.current = trimmed;
      setSuggestedUrl((prev) => (prev === trimmed ? null : prev));
    }
  }, []);

  return {
    suggestedUrl,
    dismissSuggestion,
    consumeSuggestion,
    markHandledUrl,
  };
}
