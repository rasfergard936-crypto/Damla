/**
 * Damla MV3 eklentisi medya sınıflandırma, DRM tespiti, reklam/kısa parça eleme
 * ve ana video sıralama yardımcıları (saf ES modülü).
 */

export const DIRECT_PLATFORM_DOMAINS = Object.freeze([
  { domain: "youtube.com", label: "YouTube" },
  { domain: "youtu.be", label: "YouTube" },
  { domain: "instagram.com", label: "Instagram" },
  { domain: "tiktok.com", label: "TikTok" },
  { domain: "x.com", label: "X" },
  { domain: "twitter.com", label: "X" },
  { domain: "vimeo.com", label: "Vimeo" },
  { domain: "twitch.tv", label: "Twitch" },
  { domain: "dailymotion.com", label: "Dailymotion" },
]);

const AD_HOST_SUFFIXES = [
  "doubleclick.net",
  "googlesyndication.com",
  "googleadservices.com",
  "imasdk.googleapis.com",
  "adservice.google.com",
  "2mdn.net",
  "adnxs.com",
  "taboola.com",
  "outbrain.com",
  "spotxchange.com",
  "spotx.tv",
  "springserve.com",
  "pubmatic.com",
  "rubiconproject.com",
  "openx.net",
  "criteo.com",
  "amazon-adsystem.com",
  "moatads.com",
  "scorecardresearch.com",
  "adsrvr.org",
  "teads.tv",
  "innovid.com",
  "fwmrm.net",
  "flashtalking.com",
  "adsystem.com",
  "adsafeprotected.com",
  "yieldmo.com",
  "smartadserver.com",
];

const AD_URL_PATTERNS = [
  /(?:^|[/?&_.-])(preroll|midroll|postroll|adbreak|ad[-_]?break|ad[-_]?segment|vpaid|vast|bumper|commercial|advert)(?:$|[/?&_.-])/i,
  /\/(ads|ad|adserver|adunit|adtag|sponsor|promo[-_]?ad)\//i,
];

const MEDIA_SEGMENT_PATTERNS = [
  /\.(ts|m4s|cmfv|cmfa|vtt|srt|ttml)(?:$|[?#])/i,
  /(?:^|\/)(init|segment|seg|chunk|frag|part)[-_.]?\d*\.(mp4|m4v|webm|m4a)(?:$|[?#])/i,
  /(?:^|[/?&_.-])(storyboard|sprite|thumbnail|thumb|hover[-_]?preview|preview[-_]?clip|avatar|banner|hero[-_]?bg|background[-_]?video|loop[-_]?bg)(?:$|[/?&_.-])/i,
  /[?&](range|bytestart|byteend|sq)=/i,
];

const STATIC_ASSET_EXT_PATTERN =
  /\.(jpg|jpeg|png|webp|gif|svg|ico|css|js|mjs|json|woff2?|ttf|map)(?:$|[?#])/i;

const SEGMENT_OR_NOISE_PATTERNS = [...MEDIA_SEGMENT_PATTERNS, STATIC_ASSET_EXT_PATTERN];

const VOLATILE_QUERY_PARAMS = new Set([
  "token",
  "sig",
  "signature",
  "expires",
  "exp",
  "hdnts",
  "hdnea",
  "e",
  "t",
  "_",
  "ts",
  "timestamp",
  "cb",
  "cachebuster",
  "rnd",
  "r",
  "wmsauthsign",
  "hash",
  "key",
  "auth",
  "policy",
  "key-pair-id",
  "x-amz-signature",
  "x-amz-date",
  "x-amz-credential",
  "x-amz-security-token",
  "x-amz-expires",
  "x-amz-signedheaders",
  "x-amz-algorithm",
  "md5",
  "st",
]);

const ALLOWED_FORWARD_HEADERS = new Set([
  "referer",
  "origin",
  "user-agent",
  "cookie",
  "authorization",
  "accept-language",
]);

const BLOCKED_X_HEADERS = new Set([
  "x-client-data",
  "x-purpose",
  "x-moz",
  "x-forwarded-for",
  "x-forwarded-host",
  "x-forwarded-proto",
]);

const VALID_HEADER_TOKEN_RE = /^[A-Za-z0-9!#$%&'*+.^_`|~][A-Za-z0-9!#$%&'*+\-.^_`|~]*$/;

const MIN_DIRECT_VIDEO_BYTES = 256 * 1024;
const MIN_CLIP_DURATION_SECS = 6;
const MAX_STORED_INLINE_BYTES = 512 * 1024;

export function stripUrlFragment(rawUrl) {
  if (typeof rawUrl !== "string") {
    return "";
  }
  try {
    const parsed = new URL(rawUrl);
    parsed.hash = "";
    return parsed.href;
  } catch {
    return rawUrl.split("#")[0];
  }
}

export function isHttpUrl(rawUrl) {
  if (typeof rawUrl !== "string") {
    return false;
  }
  try {
    const parsed = new URL(rawUrl);
    return parsed.protocol === "http:" || parsed.protocol === "https:";
  } catch {
    return false;
  }
}

export function isDirectPlatformUrl(rawUrl) {
  if (!isHttpUrl(rawUrl)) {
    return { isDirect: false, domain: null, label: null };
  }
  try {
    const host = new URL(rawUrl).hostname.toLowerCase();
    for (const entry of DIRECT_PLATFORM_DOMAINS) {
      if (host === entry.domain || host.endsWith(`.${entry.domain}`)) {
        return { isDirect: true, domain: entry.domain, label: entry.label };
      }
    }
  } catch {
    return { isDirect: false, domain: null, label: null };
  }
  return { isDirect: false, domain: null, label: null };
}

export function cleanPageTitle(rawTitle, rawUrl) {
  let title = typeof rawTitle === "string" ? rawTitle.trim() : "";
  title = title.replace(/^\(\d+\)\s+/, "");
  title = title.replace(
    /\s*[-–|·]\s*(YouTube|Vimeo|Twitch|Dailymotion|TikTok|Instagram|X|Twitter)\s*$/i,
    "",
  );
  title = title.replace(/\s+/g, " ").trim();

  if (title.length > 0) {
    return title.length > 140 ? `${title.slice(0, 137)}...` : title;
  }

  if (isHttpUrl(rawUrl)) {
    try {
      return new URL(rawUrl).hostname.replace(/^www\./, "");
    } catch {
      return "Video";
    }
  }
  return "Video";
}

export function isAdOrTrackerUrl(rawUrl) {
  if (typeof rawUrl !== "string" || rawUrl.length === 0) {
    return false;
  }
  try {
    const parsed = new URL(rawUrl);
    const host = parsed.hostname.toLowerCase();
    for (const suffix of AD_HOST_SUFFIXES) {
      if (host === suffix || host.endsWith(`.${suffix}`)) {
        return true;
      }
    }
    const pathAndQuery = `${parsed.pathname}${parsed.search}`;
    for (const pattern of AD_URL_PATTERNS) {
      if (pattern.test(pathAndQuery)) {
        return true;
      }
    }
  } catch {
    return false;
  }
  return false;
}

export function isMediaSegmentOrPreviewUrl(rawUrl) {
  if (typeof rawUrl !== "string" || rawUrl.length === 0) {
    return true;
  }
  for (const pattern of MEDIA_SEGMENT_PATTERNS) {
    if (pattern.test(rawUrl)) {
      return true;
    }
  }
  return false;
}

export function isSegmentOrNoiseUrl(rawUrl) {
  if (typeof rawUrl !== "string" || rawUrl.length === 0) {
    return true;
  }
  for (const pattern of SEGMENT_OR_NOISE_PATTERNS) {
    if (pattern.test(rawUrl)) {
      return true;
    }
  }
  return false;
}

export function classifyMediaCandidate({
  url,
  contentType = "",
  contentLength = null,
  contentRange = "",
}) {
  if (typeof url !== "string" || (!isHttpUrl(url) && !url.startsWith("blob:"))) {
    return null;
  }
  if (isAdOrTrackerUrl(url) || isMediaSegmentOrPreviewUrl(url)) {
    return null;
  }

  const mime = String(contentType || "")
    .split(";")[0]
    .trim()
    .toLowerCase();

  let pathname = "";
  try {
    pathname = new URL(url).pathname.toLowerCase();
  } catch {
    pathname = url.toLowerCase();
  }

  const isManifestMime =
    mime === "application/vnd.apple.mpegurl" ||
    mime === "application/x-mpegurl" ||
    mime === "audio/mpegurl" ||
    mime === "audio/x-mpegurl";
  const isDashMime = mime === "application/dash+xml";
  const isDirectMime =
    mime === "video/mp4" ||
    mime === "video/webm" ||
    mime === "video/quicktime" ||
    mime === "video/x-m4v" ||
    mime === "video/ogg";

  // Gizli uzantılı (.png/.jpg/.js) ancak gerçek medya/manifest MIME'li yanıtlar kabul edilir;
  // aksi halde statik varlık uzantıları elenir.
  if (!isManifestMime && !isDashMime && !isDirectMime && STATIC_ASSET_EXT_PATTERN.test(url)) {
    return null;
  }

  if (isManifestMime || /\.m3u8?$/i.test(pathname)) {
    const looksMaster =
      /(?:^|\/)(master|playlist|index|manifest)[^/]*\.m3u8?$/i.test(pathname) &&
      !/(chunklist|media_|audio|sub|subtitle|caption)/i.test(pathname);
    return {
      kind: "m3u8",
      isMasterHint: looksMaster,
      mimeType: mime || "application/vnd.apple.mpegurl",
    };
  }

  if (isDashMime || /\.mpd$/i.test(pathname) || /\.isml?\/manifest$/i.test(pathname)) {
    return {
      kind: "mpd",
      isMasterHint: true,
      mimeType: mime || "application/dash+xml",
    };
  }

  const isDirectExt = /\.(mp4|webm|m4v|mov|ogv)$/i.test(pathname);

  if (isDirectMime || isDirectExt) {
    const parsedTotal = parseContentRangeTotal(contentRange);
    const effectiveLength = parsedTotal ?? parsePositiveInt(contentLength);
    if (effectiveLength !== null && effectiveLength < MIN_DIRECT_VIDEO_BYTES) {
      return null;
    }
    return {
      kind: "direct",
      isMasterHint: false,
      mimeType: mime || "video/mp4",
      contentLength: effectiveLength,
    };
  }

  return null;
}

function parsePositiveInt(value) {
  if (typeof value === "number" && Number.isFinite(value) && value > 0) {
    return Math.floor(value);
  }
  if (typeof value === "string") {
    const n = Number.parseInt(value.trim(), 10);
    if (Number.isFinite(n) && n > 0) {
      return n;
    }
  }
  return null;
}

function parseContentRangeTotal(headerValue) {
  if (typeof headerValue !== "string") {
    return null;
  }
  const match = /\/\s*(\d+)\s*$/.exec(headerValue);
  return match ? parsePositiveInt(match[1]) : null;
}

export function parseIso8601Duration(raw) {
  if (typeof raw !== "string") {
    return null;
  }
  const match = /^PT(?:(\d+(?:\.\d+)?)H)?(?:(\d+(?:\.\d+)?)M)?(?:(\d+(?:\.\d+)?)S)?$/i.exec(
    raw.trim(),
  );
  if (!match) {
    return null;
  }
  const hours = match[1] ? Number.parseFloat(match[1]) : 0;
  const mins = match[2] ? Number.parseFloat(match[2]) : 0;
  const secs = match[3] ? Number.parseFloat(match[3]) : 0;
  const total = hours * 3600 + mins * 60 + secs;
  return Number.isFinite(total) && total > 0 ? total : null;
}

export function parseManifestMetadata(text, kindHint = null) {
  if (typeof text !== "string" || text.trim().length === 0) {
    return null;
  }
  const trimmed = text.trim();
  const isM3u8 = kindHint === "m3u8" || trimmed.startsWith("#EXTM3U");
  const isMpd = kindHint === "mpd" || /<MPD[\s>]/i.test(trimmed);

  if (isM3u8) {
    const isMaster = /#EXT-X-STREAM-INF:/i.test(trimmed);
    let maxHeight = 0;
    const resRegex = /RESOLUTION=\s*(\d+)\s*x\s*(\d+)/gi;
    let m;
    while ((m = resRegex.exec(trimmed)) !== null) {
      const h = Number.parseInt(m[2], 10);
      if (Number.isFinite(h) && h > maxHeight) {
        maxHeight = h;
      }
    }

    let durationSecs = 0;
    if (!isMaster) {
      const extinfRegex = /#EXTINF:\s*(\d+(?:\.\d+)?)/gi;
      while ((m = extinfRegex.exec(trimmed)) !== null) {
        const d = Number.parseFloat(m[1]);
        if (Number.isFinite(d) && d > 0) {
          durationSecs += d;
        }
      }
    }

    const hasEndlist = /#EXT-X-ENDLIST/i.test(trimmed);
    const isLive = !isMaster && durationSecs > 0 && !hasEndlist;

    const drm = detectM3u8Drm(trimmed);
    const isAudioOnly =
      !isMaster &&
      /#EXT-X-MEDIA:[^\n]*TYPE=AUDIO/i.test(trimmed) &&
      !/#EXT-X-STREAM-INF:/i.test(trimmed);

    return {
      kind: "m3u8",
      isMaster,
      resolutionHeight: maxHeight > 0 ? maxHeight : null,
      durationSecs: durationSecs > 0 ? Math.round(durationSecs) : null,
      isLive,
      drm,
      isAudioOnly,
    };
  }

  if (isMpd) {
    let maxHeight = 0;
    const heightRegex = /\bheight\s*=\s*["'](\d+)["']/gi;
    let m;
    while ((m = heightRegex.exec(trimmed)) !== null) {
      const h = Number.parseInt(m[1], 10);
      if (Number.isFinite(h) && h > maxHeight) {
        maxHeight = h;
      }
    }

    const durMatch = /mediaPresentationDuration\s*=\s*["']([^"']+)["']/i.exec(trimmed);
    const durationSecs = durMatch ? parseIso8601Duration(durMatch[1]) : null;
    const isLive = /\btype\s*=\s*["']dynamic["']/i.test(trimmed);
    const drm = detectMpdDrm(trimmed);

    return {
      kind: "mpd",
      isMaster: true,
      resolutionHeight: maxHeight > 0 ? maxHeight : null,
      durationSecs: durationSecs !== null ? Math.round(durationSecs) : null,
      isLive,
      drm,
      isAudioOnly: false,
    };
  }

  return null;
}

function detectM3u8Drm(text) {
  const keyLines = text.match(/#EXT-X-(?:SESSION-)?KEY:[^\r\n]*/gi);
  if (!keyLines || keyLines.length === 0) {
    return false;
  }
  for (const line of keyLines) {
    if (/METHOD=SAMPLE-AES(?:-CTR|-CENC)?/i.test(line)) {
      return true;
    }
    if (
      /edef8ba9-79d6-4ace-a3c8-27dcd51d21ed|9a04f079-9840-4286-ab92-e65be0885f95|com\.apple\.streamingkeydelivery|com\.widevine|com\.microsoft\.playready/i.test(
        line,
      )
    ) {
      return true;
    }
  }
  return false;
}

function detectMpdDrm(text) {
  if (!/<ContentProtection\b/i.test(text)) {
    return false;
  }
  return /edef8ba9-79d6-4ace-a3c8-27dcd51d21ed|9a04f079-9840-4286-ab92-e65be0885f95|cenc:pssh|mspr:pro|cenc:default_KID|urn:mpeg:dash:mp4protection:2011/i.test(
    text,
  );
}

export function fnv1aHash(input) {
  let hash = 0x811c9dc5;
  const str = String(input || "");
  for (let i = 0; i < str.length; i += 1) {
    hash ^= str.charCodeAt(i);
    hash = Math.imul(hash, 0x01000193);
  }
  return (hash >>> 0).toString(16).padStart(8, "0");
}

export function canonicalStreamKey(rawUrl, inlineManifest = null) {
  if (typeof rawUrl === "string" && rawUrl.startsWith("blob:")) {
    if (inlineManifest && typeof inlineManifest.content === "string") {
      const base = inlineManifest.base_url || "";
      return `blob:${inlineManifest.kind || "m3u8"}:${base}:${fnv1aHash(inlineManifest.content)}`;
    }
    return rawUrl;
  }
  try {
    const parsed = new URL(rawUrl);
    const kept = [];
    for (const [k, v] of parsed.searchParams.entries()) {
      if (!VOLATILE_QUERY_PARAMS.has(k.toLowerCase())) {
        kept.push([k, v]);
      }
    }
    kept.sort((a, b) => a[0].localeCompare(b[0]) || a[1].localeCompare(b[1]));
    const query = kept.map(([k, v]) => `${k}=${v}`).join("&");
    return `${parsed.origin}${parsed.pathname}${query ? `?${query}` : ""}`;
  } catch {
    return String(rawUrl || "");
  }
}

function isAllowedCustomXHeader(lower) {
  if (!lower.startsWith("x-") || lower.length <= 2) {
    return false;
  }
  if (
    BLOCKED_X_HEADERS.has(lower) ||
    lower.startsWith("x-chrome-") ||
    lower.startsWith("x-devtools-")
  ) {
    return false;
  }
  return true;
}

export function sanitizeForwardHeaders(rawHeaders) {
  if (!rawHeaders) {
    return [];
  }
  const entries = Array.isArray(rawHeaders)
    ? rawHeaders.map((item) =>
        Array.isArray(item)
          ? [item[0], item[1]]
          : item && typeof item === "object"
            ? [item.name, item.value]
            : ["", ""],
      )
    : Object.entries(rawHeaders);

  const dedup = new Map();
  for (const [rawName, rawValue] of entries) {
    if (typeof rawName !== "string" || typeof rawValue !== "string") {
      continue;
    }
    const name = rawName.trim();
    const lower = name.toLowerCase();
    if (!ALLOWED_FORWARD_HEADERS.has(lower) && !isAllowedCustomXHeader(lower)) {
      continue;
    }
    if (!VALID_HEADER_TOKEN_RE.test(name)) {
      continue;
    }
    const cleanValue = rawValue.replace(/[\x00-\x08\x0a-\x1f\x7f]+/g, " ").trim();
    if (!cleanValue) {
      continue;
    }
    dedup.set(lower, [name, cleanValue]);
  }
  return Array.from(dedup.values());
}

/**
 * Gerçek `webRequest` başlıklarını (`authoritative`) sentetik yedek başlıkların ezmesini engeller;
 * anahtar adına (küçük harf) göre güvenli birleştirme yapar.
 */
export function mergeStreamHeaders(
  prevHeaders,
  incomingHeaders,
  { prevAuthoritative = false, incomingAuthoritative = false } = {},
) {
  const prevClean = sanitizeForwardHeaders(prevHeaders);
  const incomingClean = sanitizeForwardHeaders(incomingHeaders);

  if (prevClean.length === 0) {
    return {
      headers: incomingClean,
      headersAuthoritative: incomingClean.length > 0 && Boolean(incomingAuthoritative),
    };
  }
  if (incomingClean.length === 0) {
    return {
      headers: prevClean,
      headersAuthoritative: Boolean(prevAuthoritative),
    };
  }

  const merged = new Map();
  if (prevAuthoritative && !incomingAuthoritative) {
    // Önce gerçek yakalanan başlıkları koy; sentetik yedek yalnızca eksik alanları doldursun.
    for (const [name, value] of prevClean) {
      merged.set(name.toLowerCase(), [name, value]);
    }
    for (const [name, value] of incomingClean) {
      const key = name.toLowerCase();
      if (!merged.has(key)) {
        merged.set(key, [name, value]);
      }
    }
    return { headers: Array.from(merged.values()), headersAuthoritative: true };
  }

  for (const [name, value] of prevClean) {
    merged.set(name.toLowerCase(), [name, value]);
  }
  for (const [name, value] of incomingClean) {
    merged.set(name.toLowerCase(), [name, value]);
  }
  return {
    headers: Array.from(merged.values()),
    headersAuthoritative: Boolean(prevAuthoritative || incomingAuthoritative),
  };
}

export function formatResolutionLabel(height) {
  const h = parsePositiveInt(height);
  if (!h) {
    return null;
  }
  if (h >= 2160) return "4K";
  if (h >= 1440) return "1440p";
  if (h >= 1080) return "1080p";
  if (h >= 720) return "720p";
  if (h >= 480) return "480p";
  if (h >= 360) return "360p";
  return `${h}p`;
}

export function inferResolutionFromUrl(rawUrl) {
  if (typeof rawUrl !== "string") {
    return null;
  }
  const match = /(?:^|[/_\-.?&])(2160|1440|1080|720|540|480|360)p?(?:$|[/_\-.?&])/i.exec(rawUrl);
  if (match) {
    return Number.parseInt(match[1], 10);
  }
  return null;
}

export function trimInlineManifestForStorage(inlineManifest) {
  if (!inlineManifest || typeof inlineManifest.content !== "string") {
    return null;
  }
  if (inlineManifest.content.length > MAX_STORED_INLINE_BYTES) {
    return null;
  }
  return {
    content: inlineManifest.content,
    kind: inlineManifest.kind === "mpd" ? "mpd" : "m3u8",
    base_url: isHttpUrl(inlineManifest.base_url) ? inlineManifest.base_url : null,
  };
}

function getOriginDir(rawUrl) {
  try {
    const parsed = new URL(rawUrl);
    const slash = parsed.pathname.lastIndexOf("/");
    const dir = slash >= 0 ? parsed.pathname.slice(0, slash + 1) : "/";
    return `${parsed.origin}${dir}`;
  } catch {
    return null;
  }
}

function isVariantChildOfMaster(candidate, masters) {
  if (candidate.isMaster || candidate.kind !== "m3u8" || !isHttpUrl(candidate.url)) {
    return false;
  }
  const candDir = getOriginDir(candidate.url);
  if (!candDir) {
    return false;
  }
  for (const master of masters) {
    if (!isHttpUrl(master.url)) {
      continue;
    }
    const masterDir = getOriginDir(master.url);
    if (masterDir && candDir.startsWith(masterDir)) {
      return true;
    }
  }
  return false;
}

function scoreStream(item) {
  let score = 0;
  if (item.kind === "m3u8" || item.kind === "mpd") {
    if (item.isMaster) {
      score += 400;
    } else if (item.inlineManifest) {
      score += 320;
    } else {
      score += 220;
    }
  } else if (item.kind === "direct") {
    score += 140;
    if (item.contentLength && item.contentLength > 0) {
      score += Math.min(60, Math.floor(item.contentLength / (1024 * 1024)));
    }
  }

  const height = item.resolutionHeight || inferResolutionFromUrl(item.url) || 0;
  if (height > 0) {
    score += Math.min(216, Math.floor(height / 10));
  }

  if (item.headers && item.headers.length > 0) {
    score += 10;
  }

  if (item.durationSecs && item.durationSecs >= 30) {
    score += 20;
  }

  return score;
}

export function filterAndRankStreams(rawStreams, videoHint = null) {
  if (!Array.isArray(rawStreams) || rawStreams.length === 0) {
    return { primary: null, others: [], drmBlockedCount: 0 };
  }

  let drmBlockedCount = 0;
  const deduped = new Map();

  for (const raw of rawStreams) {
    if (!raw || typeof raw.url !== "string") {
      continue;
    }
    if (raw.drm) {
      drmBlockedCount += 1;
      continue;
    }
    if (isAdOrTrackerUrl(raw.url)) {
      continue;
    }
    const bodyVerified = Boolean(raw.manifestParsed || raw.inlineManifest);
    if (!bodyVerified && isSegmentOrNoiseUrl(raw.url)) {
      continue;
    }
    if (raw.isAudioOnly) {
      continue;
    }
    if (
      !raw.isLive &&
      typeof raw.durationSecs === "number" &&
      raw.durationSecs > 0 &&
      raw.durationSecs < MIN_CLIP_DURATION_SECS
    ) {
      continue;
    }
    if (
      raw.kind === "direct" &&
      typeof raw.contentLength === "number" &&
      raw.contentLength > 0 &&
      raw.contentLength < MIN_DIRECT_VIDEO_BYTES
    ) {
      continue;
    }
    if (raw.url.startsWith("blob:") && !raw.inlineManifest) {
      continue;
    }

    const key = raw.canonicalKey || canonicalStreamKey(raw.url, raw.inlineManifest);
    const prev = deduped.get(key);
    if (!prev) {
      deduped.set(key, { ...raw, canonicalKey: key });
    } else {
      const mergedHdr = mergeStreamHeaders(prev.headers, raw.headers, {
        prevAuthoritative: Boolean(prev.headersAuthoritative),
        incomingAuthoritative: Boolean(raw.headersAuthoritative),
      });
      const resolvedIsMaster = raw.manifestParsed
        ? Boolean(raw.isMaster)
        : prev.manifestParsed
          ? Boolean(prev.isMaster)
          : Boolean(prev.isMaster || raw.isMaster);
      const merged = {
        ...prev,
        ...raw,
        canonicalKey: key,
        manifestParsed: Boolean(prev.manifestParsed || raw.manifestParsed),
        isMaster: resolvedIsMaster,
        resolutionHeight: Math.max(prev.resolutionHeight || 0, raw.resolutionHeight || 0) || null,
        durationSecs: raw.durationSecs ?? prev.durationSecs ?? null,
        contentLength: Math.max(prev.contentLength || 0, raw.contentLength || 0) || null,
        headers: mergedHdr.headers,
        headersAuthoritative: mergedHdr.headersAuthoritative,
        inlineManifest: raw.inlineManifest || prev.inlineManifest || null,
        baseUrl: raw.baseUrl || prev.baseUrl || null,
        detectedAt: Math.max(prev.detectedAt || 0, raw.detectedAt || 0),
      };
      deduped.set(key, merged);
    }
  }

  let items = Array.from(deduped.values());
  const masters = items.filter((item) => item.isMaster && (item.kind === "m3u8" || item.kind === "mpd"));
  if (masters.length > 0) {
    items = items.filter((item) => !isVariantChildOfMaster(item, masters));
  }

  items.sort((a, b) => {
    const diff = scoreStream(b) - scoreStream(a);
    if (diff !== 0) {
      return diff;
    }
    return (b.detectedAt || 0) - (a.detectedAt || 0);
  });

  const hintHeight =
    videoHint && typeof videoHint.height === "number" && videoHint.height >= 144
      ? videoHint.height
      : null;

  const enriched = items.map((item, idx) => {
    const height =
      item.resolutionHeight ||
      inferResolutionFromUrl(item.url) ||
      (idx === 0 ? hintHeight : null);
    return {
      ...item,
      resolutionHeight: height,
      resolutionLabel: formatResolutionLabel(height),
    };
  });

  return {
    primary: enriched[0] || null,
    others: enriched.slice(1),
    drmBlockedCount,
  };
}
