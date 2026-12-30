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
    // Yalnızca üst pencere doğrudan platformdaysa (YouTube vb.) kancayı atla;
    // 3. parti sitelere gömülü Vimeo/Dailymotion/Twitch iframe'leri yakalanmaya devam eder.
    if (window === window.top && isDirectHost(window.location.hostname)) {
      return;
    }
  } catch {
    return;
  }

  window[HOOK_GUARD] = true;

  const CHANNEL = "damla-page-hook-v1";
  const MAX_MANIFEST_BYTES = 2 * 1024 * 1024;
  const MAX_BLOB_BYTES = 4 * 1024 * 1024;
  const REJECT_CT_PREFIXES = ["video/", "audio/", "font/"];
  const REJECT_CT_EXACT = new Set([
    "text/html",
    "text/css",
    "application/wasm",
    "application/pdf",
    "application/zip",
    "application/json",
    "application/javascript",
    "text/javascript",
  ]);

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

  function resolveAbsoluteUrl(primary, fallback) {
    const base = getEffectivePageUrl() || window.location.href;
    for (const raw of [primary, fallback]) {
      if (typeof raw !== "string" || !raw.trim()) {
        continue;
      }
      try {
        return new URL(raw.trim(), base).href;
      } catch {
        // sonraki adaya geç
      }
    }
    return "";
  }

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

  function hasBinaryMagic(input) {
    if (!input) {
      return false;
    }
    let u8 = input instanceof Uint8Array ? input : new Uint8Array(input);
    if (u8.length === 0) {
      return false;
    }
    if (u8.length >= 3 && u8[0] === 0xef && u8[1] === 0xbb && u8[2] === 0xbf) {
      u8 = u8.subarray(3);
      if (u8.length === 0) {
        return false;
      }
    }
    const len = u8.length;
    if (len >= 4 && u8[0] === 0x89 && u8[1] === 0x50 && u8[2] === 0x4e && u8[3] === 0x47)
      return true;
    if (len >= 3 && u8[0] === 0xff && u8[1] === 0xd8 && u8[2] === 0xff) return true;
    if (
      len >= 6 &&
      u8[0] === 0x47 &&
      u8[1] === 0x49 &&
      u8[2] === 0x46 &&
      u8[3] === 0x38 &&
      (u8[4] === 0x37 || u8[4] === 0x39) &&
      u8[5] === 0x61
    ) {
      return true;
    }
    if (
      len >= 12 &&
      u8[0] === 0x52 &&
      u8[1] === 0x49 &&
      u8[2] === 0x46 &&
      u8[3] === 0x46 &&
      u8[8] === 0x57 &&
      u8[9] === 0x45 &&
      u8[10] === 0x42 &&
      u8[11] === 0x50
    ) {
      return true;
    }
    if (len >= 2 && u8[0] === 0x42 && u8[1] === 0x4d) return true;
    if (len >= 4 && u8[0] === 0x1a && u8[1] === 0x45 && u8[2] === 0xdf && u8[3] === 0xa3)
      return true;
    if (len >= 4 && u8[0] === 0x4f && u8[1] === 0x67 && u8[2] === 0x67 && u8[3] === 0x53)
      return true;
    if (len >= 4 && u8[0] === 0x25 && u8[1] === 0x50 && u8[2] === 0x44 && u8[3] === 0x46)
      return true;
    if (len >= 4 && u8[0] === 0x50 && u8[1] === 0x4b && u8[2] === 0x03 && u8[3] === 0x04)
      return true;
    if (len >= 4 && u8[0] === 0x00 && u8[1] === 0x61 && u8[2] === 0x73 && u8[3] === 0x6d)
      return true;
    if (len >= 8) {
      const box = String.fromCharCode(u8[4], u8[5], u8[6], u8[7]);
      if (
        box === "ftyp" ||
        box === "styp" ||
        box === "moof" ||
        box === "sidx" ||
        box === "moov" ||
        box === "mdat"
      ) {
        return true;
      }
    }
    const probeEnd = Math.min(len, 32);
    for (let i = 0; i < probeEnd; i += 1) {
      if (u8[i] === 0x00) {
        return true;
      }
    }
    return false;
  }

  function detectInlineManifestKind(text) {
    if (typeof text !== "string" || text.length === 0) {
      return null;
    }
    const trimmed = text.replace(/^\uFEFF/, "").trimStart();
    if (trimmed.startsWith("#EXTM3U")) {
      return "m3u8";
    }
    const head = trimmed.slice(0, 4096);
    if (/^(?:<\?xml[\s\S]*?\?>\s*)?(?:<!--[\s\S]*?-->\s*)*<(?:[a-z0-9_-]+:)?MPD[\s>]/i.test(head)) {
      return "mpd";
    }
    return null;
  }

  function looksLikeManifestChunkPrefix(chunkText) {
    if (typeof chunkText !== "string") {
      return false;
    }
    const trimmed = chunkText.replace(/^\uFEFF/, "").trimStart();
    if (trimmed.length === 0) {
      return true;
    }
    return trimmed.startsWith("#") || trimmed.startsWith("<");
  }

  function shouldInspectFetch(response, finalUrl) {
    if (!response || !response.ok) {
      return false;
    }
    const lenHeader = response.headers ? response.headers.get("content-length") : null;
    if (lenHeader !== null && lenHeader !== "") {
      const cl = Number.parseInt(lenHeader, 10);
      if (Number.isFinite(cl) && (cl <= 0 || cl > MAX_MANIFEST_BYTES)) {
        return false;
      }
    }
    const rawCt = response.headers ? response.headers.get("content-type") || "" : "";
    const ct = rawCt.split(";")[0].trim().toLowerCase();
    if (looksLikeManifestUrl(finalUrl) || looksLikeManifestMime(ct)) {
      return true;
    }
    if (!ct) {
      return true;
    }
    if (REJECT_CT_PREFIXES.some((p) => ct.startsWith(p)) || REJECT_CT_EXACT.has(ct)) {
      return false;
    }
    return (
      ct === "text/plain" ||
      ct === "application/xml" ||
      ct === "text/xml" ||
      ct === "application/octet-stream" ||
      ct.startsWith("image/")
    );
  }

  async function readBoundedManifestText(response, limit) {
    const body = response && response.body;
    if (!body || typeof body.getReader !== "function") {
      const txt = await response.text();
      return typeof txt === "string" && txt.length <= limit ? txt : null;
    }
    const reader = body.getReader();
    const decoder = typeof TextDecoder === "function" ? new TextDecoder("utf-8") : null;
    let total = 0;
    let out = "";
    let checkedPrefix = false;
    try {
      while (true) {
        const { done, value } = await reader.read();
        if (done) {
          break;
        }
        const size = value ? value.byteLength || value.length || 0 : 0;
        if (!checkedPrefix && size > 0) {
          if (hasBinaryMagic(value)) {
            reader.cancel().catch(() => {});
            return null;
          }
          if (decoder) {
            const firstText = decoder.decode(value, { stream: true });
            out += firstText;
            if (out.trimStart().length > 0) {
              checkedPrefix = true;
              if (!looksLikeManifestChunkPrefix(out)) {
                reader.cancel().catch(() => {});
                return null;
              }
            }
          } else {
            checkedPrefix = true;
          }
          total += size;
          if (total > limit) {
            reader.cancel().catch(() => {});
            return null;
          }
          continue;
        }
        total += size;
        if (total > limit) {
          reader.cancel().catch(() => {});
          return null;
        }
        if (decoder && value) {
          out += decoder.decode(value, { stream: true });
          if (!checkedPrefix && out.trimStart().length > 0) {
            checkedPrefix = true;
            if (!looksLikeManifestChunkPrefix(out)) {
              reader.cancel().catch(() => {});
              return null;
            }
          }
        }
      }
      if (decoder) {
        out += decoder.decode();
      }
      return out;
    } catch {
      return null;
    }
  }

  function reportManifestBody(url, contentType, text) {
    if (!url || typeof text !== "string" || text.length === 0 || text.length > MAX_MANIFEST_BYTES) {
      return;
    }
    const manifestKind = detectInlineManifestKind(text);
    if (!manifestKind) {
      return;
    }
    emit("manifest_body", {
      url,
      kind: manifestKind,
      contentType: contentType || "",
      content: text,
      pageUrl: getEffectivePageUrl(),
    });
  }

  // 1) Erken DRM tespiti: yalnızca aktif şifreli oturum / setMediaKeys çağrıldığında işaretle
  try {
    if (typeof HTMLMediaElement !== "undefined" && HTMLMediaElement.prototype.setMediaKeys) {
      const origSetMediaKeys = HTMLMediaElement.prototype.setMediaKeys;
      HTMLMediaElement.prototype.setMediaKeys = function damlaSetMediaKeys(mediaKeys) {
        if (mediaKeys) {
          emit("drm", { reason: "setMediaKeys", pageUrl: getEffectivePageUrl() });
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
        emit("drm", { reason: "createSession", pageUrl: getEffectivePageUrl() });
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
            const isBinaryMedia = REJECT_CT_PREFIXES.some((p) => type.startsWith(p));
            if (!isBinaryMedia && typeof obj.text === "function") {
              obj
                .text()
                .then((text) => {
                  const manifestKind = detectInlineManifestKind(text);
                  if (manifestKind) {
                    const effUrl = getEffectivePageUrl();
                    emit("blob_manifest", {
                      blobUrl,
                      kind: manifestKind,
                      content: text,
                      baseUrl: effUrl,
                      pageUrl: effUrl,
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

  // 3) fetch() manifest gövde gözlemi (uzantısız / sahte MIME dahil)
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
              const finalUrl = resolveAbsoluteUrl(response.url, reqUrl);
              if (!finalUrl || !shouldInspectFetch(response, finalUrl)) {
                return;
              }
              const ct = response.headers ? response.headers.get("content-type") || "" : "";
              readBoundedManifestText(response.clone(), MAX_MANIFEST_BYTES)
                .then((text) => {
                  if (text) {
                    reportManifestBody(finalUrl, ct, text);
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

  // 4) XMLHttpRequest manifest gövde gözlemi (text, arraybuffer, blob, document destekli)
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
              const finalUrl = resolveAbsoluteUrl(this.responseURL, this.__damlaXhrUrl);
              if (!finalUrl) {
                return;
              }
              const rawCt = this.getResponseHeader("content-type") || "";
              const ct = rawCt.split(";")[0].trim().toLowerCase();
              const isKnownManifest = looksLikeManifestUrl(finalUrl) || looksLikeManifestMime(ct);
              if (
                !isKnownManifest &&
                ct &&
                (REJECT_CT_PREFIXES.some((p) => ct.startsWith(p)) || REJECT_CT_EXACT.has(ct))
              ) {
                return;
              }

              const rt = this.responseType || "";
              if (rt === "" || rt === "text") {
                const text = typeof this.responseText === "string" ? this.responseText : "";
                if (text && text.length <= MAX_MANIFEST_BYTES) {
                  reportManifestBody(finalUrl, rawCt, text);
                }
                return;
              }

              if (rt === "arraybuffer") {
                const buf = this.response;
                if (
                  Object.prototype.toString.call(buf) === "[object ArrayBuffer]" &&
                  buf.byteLength > 16 &&
                  buf.byteLength <= MAX_MANIFEST_BYTES
                ) {
                  const head = new Uint8Array(buf, 0, Math.min(64, buf.byteLength));
                  if (!hasBinaryMagic(head) && typeof TextDecoder === "function") {
                    const headText = new TextDecoder("utf-8", { fatal: false }).decode(head);
                    if (looksLikeManifestChunkPrefix(headText)) {
                      const fullText = new TextDecoder("utf-8", { fatal: false }).decode(
                        new Uint8Array(buf),
                      );
                      reportManifestBody(finalUrl, rawCt, fullText);
                    }
                  }
                }
                return;
              }

              if (rt === "blob") {
                const blob = this.response;
                if (
                  Object.prototype.toString.call(blob) === "[object Blob]" &&
                  blob.size > 16 &&
                  blob.size <= MAX_MANIFEST_BYTES &&
                  typeof blob.text === "function"
                ) {
                  const bt = String(blob.type || "").toLowerCase();
                  if (!REJECT_CT_PREFIXES.some((p) => bt.startsWith(p))) {
                    blob
                      .text()
                      .then((text) => reportManifestBody(finalUrl, rawCt, text))
                      .catch(() => {});
                  }
                }
                return;
              }

              if (rt === "document") {
                const doc = this.response;
                const rootEl = doc && doc.documentElement;
                if (
                  rootEl &&
                  String(rootEl.localName || rootEl.tagName || "").toUpperCase() === "MPD" &&
                  typeof XMLSerializer === "function"
                ) {
                  const xml = new XMLSerializer().serializeToString(doc);
                  if (typeof xml === "string" && xml.length <= MAX_MANIFEST_BYTES) {
                    reportManifestBody(finalUrl, rawCt, xml);
                  }
                }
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
