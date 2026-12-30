import {
  canonicalStreamKey,
  classifyMediaCandidate,
  cleanPageTitle,
  filterAndRankStreams,
  isAdOrTrackerUrl,
  isDirectPlatformUrl,
  isHttpUrl,
  mergeStreamHeaders,
  parseManifestMetadata,
  sanitizeForwardHeaders,
  stripUrlFragment,
  trimInlineManifestForStorage,
} from "./lib/media-filter.js";

const NATIVE_HOST_NAME = "com.damla.bridge";
const MAX_STREAMS_PER_TAB = 12;
const MAX_REQUEST_CACHE = 400;
const MAX_RECENT_URL_HEADERS = 160;
const RECENT_URL_HEADERS_TTL_MS = 15_000;
const SEND_COOLDOWN_MS = 3000;
const BADGE_BG_COLOR = "#2563EB";

const pendingRequestHeaders = new Map();
const recentUrlHeaders = new Map();
const tabUrlCache = new Map();
const tabLocks = new Map();
const inFlightSends = new Map();

function storageKeyForTab(tabId) {
  return `tab_${tabId}`;
}

function emptyTabState(tabUrl = "") {
  return {
    tabUrl,
    pageTitle: "",
    drmDetected: false,
    videoHint: null,
    streams: [],
    updatedAt: Date.now(),
  };
}

function withTabLock(tabId, fn) {
  const previous = tabLocks.get(tabId) || Promise.resolve();
  const next = previous
    .catch(() => {})
    .then(fn)
    .finally(() => {
      if (tabLocks.get(tabId) === next) {
        tabLocks.delete(tabId);
      }
    });
  tabLocks.set(tabId, next);
  return next;
}

async function readTabState(tabId) {
  const key = storageKeyForTab(tabId);
  const res = await chrome.storage.session.get(key);
  return res[key] || emptyTabState(tabUrlCache.get(tabId) || "");
}

function sortStreamsForRetention(streams) {
  return streams.sort((a, b) => {
    const masterDiff = (b.isMaster ? 1 : 0) - (a.isMaster ? 1 : 0);
    if (masterDiff !== 0) {
      return masterDiff;
    }
    const inlineDiff = (b.inlineManifest ? 1 : 0) - (a.inlineManifest ? 1 : 0);
    if (inlineDiff !== 0) {
      return inlineDiff;
    }
    return (b.detectedAt || 0) - (a.detectedAt || 0);
  });
}

async function writeTabState(tabId, state) {
  const key = storageKeyForTab(tabId);
  state.updatedAt = Date.now();
  if (state.streams.length > MAX_STREAMS_PER_TAB) {
    state.streams = sortStreamsForRetention(state.streams).slice(0, MAX_STREAMS_PER_TAB);
  }
  try {
    await chrome.storage.session.set({ [key]: state });
  } catch {
    // 10 MB `chrome.storage.session` kotası dolarsa birincil dışı `inlineManifest` gövdelerini kırpıp tekrar dene.
    const ranked = sortStreamsForRetention([...state.streams]);
    for (let i = 1; i < ranked.length; i += 1) {
      ranked[i] = { ...ranked[i], inlineManifest: null };
    }
    state.streams = ranked;
    try {
      await chrome.storage.session.set({ [key]: state });
    } catch {
      if (state.streams.length > 0) {
        state.streams[0] = { ...state.streams[0], inlineManifest: null };
        await chrome.storage.session.set({ [key]: state }).catch(() => {});
      }
    }
  }
  await updateTabBadge(tabId, state);
}

function purgeRecentUrlHeadersForTab(tabId) {
  const prefix = `${tabId}:`;
  for (const key of recentUrlHeaders.keys()) {
    if (key.startsWith(prefix)) {
      recentUrlHeaders.delete(key);
    }
  }
}

async function clearTabState(tabId, newUrl = "") {
  const key = storageKeyForTab(tabId);
  purgeRecentUrlHeadersForTab(tabId);
  await chrome.storage.session.remove(key);
  if (newUrl) {
    tabUrlCache.set(tabId, newUrl);
  } else {
    tabUrlCache.delete(tabId);
  }
  try {
    await chrome.action.setBadgeText({ tabId, text: "" });
  } catch {
    // Sekme kapanmış olabilir
  }
}

async function updateTabBadge(tabId, state) {
  try {
    if (isDirectPlatformUrl(state.tabUrl).isDirect) {
      await chrome.action.setBadgeText({ tabId, text: "" });
      return;
    }
    const { primary, others } = filterAndRankStreams(state.streams, state.videoHint);
    const count = primary ? 1 + others.length : 0;
    if (count > 0) {
      await chrome.action.setBadgeBackgroundColor({ tabId, color: BADGE_BG_COLOR });
      await chrome.action.setBadgeText({ tabId, text: count > 9 ? "9+" : String(count) });
    } else {
      await chrome.action.setBadgeText({ tabId, text: "" });
    }
  } catch {
    // Sekme kapanmış olabilir
  }
}

async function resolveTabInfo(tabId) {
  if (tabId < 0) {
    return { url: "", title: "" };
  }
  try {
    const tab = await chrome.tabs.get(tabId);
    const url = tab?.url || "";
    if (url) {
      tabUrlCache.set(tabId, url);
    }
    return { url, title: tab?.title || "" };
  } catch {
    return { url: tabUrlCache.get(tabId) || "", title: "" };
  }
}

function getHeaderValue(headers, name) {
  if (!Array.isArray(headers)) {
    return "";
  }
  const target = name.toLowerCase();
  for (const h of headers) {
    if (h && typeof h.name === "string" && h.name.toLowerCase() === target) {
      return typeof h.value === "string" ? h.value : "";
    }
  }
  return "";
}

function pruneRecentUrlHeaders(now = Date.now()) {
  for (const [k, v] of recentUrlHeaders.entries()) {
    if (v.expiresAt <= now) {
      recentUrlHeaders.delete(k);
    }
  }
  while (recentUrlHeaders.size > MAX_RECENT_URL_HEADERS) {
    const oldestKey = recentUrlHeaders.keys().next().value;
    if (oldestKey === undefined) {
      break;
    }
    recentUrlHeaders.delete(oldestKey);
  }
}

function cacheRequestHeaders(requestId, tabId, url, headers) {
  if (!requestId || !Array.isArray(headers)) {
    return;
  }
  const clean = sanitizeForwardHeaders(headers);
  if (pendingRequestHeaders.size >= MAX_REQUEST_CACHE) {
    const oldestKey = pendingRequestHeaders.keys().next().value;
    if (oldestKey !== undefined) {
      pendingRequestHeaders.delete(oldestKey);
    }
  }
  pendingRequestHeaders.set(requestId, clean);

  if (tabId >= 0 && typeof url === "string" && clean.length > 0) {
    const now = Date.now();
    pruneRecentUrlHeaders(now);
    const urlKey = `${tabId}:${url}`;
    recentUrlHeaders.delete(urlKey);
    recentUrlHeaders.set(urlKey, { headers: clean, expiresAt: now + RECENT_URL_HEADERS_TTL_MS });
  }
}

function lookupRecentUrlHeaders(tabId, url) {
  if (tabId < 0 || typeof url !== "string" || !url) {
    return [];
  }
  const now = Date.now();
  pruneRecentUrlHeaders(now);
  const entry = recentUrlHeaders.get(`${tabId}:${url}`);
  return entry ? entry.headers : [];
}

function computeManifestBaseUrl(rawUrl) {
  if (!isHttpUrl(rawUrl)) {
    return null;
  }
  try {
    return new URL("./", rawUrl).href;
  } catch {
    return rawUrl;
  }
}

function upsertStream(state, incoming) {
  const key = canonicalStreamKey(incoming.url, incoming.inlineManifest);
  const idx = state.streams.findIndex((s) => s.canonicalKey === key || s.url === incoming.url);
  if (idx >= 0) {
    const prev = state.streams[idx];
    const mergedHdr = mergeStreamHeaders(prev.headers, incoming.headers, {
      prevAuthoritative: Boolean(prev.headersAuthoritative),
      incomingAuthoritative: Boolean(incoming.headersAuthoritative),
    });
    const resolvedIsMaster = incoming.manifestParsed
      ? Boolean(incoming.isMaster)
      : prev.manifestParsed
        ? Boolean(prev.isMaster)
        : Boolean(prev.isMaster || incoming.isMaster);
    state.streams[idx] = {
      ...prev,
      ...incoming,
      canonicalKey: key,
      manifestParsed: Boolean(prev.manifestParsed || incoming.manifestParsed),
      isMaster: resolvedIsMaster,
      drm: Boolean(prev.drm || incoming.drm),
      isAudioOnly: Boolean(incoming.isAudioOnly ?? prev.isAudioOnly),
      resolutionHeight:
        Math.max(prev.resolutionHeight || 0, incoming.resolutionHeight || 0) || null,
      durationSecs: incoming.durationSecs ?? prev.durationSecs ?? null,
      contentLength:
        Math.max(prev.contentLength || 0, incoming.contentLength || 0) || null,
      headers: mergedHdr.headers,
      headersAuthoritative: mergedHdr.headersAuthoritative,
      inlineManifest: incoming.inlineManifest || prev.inlineManifest || null,
      baseUrl: incoming.baseUrl || prev.baseUrl || null,
      pageUrl: incoming.pageUrl || prev.pageUrl || state.tabUrl || null,
      title: incoming.title || prev.title || state.pageTitle || null,
      detectedAt: Date.now(),
    };
  } else {
    const initialHeaders = sanitizeForwardHeaders(incoming.headers);
    state.streams.push({
      id: `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 7)}`,
      canonicalKey: key,
      url: incoming.url,
      kind: incoming.kind,
      manifestParsed: Boolean(incoming.manifestParsed),
      isMaster: Boolean(incoming.isMaster),
      drm: Boolean(incoming.drm),
      isAudioOnly: Boolean(incoming.isAudioOnly),
      resolutionHeight: incoming.resolutionHeight || null,
      durationSecs: incoming.durationSecs ?? null,
      isLive: Boolean(incoming.isLive),
      contentLength: incoming.contentLength ?? null,
      headers: initialHeaders,
      headersAuthoritative: initialHeaders.length > 0 && Boolean(incoming.headersAuthoritative),
      inlineManifest: incoming.inlineManifest || null,
      baseUrl: incoming.baseUrl || null,
      pageUrl: incoming.pageUrl || state.tabUrl || null,
      title: incoming.title || state.pageTitle || null,
      detectedAt: Date.now(),
    });
  }
}

function registerWebRequestListeners() {
  const filter = { urls: ["http://*/*", "https://*/*"] };

  const onBeforeSend = (details) => {
    if (details.tabId < 0) {
      return;
    }
    const cachedTabUrl = tabUrlCache.get(details.tabId);
    if (cachedTabUrl && isDirectPlatformUrl(cachedTabUrl).isDirect) {
      return;
    }
    cacheRequestHeaders(details.requestId, details.tabId, details.url, details.requestHeaders);
  };

  try {
    chrome.webRequest.onBeforeSendHeaders.addListener(onBeforeSend, filter, [
      "requestHeaders",
      "extraHeaders",
    ]);
  } catch {
    chrome.webRequest.onBeforeSendHeaders.addListener(onBeforeSend, filter, ["requestHeaders"]);
  }

  chrome.webRequest.onHeadersReceived.addListener(
    (details) => {
      const headers =
        pendingRequestHeaders.get(details.requestId) ||
        lookupRecentUrlHeaders(details.tabId, details.url);
      if (details.tabId < 0) {
        return;
      }
      if ((details.statusCode < 200 || details.statusCode >= 300) && details.statusCode !== 304) {
        return;
      }

      const contentType = getHeaderValue(details.responseHeaders, "content-type");
      const contentLength = getHeaderValue(details.responseHeaders, "content-length");
      const contentRange = getHeaderValue(details.responseHeaders, "content-range");

      const classified = classifyMediaCandidate({
        url: details.url,
        contentType,
        contentLength,
        contentRange,
      });
      if (!classified) {
        return;
      }

      void withTabLock(details.tabId, async () => {
        const tabInfo = await resolveTabInfo(details.tabId);
        if (!isHttpUrl(tabInfo.url) || isDirectPlatformUrl(tabInfo.url).isDirect) {
          return;
        }
        const state = await readTabState(details.tabId);
        state.tabUrl = tabInfo.url;
        if (tabInfo.title && !state.pageTitle) {
          state.pageTitle = tabInfo.title;
        }

        upsertStream(state, {
          url: details.url,
          kind: classified.kind,
          isMaster: classified.isMasterHint,
          contentLength: classified.contentLength ?? null,
          headers,
          headersAuthoritative: headers.length > 0,
          pageUrl: tabInfo.url,
          title: state.pageTitle || tabInfo.title || "",
        });
        await writeTabState(details.tabId, state);
      });
    },
    filter,
    ["responseHeaders"],
  );

  const cleanupRequest = (details) => {
    if (details?.requestId) {
      pendingRequestHeaders.delete(details.requestId);
    }
  };
  chrome.webRequest.onCompleted.addListener(cleanupRequest, filter);
  chrome.webRequest.onErrorOccurred.addListener(cleanupRequest, filter);
}

registerWebRequestListeners();

chrome.tabs.onRemoved.addListener((tabId) => {
  void withTabLock(tabId, () => clearTabState(tabId));
});

chrome.tabs.onUpdated.addListener((tabId, changeInfo, tab) => {
  if (typeof changeInfo.url === "string") {
    const nextUrl = changeInfo.url;
    void withTabLock(tabId, async () => {
      const state = await readTabState(tabId);
      const prevUrl = state.tabUrl || tabUrlCache.get(tabId) || "";
      tabUrlCache.set(tabId, nextUrl);
      // Yalnızca `#fragment` değiştiyse (veya SW uykudan uyandıktan sonra aynı sayfada `replaceState`)
      // canlı akışları silme; gerçek sayfa geçişinde temizle.
      if (prevUrl && stripUrlFragment(prevUrl) !== stripUrlFragment(nextUrl)) {
        await clearTabState(tabId, nextUrl);
      } else if (state.tabUrl !== nextUrl) {
        state.tabUrl = nextUrl;
        await writeTabState(tabId, state);
      }
    });
  } else if (changeInfo.status === "loading") {
    // Aynı URL'de F5 yenilemede eski süresi dolmuş akışları ve bayat DRM bayrağını temizle.
    const nextUrl = tab?.url || tabUrlCache.get(tabId) || "";
    void withTabLock(tabId, () => clearTabState(tabId, nextUrl));
  } else if (changeInfo.title && tab?.url) {
    tabUrlCache.set(tabId, tab.url);
    if (!isDirectPlatformUrl(tab.url).isDirect) {
      void withTabLock(tabId, async () => {
        const state = await readTabState(tabId);
        if (stripUrlFragment(state.tabUrl) === stripUrlFragment(tab.url) && !state.pageTitle) {
          state.pageTitle = changeInfo.title;
          await writeTabState(tabId, state);
        }
      });
    }
  }
});

function sendNativeMessage(payload) {
  return new Promise((resolve) => {
    try {
      chrome.runtime.sendNativeMessage(NATIVE_HOST_NAME, payload, (response) => {
        const err = chrome.runtime.lastError;
        if (err) {
          resolve({ ok: false, hostError: err.message || "Bağlantı hatası" });
          return;
        }
        resolve({ ok: true, response });
      });
    } catch (err) {
      resolve({ ok: false, hostError: err instanceof Error ? err.message : "Bağlantı hatası" });
    }
  });
}

async function pingBridge() {
  const res = await sendNativeMessage({ type: "ping" });
  return Boolean(res.ok && res.response && res.response.type === "pong");
}

async function probeTabContent(tabId) {
  try {
    return await new Promise((resolve) => {
      chrome.tabs.sendMessage(tabId, { type: "DAMLA_PROBE_PAGE" }, (res) => {
        if (chrome.runtime.lastError) {
          resolve(null);
          return;
        }
        resolve(res || null);
      });
    });
  } catch {
    return null;
  }
}

async function handleGetPopupState() {
  const tabs = await chrome.tabs.query({ active: true, currentWindow: true });
  const activeTab = tabs[0];
  const bridgeConnected = await pingBridge();
  const extensionId = chrome.runtime.id;

  if (!activeTab || typeof activeTab.id !== "number" || !isHttpUrl(activeTab.url)) {
    return {
      mode: "unsupported",
      bridgeConnected,
      extensionId,
    };
  }

  const tabId = activeTab.id;
  const pageUrl = activeTab.url;
  tabUrlCache.set(tabId, pageUrl);

  const direct = isDirectPlatformUrl(pageUrl);
  if (direct.isDirect) {
    return {
      mode: "direct_platform",
      tabId,
      pageUrl,
      title: cleanPageTitle(activeTab.title, pageUrl),
      platformLabel: direct.label,
      platformDomain: direct.domain,
      bridgeConnected,
      extensionId,
    };
  }

  const state = await withTabLock(tabId, async () => {
    const current = await readTabState(tabId);
    current.tabUrl = pageUrl;
    if (activeTab.title && !current.pageTitle) {
      current.pageTitle = activeTab.title;
    }

    const probe = await probeTabContent(tabId);
    if (probe) {
      if (probe.title) {
        current.pageTitle = probe.title;
      }
      if (probe.height > 0) {
        current.videoHint = {
          width: probe.width || 0,
          height: probe.height,
          durationSecs: probe.durationSecs ?? null,
        };
      }
      if (Array.isArray(probe.sources)) {
        for (const src of probe.sources) {
          const classified = classifyMediaCandidate({ url: src });
          if (classified) {
            const recentHeaders = lookupRecentUrlHeaders(tabId, src);
            upsertStream(current, {
              url: src,
              kind: classified.kind,
              isMaster: classified.isMasterHint,
              resolutionHeight: probe.height || null,
              durationSecs: probe.durationSecs ?? null,
              pageUrl,
              title: current.pageTitle || activeTab.title || "",
              headers: recentHeaders,
              headersAuthoritative: recentHeaders.length > 0,
            });
          }
        }
      }
      await writeTabState(tabId, current);
    }

    return current;
  });

  const ranked = filterAndRankStreams(state.streams, state.videoHint);
  const pageTitle = cleanPageTitle(state.pageTitle || activeTab.title, pageUrl);

  const serializeForPopup = (stream) => ({
    id: stream.id,
    canonicalKey: stream.canonicalKey,
    url: stream.url,
    title: cleanPageTitle(stream.title || pageTitle, pageUrl),
    resolutionLabel: stream.resolutionLabel,
  });

  return {
    mode: "detected_streams",
    tabId,
    pageUrl,
    title: pageTitle,
    drmDetected: Boolean(state.drmDetected || ranked.drmBlockedCount > 0),
    primary: ranked.primary ? serializeForPopup(ranked.primary) : null,
    others: ranked.others.map(serializeForPopup),
    bridgeConnected,
    extensionId,
  };
}

function pruneInFlightSends(now = Date.now()) {
  for (const [key, entry] of inFlightSends.entries()) {
    if (!entry.inFlight && entry.until <= now) {
      inFlightSends.delete(key);
    }
  }
}

async function handleSendToDamla(req) {
  const tabId = req?.tabId;
  const mode = req?.mode;
  const streamId = req?.streamId || null;

  if (typeof tabId !== "number" || tabId < 0) {
    return { ok: false, message: "Geçerli sekme bulunamadı." };
  }

  const now = Date.now();
  pruneInFlightSends(now);
  const sendKey = `${tabId}:${mode}:${streamId || req?.pageUrl || ""}`;
  const existingLock = inFlightSends.get(sendKey);
  if (existingLock && (existingLock.inFlight || now < existingLock.until)) {
    return { ok: false, duplicate: true, message: "İstek zaten gönderiliyor." };
  }
  inFlightSends.set(sendKey, { inFlight: true, until: 0 });

  let keepCooldown = false;
  try {
    let payload = null;

    if (mode === "direct_platform") {
      if (!isHttpUrl(req?.pageUrl)) {
        return { ok: false, message: "Geçerli bir sayfa bağlantısı bulunamadı." };
      }
      payload = {
        type: "enqueue",
        url: req.pageUrl,
        page_url: req.pageUrl,
        title: cleanPageTitle(req.title, req.pageUrl),
        format: "video_mp4",
        quality: "best",
        headers: [],
      };
    } else {
      const state = await readTabState(tabId);
      const stream = state.streams.find(
        (s) => s.id === streamId || (req?.canonicalKey && s.canonicalKey === req.canonicalKey),
      );
      if (!stream) {
        return { ok: false, message: "Video akışı artık mevcut değil. Sayfayı yenileyip tekrar deneyin." };
      }
      if (stream.drm) {
        return { ok: false, message: "Bu sayfadaki video koruma nedeniyle indirilemiyor." };
      }

      const headers = sanitizeForwardHeaders(stream.headers);
      const fallbackReferer = isHttpUrl(stream.pageUrl) ? stream.pageUrl : state.tabUrl;
      if (isHttpUrl(fallbackReferer) && !headers.some(([k]) => k.toLowerCase() === "referer")) {
        headers.push(["Referer", fallbackReferer]);
      }

      payload = {
        type: "enqueue",
        url: stream.url,
        page_url: isHttpUrl(stream.pageUrl) ? stream.pageUrl : null,
        title: cleanPageTitle(stream.title || state.pageTitle, stream.pageUrl || state.tabUrl),
        format: "video_mp4",
        quality: "best",
        headers,
      };
      if (isHttpUrl(stream.baseUrl)) {
        payload.base_url = stream.baseUrl;
      }
      if (stream.inlineManifest) {
        payload.inline_manifest = stream.inlineManifest;
      }
    }

    const result = await sendNativeMessage(payload);
    if (!result.ok) {
      return {
        ok: false,
        notConnected: true,
        message: "Damla masaüstü uygulaması bağlı değil. Ayarlar → Tarayıcı Eklentisi ekranından bağlayın.",
      };
    }

    const resp = result.response;
    if (resp && resp.type === "queued") {
      keepCooldown = true;
      inFlightSends.set(sendKey, { inFlight: false, until: Date.now() + SEND_COOLDOWN_MS });
      return {
        ok: true,
        inboxId: resp.inbox_id,
        message: "Damla'ya gönderildi.",
      };
    }

    return {
      ok: false,
      message:
        resp && resp.type === "error" && typeof resp.message === "string"
          ? resp.message
          : "İndirme isteği iletilemedi.",
    };
  } catch {
    return { ok: false, message: "İndirme isteği gönderilirken beklenmeyen bir sorun oluştu." };
  } finally {
    if (!keepCooldown) {
      inFlightSends.delete(sendKey);
    }
  }
}

chrome.runtime.onMessage.addListener((message, sender, sendResponse) => {
  if (!message || typeof message.type !== "string") {
    return false;
  }

  if (message.type === "DAMLA_GET_POPUP_STATE") {
    void handleGetPopupState()
      .then(sendResponse)
      .catch(() =>
        sendResponse({
          mode: "unsupported",
          bridgeConnected: false,
          extensionId: chrome.runtime.id,
        }),
      );
    return true;
  }

  if (message.type === "DAMLA_SEND_TO_DAMLA") {
    void handleSendToDamla(message.payload)
      .then(sendResponse)
      .catch(() =>
        sendResponse({
          ok: false,
          message: "İndirme isteği gönderilirken beklenmeyen bir sorun oluştu.",
        }),
      );
    return true;
  }

  const tabId = sender?.tab?.id;
  if (typeof tabId !== "number" || tabId < 0) {
    return false;
  }

  const tabUrl = sender.tab.url || "";
  if (!isHttpUrl(tabUrl) || isDirectPlatformUrl(tabUrl).isDirect) {
    return false;
  }
  tabUrlCache.set(tabId, tabUrl);
  const isTopFrame = (sender?.frameId ?? 0) === 0;

  if (message.type === "DAMLA_DRM_DETECTED") {
    void withTabLock(tabId, async () => {
      const state = await readTabState(tabId);
      state.tabUrl = tabUrl;
      state.drmDetected = true;
      await writeTabState(tabId, state);
    });
    return false;
  }

  if (message.type === "DAMLA_BLOB_MANIFEST" && message.payload) {
    const { blobUrl, kind, content, baseUrl, pageUrl, title } = message.payload;
    if (typeof blobUrl !== "string" || !blobUrl.startsWith("blob:")) {
      return false;
    }
    const meta = parseManifestMetadata(content, kind);
    if (!meta) {
      return false;
    }
    const frameUrl = isHttpUrl(sender?.url)
      ? sender.url
      : isHttpUrl(pageUrl)
        ? pageUrl
        : tabUrl;
    const inlineManifest = trimInlineManifestForStorage({
      content,
      kind: meta.kind,
      base_url: isHttpUrl(baseUrl) ? baseUrl : frameUrl,
    });

    void withTabLock(tabId, async () => {
      const state = await readTabState(tabId);
      state.tabUrl = tabUrl;
      if (isTopFrame && title) {
        state.pageTitle = title;
      } else if (!state.pageTitle && sender.tab.title) {
        state.pageTitle = sender.tab.title;
      }
      if (meta.drm) {
        state.drmDetected = true;
      }
      if (inlineManifest) {
        upsertStream(state, {
          url: blobUrl,
          kind: meta.kind,
          manifestParsed: true,
          isMaster: meta.isMaster,
          drm: meta.drm,
          isAudioOnly: meta.isAudioOnly,
          resolutionHeight: meta.resolutionHeight,
          durationSecs: meta.durationSecs,
          isLive: meta.isLive,
          baseUrl: inlineManifest.base_url,
          inlineManifest,
          pageUrl: frameUrl,
          title: state.pageTitle || sender.tab.title || "",
          headers: isHttpUrl(frameUrl) ? [["Referer", frameUrl]] : [],
          headersAuthoritative: false,
        });
      }
      await writeTabState(tabId, state);
    });
    return false;
  }

  if (message.type === "DAMLA_MANIFEST_BODY" && message.payload) {
    const { url, kind, content, pageUrl, title } = message.payload;
    if (!isHttpUrl(url) || isAdOrTrackerUrl(url)) {
      return false;
    }
    const meta = parseManifestMetadata(content, kind);
    if (!meta) {
      return false;
    }
    const capturedHeaders = lookupRecentUrlHeaders(tabId, url);
    const baseUrl = computeManifestBaseUrl(url);
    const inlineManifest = !meta.isLive
      ? trimInlineManifestForStorage({
          content,
          kind: meta.kind,
          base_url: baseUrl,
        })
      : null;
    const frameUrl = isHttpUrl(sender?.url)
      ? sender.url
      : isHttpUrl(pageUrl)
        ? pageUrl
        : tabUrl;

    void withTabLock(tabId, async () => {
      const state = await readTabState(tabId);
      state.tabUrl = tabUrl;
      if (isTopFrame && title) {
        state.pageTitle = title;
      } else if (!state.pageTitle && sender.tab.title) {
        state.pageTitle = sender.tab.title;
      }
      if (meta.drm) {
        state.drmDetected = true;
      }
      upsertStream(state, {
        url,
        kind: meta.kind,
        manifestParsed: true,
        isMaster: meta.isMaster,
        drm: meta.drm,
        isAudioOnly: meta.isAudioOnly,
        resolutionHeight: meta.resolutionHeight,
        durationSecs: meta.durationSecs,
        isLive: meta.isLive,
        baseUrl,
        inlineManifest,
        pageUrl: frameUrl,
        title: state.pageTitle || sender.tab.title || "",
        headers: capturedHeaders,
        headersAuthoritative: capturedHeaders.length > 0,
      });
      await writeTabState(tabId, state);
    });
    return false;
  }

  if (message.type === "DAMLA_VIDEO_METADATA" && message.payload) {
    const { sources, width, height, durationSecs, pageUrl, title } = message.payload;
    const frameUrl = isHttpUrl(sender?.url)
      ? sender.url
      : isHttpUrl(pageUrl)
        ? pageUrl
        : tabUrl;
    void withTabLock(tabId, async () => {
      const state = await readTabState(tabId);
      state.tabUrl = tabUrl;
      if (isTopFrame && title) {
        state.pageTitle = title;
      } else if (!state.pageTitle && sender.tab.title) {
        state.pageTitle = sender.tab.title;
      }
      if (typeof height === "number" && height >= 144) {
        state.videoHint = {
          width: width || 0,
          height,
          durationSecs: durationSecs ?? null,
        };
      }
      if (Array.isArray(sources)) {
        for (const src of sources) {
          const classified = classifyMediaCandidate({ url: src });
          if (classified) {
            const capturedHeaders = lookupRecentUrlHeaders(tabId, src);
            upsertStream(state, {
              url: src,
              kind: classified.kind,
              isMaster: classified.isMasterHint,
              resolutionHeight: height || null,
              durationSecs: durationSecs ?? null,
              pageUrl: frameUrl,
              title: state.pageTitle || sender.tab.title || "",
              headers: capturedHeaders,
              headersAuthoritative: capturedHeaders.length > 0,
            });
          }
        }
      }
      await writeTabState(tabId, state);
    });
    return false;
  }

  return false;
});
