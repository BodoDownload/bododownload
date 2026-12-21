// Chromium native messaging. Keep this contract in step with the Rust host
// using test/native-messages.json. One port carries one request and one reply.
const HOST = 'com.bybodo.bododownload';
// Generous: on Windows the first start of the connector can take seconds (antivirus scans).
const PROBE_TIMEOUT = 10_000;
const terminalStatuses = new Set(['accepted', 'declined', 'unavailable', 'cancelled']);

export async function probeHost(chrome, signal) {
  return (await requestNative(chrome, { action: 'probe' }, PROBE_TIMEOUT, signal)) === 'ready';
}

export function offerHost(chrome, { url, captured, fileName, totalBytes }, signal) {
  // A missing untilDecided asks the host to honor older extensions' deadlines.
  const message = { action: 'offer', url };
  if (captured) message.captured = true;
  message.untilDecided = true;
  if (fileName) message.fileName = fileName;
  if (Number.isSafeInteger(totalBytes) && totalBytes > 0) message.totalBytes = totalBytes;
  return requestNative(chrome, message, undefined, signal);
}

function requestNative(chrome, message, timeout, signal) {
  return new Promise(resolve => {
    if (signal?.aborted) {
      resolve('unavailable');
      return;
    }
    let port;
    let done = false;
    // Offers wait for the person, however long that takes. Only a probe has a timeout.
    const timer = timeout === undefined ? undefined : setTimeout(() => finish('unavailable'), timeout);

    function finish(status) {
      if (done) return;
      done = true;
      clearTimeout(timer);
      signal?.removeEventListener('abort', abort);
      try { port?.disconnect(); } catch { /* Chrome may have already disconnected the port. */ }
      resolve(status);
    }

    function abort() {
      finish('unavailable');
    }

    try {
      port = chrome.runtime.connectNative(HOST);
      port.onDisconnect.addListener(() => {
        // Read Chrome's asynchronous native-messaging error in its event scope.
        void chrome.runtime.lastError;
        finish('unavailable');
      });
      port.onMessage.addListener(reply => {
        const status = reply?.status;
        const valid = message.action === 'probe' ? status === 'ready' : terminalStatuses.has(status);
        finish(valid ? status : 'unavailable');
      });
      signal?.addEventListener('abort', abort, { once: true });
      port.postMessage(message);
    } catch {
      finish('unavailable');
    }
  });
}
