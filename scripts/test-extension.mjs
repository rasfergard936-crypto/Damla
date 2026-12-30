import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";

import {
  canonicalStreamKey,
  classifyMediaCandidate,
  cleanPageTitle,
  filterAndRankStreams,
  isAdOrTrackerUrl,
  isDirectPlatformUrl,
  isSegmentOrNoiseUrl,
  parseManifestMetadata,
  sanitizeForwardHeaders,
} from "../extension/lib/media-filter.js";

const EXT_DIR = path.resolve(import.meta.dirname, "../extension");

test("manifest.json is valid MV3 with required permissions, MAIN world page-hook, and icons", () => {
  const manifest = JSON.parse(fs.readFileSync(path.join(EXT_DIR, "manifest.json"), "utf8"));
  assert.equal(manifest.manifest_version, 3);
  assert.ok(manifest.permissions.includes("webRequest"));
  assert.ok(manifest.permissions.includes("nativeMessaging"));
  assert.ok(manifest.permissions.includes("storage"));
  assert.ok(manifest.permissions.includes("tabs"));
  assert.ok(!manifest.permissions.includes("webRequestBlocking"));

  const mainHook = manifest.content_scripts.find((c) => c.js.includes("page-hook.js"));
  assert.ok(mainHook, "page-hook.js content script must exist");
  assert.equal(mainHook.world, "MAIN");
  assert.equal(mainHook.run_at, "document_start");

  for (const size of ["16", "32", "48", "128"]) {
    const iconRel = manifest.icons[size];
    assert.ok(iconRel, `icon ${size} must be defined`);
    assert.ok(fs.existsSync(path.join(EXT_DIR, iconRel)), `icon file ${iconRel} must exist`);
  }
});

test("popup.html and popup.css obey MV3 CSP, zero-jargon, and anti-AI-slop rules", () => {
  const html = fs.readFileSync(path.join(EXT_DIR, "popup.html"), "utf8");
  const css = fs.readFileSync(path.join(EXT_DIR, "popup.css"), "utf8");
  const js = fs.readFileSync(path.join(EXT_DIR, "popup.js"), "utf8");

  // Strict MV3 CSP: zero inline scripts or inline event handlers
  assert.ok(!/<script(?![^>]*\bsrc=)[^>]*>/i.test(html), "no inline <script> allowed");
  assert.ok(!/\bon[a-z]+\s*=/i.test(html), "no inline onclick/on* attributes allowed");
  assert.ok(!/\binnerHTML\b/.test(js), "avoid innerHTML in popup.js");

  // Anti-AI-slop CSS checks
  for (const forbidden of [
    "linear-gradient",
    "radial-gradient",
    "backdrop-blur",
    "backdrop-filter",
    "animate-bounce",
    "animate-pulse",
    "purple",
    "violet",
    "fuchsia",
    "indigo",
    "cyan",
  ]) {
    assert.ok(!css.toLowerCase().includes(forbidden), `forbidden CSS token found: ${forbidden}`);
  }

  // Zero technical jargon in popup user-facing HTML/JS
  const forbiddenJargon = [
    "HLS",
    "DASH",
    "MKV",
    "M3U8",
    "MPD",
    "FFmpeg",
    "yt-dlp",
    "Deno",
    "N_m3u8DL-RE",
    "Muxing",
    "Sidecar",
    "HTTP 206",
    "stderr",
    "exit code",
    "RPS",
  ];
  for (const term of forbiddenJargon) {
    const pattern = new RegExp(`\\b${term.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}\\b`, "i");
    assert.ok(!pattern.test(html), `forbidden jargon in popup.html: ${term}`);
    assert.ok(!pattern.test(js), `forbidden jargon in popup.js: ${term}`);
  }
});

test("direct platform detection covers YouTube and major social sites", () => {
  for (const url of [
    "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
    "https://youtu.be/dQw4w9WgXcQ",
    "https://m.youtube.com/shorts/abc123",
    "https://www.instagram.com/reel/xyz/",
    "https://www.tiktok.com/@user/video/123",
    "https://x.com/user/status/123456",
    "https://vimeo.com/123456789",
    "https://www.twitch.tv/videos/12345",
    "https://www.dailymotion.com/video/x8abcde",
  ]) {
    assert.equal(isDirectPlatformUrl(url).isDirect, true, `expected direct platform: ${url}`);
  }

  for (const url of [
    "https://example.com/watch/video",
    "https://news.site.org/article/123",
    "https://notyoutube.com/watch",
  ]) {
    assert.equal(isDirectPlatformUrl(url).isDirect, false, `expected non-direct: ${url}`);
  }

  assert.equal(cleanPageTitle("(2) Harika Video - YouTube", "https://youtube.com"), "Harika Video");
});

test("early DRM detection catches Widevine/PlayReady/FairPlay while allowing plain AES-128", () => {
  const plainAesM3u8 = `#EXTM3U
#EXT-X-VERSION:3
#EXT-X-KEY:METHOD=AES-128,URI="https://cdn.example.com/key.bin"
#EXTINF:6.0,
seg1.ts
#EXTINF:6.0,
seg2.ts
#EXT-X-ENDLIST`;
  const plainMeta = parseManifestMetadata(plainAesM3u8, "m3u8");
  assert.equal(plainMeta.drm, false);
  assert.equal(plainMeta.durationSecs, 12);
  assert.equal(plainMeta.isMaster, false);

  const sampleAesM3u8 = `#EXTM3U
#EXT-X-KEY:METHOD=SAMPLE-AES,URI="skd://fairplay",KEYFORMAT="com.apple.streamingkeydelivery"
#EXTINF:4.0,
seg1.ts`;
  assert.equal(parseManifestMetadata(sampleAesM3u8, "m3u8").drm, true);

  const widevineMpd = `<?xml version="1.0"?>
<MPD mediaPresentationDuration="PT10M30S">
  <Period>
    <AdaptationSet>
      <ContentProtection schemeIdUri="urn:uuid:edef8ba9-79d6-4ace-a3c8-27dcd51d21ed"/>
      <Representation height="1080" width="1920"/>
    </AdaptationSet>
  </Period>
</MPD>`;
  const mpdMeta = parseManifestMetadata(widevineMpd, "mpd");
  assert.equal(mpdMeta.drm, true);
  assert.equal(mpdMeta.resolutionHeight, 1080);
  assert.equal(mpdMeta.durationSecs, 630);
});

test("filters out ads, short clips, segments, DRM, and duplicate/variant playlists while ranking master first", () => {
  assert.equal(isAdOrTrackerUrl("https://pubads.g.doubleclick.net/gampad/ads?sz=640x480"), true);
  assert.equal(isAdOrTrackerUrl("https://cdn.example.com/video/preroll/ad.mp4"), true);
  assert.equal(isSegmentOrNoiseUrl("https://cdn.example.com/video/seg-001.ts"), true);
  assert.equal(isSegmentOrNoiseUrl("https://cdn.example.com/video/init.mp4"), true);
  assert.equal(
    classifyMediaCandidate({
      url: "https://cdn.example.com/tiny.mp4",
      contentType: "video/mp4",
      contentLength: "50000",
    }),
    null,
  );

  const k1 = canonicalStreamKey("https://cdn.example.com/v1/master.m3u8?token=aaa&expires=100");
  const k2 = canonicalStreamKey("https://cdn.example.com/v1/master.m3u8?token=bbb&expires=200");
  assert.equal(k1, k2);

  const ranked = filterAndRankStreams([
    {
      id: "ad",
      url: "https://imasdk.googleapis.com/ad.m3u8",
      kind: "m3u8",
      isMaster: true,
      detectedAt: 10,
    },
    {
      id: "short",
      url: "https://cdn.example.com/bumper.m3u8",
      kind: "m3u8",
      isMaster: false,
      durationSecs: 3,
      detectedAt: 20,
    },
    {
      id: "drm",
      url: "https://cdn.example.com/protected.mpd",
      kind: "mpd",
      isMaster: true,
      drm: true,
      detectedAt: 30,
    },
    {
      id: "variant-720",
      url: "https://cdn.example.com/shows/ep1/720p/index.m3u8",
      kind: "m3u8",
      isMaster: false,
      resolutionHeight: 720,
      detectedAt: 40,
    },
    {
      id: "master-dup-old",
      url: "https://cdn.example.com/shows/ep1/master.m3u8?token=old",
      kind: "m3u8",
      isMaster: true,
      resolutionHeight: 1080,
      detectedAt: 35,
    },
    {
      id: "master-dup-new",
      url: "https://cdn.example.com/shows/ep1/master.m3u8?token=fresh",
      kind: "m3u8",
      isMaster: true,
      headers: [["Referer", "https://site.example.com/"]],
      detectedAt: 50,
    },
    {
      id: "direct-backup",
      url: "https://cdn.example.com/fallback/clip.mp4",
      kind: "direct",
      contentLength: 12 * 1024 * 1024,
      resolutionHeight: 720,
      detectedAt: 45,
    },
  ]);

  assert.equal(ranked.drmBlockedCount, 1);
  assert.ok(ranked.primary);
  assert.equal(ranked.primary.url, "https://cdn.example.com/shows/ep1/master.m3u8?token=fresh");
  assert.equal(ranked.primary.resolutionLabel, "1080p");
  // Variant child playlist under master directory is suppressed, only direct backup remains in others
  assert.equal(ranked.others.length, 1);
  assert.equal(ranked.others[0].id, "direct-backup");
});

test("sanitizeForwardHeaders whitelists safe headers and strips CR/LF injection", () => {
  const sanitized = sanitizeForwardHeaders([
    { name: "Referer", value: "https://site.example.com/\r\nX-Evil: 1" },
    { name: "Origin", value: "https://site.example.com" },
    { name: "Sec-Fetch-Site", value: "same-origin" },
    { name: "Cookie", value: "sid=abc" },
  ]);
  assert.deepEqual(sanitized, [
    ["Referer", "https://site.example.com/ X-Evil: 1"],
    ["Origin", "https://site.example.com"],
    ["Cookie", "sid=abc"],
  ]);
});

test("background.js stores tab state in chrome.storage.session, handles direct platforms, and enforces double-click lock", async () => {
  const sessionStore = new Map();
  const messageListeners = [];
  const nativeCalls = [];
  let activeTab = {
    id: 42,
    url: "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
    title: "Test Klip - YouTube",
  };

  globalThis.chrome = {
    runtime: {
      id: "abcdefghijklmnopabcdefghijklmnop",
      lastError: null,
      onMessage: {
        addListener(fn) {
          messageListeners.push(fn);
        },
      },
      sendNativeMessage(host, payload, cb) {
        nativeCalls.push({ host, payload });
        if (payload.type === "ping") {
          cb({ type: "pong", version: "0.1.0" });
        } else if (payload.type === "enqueue") {
          cb({ type: "queued", inbox_id: "inbox-1", app_launched: true });
        } else {
          cb({ type: "error", code: "invalid_request", message: "Hata" });
        }
      },
    },
    storage: {
      session: {
        async get(key) {
          return sessionStore.has(key) ? { [key]: sessionStore.get(key) } : {};
        },
        async set(obj) {
          for (const [k, v] of Object.entries(obj)) {
            sessionStore.set(k, v);
          }
        },
        async remove(key) {
          sessionStore.delete(key);
        },
      },
    },
    action: {
      async setBadgeText() {},
      async setBadgeBackgroundColor() {},
    },
    tabs: {
      async query() {
        return [activeTab];
      },
      async get(id) {
        return id === activeTab.id ? activeTab : null;
      },
      sendMessage(_tabId, _msg, cb) {
        cb(null);
      },
      onRemoved: { addListener() {} },
      onUpdated: { addListener() {} },
    },
    webRequest: {
      onBeforeSendHeaders: { addListener() {} },
      onHeadersReceived: { addListener() {} },
      onCompleted: { addListener() {} },
      onErrorOccurred: { addListener() {} },
    },
  };

  await import("../extension/background.js");
  assert.equal(messageListeners.length, 1);
  const dispatch = (msg, sender = {}) =>
    new Promise((resolve) => {
      const keepOpen = messageListeners[0](msg, sender, resolve);
      if (!keepOpen) {
        resolve(undefined);
      }
    });

  // 1) YouTube tab -> direct_platform mode
  const ytState = await dispatch({ type: "DAMLA_GET_POPUP_STATE" });
  assert.equal(ytState.mode, "direct_platform");
  assert.equal(ytState.pageUrl, activeTab.url);
  assert.equal(ytState.title, "Test Klip");
  assert.equal(ytState.bridgeConnected, true);

  // Double-click lock on direct platform send
  const send1 = await dispatch({
    type: "DAMLA_SEND_TO_DAMLA",
    payload: {
      mode: "direct_platform",
      tabId: 42,
      pageUrl: activeTab.url,
      title: "Test Klip",
    },
  });
  assert.equal(send1.ok, true);

  const send2 = await dispatch({
    type: "DAMLA_SEND_TO_DAMLA",
    payload: {
      mode: "direct_platform",
      tabId: 42,
      pageUrl: activeTab.url,
      title: "Test Klip",
    },
  });
  assert.equal(send2.ok, false);
  assert.equal(send2.duplicate, true);

  // 2) Other website with blob: manifest -> stored in chrome.storage.session and forwarded with inline_manifest
  activeTab = {
    id: 77,
    url: "https://player.example.org/watch/9",
    title: "Özel Yayın",
  };

  await dispatch(
    {
      type: "DAMLA_BLOB_MANIFEST",
      payload: {
        blobUrl: "blob:https://player.example.org/abc-123",
        kind: "m3u8",
        content: "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=2000000,RESOLUTION=1920x1080\n1080.m3u8\n",
        baseUrl: "https://cdn.example.org/live/",
        pageUrl: activeTab.url,
        title: "Özel Yayın",
      },
    },
    { tab: activeTab },
  );

  // Wait briefly for queued tab storage write
  await new Promise((r) => setTimeout(r, 20));
  assert.ok(sessionStore.has("tab_77"), "tab state must be persisted in chrome.storage.session");

  const webState = await dispatch({ type: "DAMLA_GET_POPUP_STATE" });
  assert.equal(webState.mode, "detected_streams");
  assert.ok(webState.primary);
  assert.equal(webState.primary.resolutionLabel, "1080p");

  const sendBlob = await dispatch({
    type: "DAMLA_SEND_TO_DAMLA",
    payload: {
      mode: "detected_stream",
      tabId: 77,
      streamId: webState.primary.id,
      canonicalKey: webState.primary.canonicalKey,
    },
  });
  assert.equal(sendBlob.ok, true);

  const lastNative = nativeCalls.at(-1);
  assert.equal(lastNative.host, "com.damla.bridge");
  assert.equal(lastNative.payload.type, "enqueue");
  assert.equal(lastNative.payload.url, "blob:https://player.example.org/abc-123");
  assert.equal(lastNative.payload.page_url, activeTab.url);
  assert.equal(lastNative.payload.inline_manifest.kind, "m3u8");
  assert.equal(lastNative.payload.base_url, "https://cdn.example.org/live/");

  delete globalThis.chrome;
});

