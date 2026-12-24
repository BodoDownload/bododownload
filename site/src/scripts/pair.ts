// A phone lands here when it can't open the QR code's link in the app by itself.
// Browsers don't send the part after # to the server, so the code never leaves the device.
const code = location.hash;
if (code.startsWith('#BODO1~')) {
  document.querySelector<HTMLAnchorElement>('#open-app')!.href = `bododownload://pair${code}`;
  document.querySelector<HTMLElement>('#open')!.hidden = false;
  document.querySelector<HTMLElement>('#scan')!.hidden = true;
  // Keep the single-use code out of the browser history.
  history.replaceState(null, '', location.pathname);
}
