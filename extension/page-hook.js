(() => {
  "use strict";

  const HOOK_GUARD = "__damlaPageHookInstalledV1";
  if (window[HOOK_GUARD]) {
    return;
  }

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
    if (isDirectHost(window.location.hostname)) {
      return;
    }
  } catch {
    return;
  }

  window[HOOK_GUARD] = true;

  const CHANNEL = "damla-page-hook-v1";
  const MAX_MANIFEST_BYTES = 2 * 1024 * 1024;
  const MAX_BLOB_BYTES = 4 * 1024 * 1024;

  function emit(kind, payload) {
    try {
      window.postMessage(
        {
          __damlaChannel: CHANNEL,
          kind,
          payload,
        },
        "*",
      );
    } catch {
      // Sayfa postMessage engelliyorsa sessizce atla
    }
  }

  function looksLikeManifestUrl(url) {
    if (typeof url !== "string") {
      return false;
    }
    return /\.(m3u8|mpd)(?:$|[?#])|\.isml?\/manifest(?:$|[?#])/i.test(url);
  }

  function looksLikeManifestMime(contentType) {
    if (typeof contentType !== "string") {
      return false;
    }
    const lower = contentType.toLowerCase();
    return (
      lower.includes("mpegurl") ||
      lower.includes("dash+xml") ||
      lower.includes("vnd.apple.mpegurl")
    );
  }

  function detectInlineManifestKind(text) {
    if (typeof text !== "string") {
      return null;
    }
    const trimmed = text.trimStart();
    if (trimmed.startsWith("#EXTM3U")) {
      return "m3u8";
    }
    if (/^<\?xml[\s\S]{0,200}<MPD[\s>]/i.test(trimmed) || /^<MPD[\s>]/i.test(trimmed)) {
      return "mpd";
    }
    return null;
  }

  // 1) Erken DRM tespiti: yalnızca aktif şifreli oturum / setMediaKeys çağrıldığında işaretle
  try {
    if (typeof HTMLMediaElement !== "undefined" && HTMLMediaElement.prototype.setMediaKeys) {
      const origSetMediaKeys = HTMLMediaElement.prototype.setMediaKeys;
      HTMLMediaElement.prototype.setMediaKeys = function damlaSetMediaKeys(mediaKeys) {
        if (mediaKeys) {
          emit("drm", { reason: "setMediaKeys", pageUrl: window.location.href });
        }
        return origSetMediaKeys.apply(this, arguments);
      };
    }
  } catch {
    // sessizce devam
  }

  try {
    if (typeof MediaKeys !== "undefined" && MediaKeys.prototype.createSession) {
      const origCreateSession = MediaKeys.prototype.createSession;
      MediaKeys.prototype.createSession = function damlaCreateSession() {
        emit("drm", { reason: "createSession", pageUrl: window.location.href });
        return origCreateSession.apply(this, arguments);
      };
    }
  } catch {
    // sessizce devam
  }

  // 2) blob: manifest yakalama (URL.createObjectURL)
  try {
    if (typeof URL !== "undefined" && typeof URL.createObjectURL === "function") {
      const origCreateObjectURL = URL.createObjectURL.bind(URL);
      URL.createObjectURL = function damlaCreateObjectURL(obj) {
        const blobUrl = origCreateObjectURL(obj);
        try {
          if (
            typeof Blob !== "undefined" &&
            obj instanceof Blob &&
            obj.size > 16 &&
            obj.size <= MAX_BLOB_BYTES
          ) {
            const type = String(obj.type || "").toLowerCase();
            const maybeManifest =
              type === "" ||
              looksLikeManifestMime(type) ||
              type.includes("text/plain") ||
              type.includes("xml") ||
              type.includes("octet-stream");
            if (maybeManifest && typeof obj.text === "function") {
              obj
                .text()
                .then((text) => {
                  const manifestKind = detectInlineManifestKind(text);
                  if (manifestKind) {
                    emit("blob_manifest", {
                      blobUrl,
                      kind: manifestKind,
                      content: text,
                      baseUrl: window.location.href,
                      pageUrl: window.location.href,
                    });
                  }
                })
                .catch(() => {});
            }
          }
        } catch {
          // Oynatıcıyı asla bozma
        }
        return blobUrl;
      };
    }
  } catch {
    // sessizce devam
  }

  // 3) fetch() manifest gövde gözlemi (çözünürlük, süre, ana/alt ayrımı ve erken DRM tespiti)
  try {
    if (typeof window.fetch === "function") {
      const origFetch = window.fetch.bind(window);
      window.fetch = function damlaFetch(input, init) {
        const reqUrl =
          typeof input === "string"
            ? input
            : input && typeof input.url === "string"
              ? input.url
              : "";
        const promise = origFetch(input, init);
        try {
          promise
            .then((response) => {
              if (!response || !response.ok) {
                return;
              }
              const finalUrl = response.url || reqUrl;
              const ct = response.headers ? response.headers.get("content-type") || "" : "";
              if (!looksLikeManifestUrl(finalUrl) && !looksLikeManifestMime(ct)) {
                return;
              }
              const lenHeader = response.headers ? response.headers.get("content-length") : null;
              if (lenHeader && Number.parseInt(lenHeader, 10) > MAX_MANIFEST_BYTES) {
                return;
              }
              response
                .clone()
                .text()
                .then((text) => {
                  if (!text || text.length > MAX_MANIFEST_BYTES) {
                    return;
                  }
                  const manifestKind = detectInlineManifestKind(text);
                  if (manifestKind) {
                    emit("manifest_body", {
                      url: finalUrl,
                      kind: manifestKind,
                      contentType: ct,
                      content: text,
                      pageUrl: window.location.href,
                    });
                  }
                })
                .catch(() => {});
            })
            .catch(() => {});
        } catch {
          // sessizce devam
        }
        return promise;
      };
    }
  } catch {
    // sessizce devam
  }

  // 4) XMLHttpRequest manifest gövde gözlemi
  try {
    if (typeof XMLHttpRequest !== "undefined") {
      const origOpen = XMLHttpRequest.prototype.open;
      const origSend = XMLHttpRequest.prototype.send;

      XMLHttpRequest.prototype.open = function damlaXhrOpen(method, url) {
        try {
          this.__damlaXhrUrl = typeof url === "string" ? url : String(url || "");
        } catch {
          this.__damlaXhrUrl = "";
        }
        return origOpen.apply(this, arguments);
      };

      XMLHttpRequest.prototype.send = function damlaXhrSend() {
        try {
          this.addEventListener("load", function damlaOnLoad() {
            try {
              if (this.status < 200 || this.status >= 300) {
                return;
              }
              const finalUrl = this.responseURL || this.__damlaXhrUrl || "";
              const ct = this.getResponseHeader("content-type") || "";
              if (!looksLikeManifestUrl(finalUrl) && !looksLikeManifestMime(ct)) {
                return;
              }
              if (this.responseType !== "" && this.responseType !== "text") {
                return;
              }
              const text = typeof this.responseText === "string" ? this.responseText : "";
              if (!text || text.length > MAX_MANIFEST_BYTES) {
                return;
              }
              const manifestKind = detectInlineManifestKind(text);
              if (manifestKind) {
                emit("manifest_body", {
                  url: finalUrl,
                  kind: manifestKind,
                  contentType: ct,
                  content: text,
                  pageUrl: window.location.href,
                });
              }
            } catch {
              // sessizce devam
            }
          });
        } catch {
          // sessizce devam
        }
        return origSend.apply(this, arguments);
      };
    }
  } catch {
    // sessizce devam
  }
})();
