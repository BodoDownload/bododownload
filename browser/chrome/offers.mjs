const utf8 = new TextEncoder();

function publicLink(value) {
  if (typeof value !== 'string' || utf8.encode(value).length > 16 * 1024 || /\p{Cc}/u.test(value)) return false;
  try {
    const url = new URL(value);
    return (url.protocol === 'https:' || url.protocol === 'http:') && !url.username && !url.password;
  } catch {
    return false;
  }
}

// Only Chrome downloads and explicit menu clicks reach this module. Avoid
// guessing from a page URL, a query parameter or a browser's playback traffic.
const mediaTypes = new Map([
  ['video/mp4', 'mp4'], ['video/webm', 'webm'], ['video/quicktime', 'mov'],
  ['video/x-matroska', 'mkv'], ['video/x-msvideo', 'avi'], ['video/x-m4v', 'm4v'],
  ['audio/mpeg', 'mp3'], ['audio/mp4', 'm4a'], ['audio/x-m4a', 'm4a'],
  ['audio/aac', 'aac'], ['audio/ogg', 'ogg'], ['audio/opus', 'opus'],
  ['audio/flac', 'flac'], ['audio/wav', 'wav'], ['audio/x-wav', 'wav'],
  ['image/jpeg', 'jpg'], ['image/png', 'png'], ['image/gif', 'gif'],
  ['image/webp', 'webp'], ['image/avif', 'avif'], ['image/heic', 'heic'],
]);
const mediaExtensions = new Set([...mediaTypes.values(), 'jpeg', 'wmv', 'flv', 'aiff', 'heif', 'tiff', 'tif', 'bmp']);
const streamTypes = new Set([
  'application/vnd.apple.mpegurl', 'application/x-mpegurl', 'application/dash+xml',
  'audio/mpegurl', 'audio/x-mpegurl', 'video/iso.segment', 'audio/iso.segment',
]);

function mimeType(item) {
  return item.mime?.split(';', 1)[0].trim().toLowerCase();
}

function basename(url) {
  try {
    return decodeURIComponent(new URL(url).pathname.split('/').at(-1));
  } catch {
    return '';
  }
}

function streamPart(url) {
  return /\.(?:m3u8|mpd|m4s|cmfa|cmfv|ism|isml|f4m)$/i.test(basename(url));
}

export function eligible(item, paused) {
  return item?.state === 'in_progress' && item.paused === paused && item.danger === 'safe'
    && !item.incognito && !item.byExtensionId && !item.error
    && publicLink(item.url) && !streamPart(item.url)
    && (!item.finalUrl || (publicLink(item.finalUrl) && !streamPart(item.finalUrl)))
    && !streamTypes.has(mimeType(item));
}

function safeName(name) {
  return name && utf8.encode(name).length <= 220
    && !/[. ]$|\p{Cc}|[\\/<>:"|?*\u202a-\u202e\u2066-\u2069]/u.test(name)
    && !/^\.bododownload-|\.crdownload$/i.test(name)
    && !/^(?:CON|PRN|AUX|NUL|CONIN\$|CONOUT\$|(?:COM|LPT)[1-9¹²³])\s*(?:\.|$)/i.test(name);
}

function mediaName(url) {
  const name = basename(url);
  const dot = name.lastIndexOf('.');
  if (dot > 0 && mediaExtensions.has(name.slice(dot + 1).toLowerCase()) && safeName(name)) return name;
}

function suggestedName(item) {
  const name = item.filename?.split(/[\\/]/).at(-1);
  if (name && !safeName(name)) return;
  // A name Chrome already chose takes precedence over the MIME hint.
  if (name?.includes('.')) return name;
  const mime = mimeType(item);
  const extension = mediaTypes.get(mime);
  if (extension) {
    const path = mediaName(item.finalUrl || item.url);
    if (!name && path && path.toLowerCase().endsWith('.' + extension)) return path;
    const suggested = (name || 'download') + '.' + extension;
    if (safeName(suggested)) return suggested;
  }
  if (!name && (!mime || mime === 'application/octet-stream')) {
    return mediaName(item.finalUrl || item.url) || mediaName(item.url);
  }
  return name || undefined;
}

// Only fields the native host needs may cross the port. Keep Chrome's path,
// redirect history, browsing context and the rest of DownloadItem in Chrome.
export function capturedFile(item) {
  return {
    url: item.url,
    captured: true,
    fileName: suggestedName(item),
    totalBytes: item.totalBytes,
  };
}

export function menuFile(info) {
  // A linked thumbnail should still download its link, not the thumbnail.
  const media = !info.linkUrl && ['audio', 'video', 'image'].includes(info.mediaType);
  const target = media ? info.srcUrl : info.linkUrl;
  if (!publicLink(target) || (media && streamPart(target))) return;
  const url = new URL(target);
  url.hash = '';
  return { url: url.href, fileName: mediaName(url) };
}
