(() => {
  "use strict";

  const DIRECT_HOSTS = [
    "youtube.com",
    "youtu.be",
    "instagram.com",
    "tiktok.com",
    "x.com",
    "twitter.com",
    "vimeo.com",
    "twitch.tv",
    "dailymotion.com",
  ];

  function isDirectHost(hostname) {
    const host = String(hostname || "").toLowerCase();
    for (let i = 0; i < DIRECT_HOSTS.length; i += 1) {
      const domain = DIRECT_HOSTS[i];
      if (host === domain || host.endsWith(`.${domain}`)) {
        return true;
      }
    }
    return false;
  }

  try {
    // Yalnızca üst pencere doğrudan platformdaysa atla; 3. parti sitedeki gömülü iframe'ler çalışır.
    if (window === window.top && isDirectHost(window.location.hostname)) {
      return;
    }
  } catch {
    return;
  }

  const CHANNEL = "damla-page-hook-v1";

  function isHttpUrl(raw) {
    if (typeof raw !== "string" || !raw) {
      return false;
    }
    try {
      const p = new URL(raw).protocol;
      return p === "http:" || p === "https:";
    } catch {
      return false;
    }
  }

  function getEffectivePageUrl() {
    try {
      if (isHttpUrl(window.location.href)) {
        return window.location.href;
      }
      if (typeof document !== "undefined") {
        if (isHttpUrl(document.baseURI)) {
          return document.baseURI;
        }
        if (isHttpUrl(document.referrer)) {
          return document.referrer;
        }
      }
      const anc = window.location.ancestorOrigins && window.location.ancestorOrigins[0];
      if (isHttpUrl(anc)) {
        return anc;
      }
    } catch {
      // sessizce devam
    }
    return "";
  }

  function safeSendMessage(message) {
    try {
      chrome.runtime.sendMessage(message, () => {
        void chrome.runtime.lastError;
      });
    } catch {
      // Eklenti yeniden yüklendiyse sessizce geç
    }
  }

  function extractPageTitle() {
    try {
      const ogTitle = document.querySelector('meta[property="og:title"]');
      if (ogTitle && typeof ogTitle.content === "string" && ogTitle.content.trim()) {
        return ogTitle.content.trim();
      }
      if (typeof document.title === "string" && document.title.trim()) {
        return document.title.trim();
      }
    } catch {
      // sessizce devam
    }
    return "";
  }

  window.addEventListener("message", (event) => {
    if (event.source !== window) {
      return;
    }
    const data = event.data;
    if (!data || data.__damlaChannel !== CHANNEL) {
      return;
    }
    const title = window === window.top ? extractPageTitle() : "";
    const pageUrl = getEffectivePageUrl();
    if (data.kind === "drm") {
      safeSendMessage({
        type: "DAMLA_DRM_DETECTED",
        payload: {
          reason: data.payload?.reason || "eme",
          pageUrl: data.payload?.pageUrl || pageUrl,
        },
      });
    } else if (data.kind === "blob_manifest" && data.payload) {
      safeSendMessage({
        type: "DAMLA_BLOB_MANIFEST",
        payload: {
          ...data.payload,
          pageUrl: data.payload.pageUrl || pageUrl,
          title,
        },
      });
    } else if (data.kind === "manifest_body" && data.payload) {
      safeSendMessage({
        type: "DAMLA_MANIFEST_BODY",
        payload: {
          ...data.payload,
          pageUrl: data.payload.pageUrl || pageUrl,
          title,
        },
      });
    }
  });

  function reportVideoElement(video) {
    if (!(video instanceof HTMLVideoElement)) {
      return;
    }
    const src = video.currentSrc || video.src || "";
    const width = Number.isFinite(video.videoWidth) ? video.videoWidth : 0;
    const height = Number.isFinite(video.videoHeight) ? video.videoHeight : 0;
    const duration =
      Number.isFinite(video.duration) && video.duration > 0 && video.duration !== Infinity
        ? Math.round(video.duration)
        : null;

    const sources = [];
    if (src && /^https?:\/\//i.test(src)) {
      sources.push(src);
    }
    try {
      const sourceNodes = video.querySelectorAll("source[src]");
      for (const node of sourceNodes) {
        const s = node.src || node.getAttribute("src") || "";
        if (s && /^https?:\/\//i.test(s) && !sources.includes(s)) {
          sources.push(s);
        }
      }
    } catch {
      // sessizce devam
    }

    if (sources.length === 0 && height === 0) {
      return;
    }

    safeSendMessage({
      type: "DAMLA_VIDEO_METADATA",
      payload: {
        sources,
        width,
        height,
        durationSecs: duration,
        pageUrl: getEffectivePageUrl(),
        title: window === window.top ? extractPageTitle() : "",
      },
    });
  }

  document.addEventListener(
    "loadedmetadata",
    (event) => {
      if (event.target instanceof HTMLVideoElement) {
        reportVideoElement(event.target);
      }
    },
    true,
  );

  chrome.runtime.onMessage.addListener((message, _sender, sendResponse) => {
    if (!message || message.type !== "DAMLA_PROBE_PAGE") {
      return false;
    }
    try {
      const videos = Array.from(document.querySelectorAll("video"));
      let bestWidth = 0;
      let bestHeight = 0;
      let bestDuration = null;
      const directSources = [];

      for (const video of videos) {
        const w = Number.isFinite(video.videoWidth) ? video.videoWidth : 0;
        const h = Number.isFinite(video.videoHeight) ? video.videoHeight : 0;
        if (h > bestHeight) {
          bestHeight = h;
          bestWidth = w;
        }
        if (
          Number.isFinite(video.duration) &&
          video.duration > 0 &&
          video.duration !== Infinity
        ) {
          bestDuration = Math.max(bestDuration || 0, Math.round(video.duration));
        }
        const src = video.currentSrc || video.src || "";
        if (src && /^https?:\/\//i.test(src) && !directSources.includes(src)) {
          directSources.push(src);
        }
        for (const node of video.querySelectorAll("source[src]")) {
          const s = node.src || node.getAttribute("src") || "";
          if (s && /^https?:\/\//i.test(s) && !directSources.includes(s)) {
            directSources.push(s);
          }
        }
      }

      const result = {
        title: window === window.top ? extractPageTitle() : "",
        pageUrl: getEffectivePageUrl(),
        width: bestWidth,
        height: bestHeight,
        durationSecs: bestDuration,
        sources: directSources,
      };

      if (window !== window.top) {
        // Alt çerçeveler `sendResponse` yarışına girmez; buldukları videoları doğrudan mesajla iletir.
        if (directSources.length > 0 || bestHeight >= 144) {
          safeSendMessage({
            type: "DAMLA_VIDEO_METADATA",
            payload: result,
          });
        }
        return false;
      }

      sendResponse(result);
    } catch {
      if (window === window.top) {
        sendResponse(null);
      }
    }
    return false;
  });
})();
