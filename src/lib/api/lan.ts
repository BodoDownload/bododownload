import { invoke } from '@tauri-apps/api/core';
import { native, type DownloadState } from '$lib/api/downloads';

// Either device can receive a link and download the file into its own storage.

export type PairingInvite = { address: string; certificate: string; token: string };
export type Device = { id: string; localPeerId?: string | null; deviceName: string; address: string };
export function mobileDevice(name: string): boolean {
  return /^(iOS device|Android phone|iPhone|iPad)$/.test(name);
}

export function deviceLabel(device: Device, devices: Device[]): string {
  return devices.some(other => other.id !== device.id && other.deviceName === device.deviceName)
    ? `${device.deviceName} · ${device.address.split(':')[0]}` : device.deviceName;
}

export type Peer = { peerId: string; deviceName: string; allowCopy: boolean };
export type Space = { deviceName: string; freeBytes: number; availableBytes: number; reserveBytes: number };
export type ReceiveStatus = {
  enabled: boolean; running: boolean; address: string | null; destination: string | null;
  deviceName: string; error: string | null;
};
export type RemoteDownload = {
  id: string; fileName: string; state: DownloadState; bytesWritten: number; totalBytes: number | null;
  speedBps: number; connections: number; error: string | null;
};
export type LanError = { code: string; message: string; requiredBytes?: number; availableBytes?: number };

/** A download this device handed to another one. Kept here so the list survives a restart. */
export type Sent = { deviceId: string; deviceName: string; requestId: string; downloadId: string; fileName: string; last?: RemoteDownload; gone?: boolean };

export const INVITE_SECONDS = 120;
const PREFIX = 'BODO1';

/** One line that fits a QR code and a clipboard: BODO1 address token certificate. */
export function encodeInvite(invite: PairingInvite): string {
  return [PREFIX, invite.address, invite.token, invite.certificate].join(' ');
}

export function parseInvite(text: string): PairingInvite | undefined {
  const match = /^BODO1\s+(\d{1,3}(?:\.\d{1,3}){3}:\d{1,5})\s+([A-Za-z0-9_-]{20,})\s+([A-Za-z0-9+/=\s]{40,})$/.exec(text.trim());
  if (!match) return;
  const [, address = '', token = '', certificate = ''] = match;
  return { address, token, certificate: certificate.replace(/\s+/g, '') };
}

export function lanError(error: unknown): LanError {
  if (error && typeof error === 'object' && 'message' in error) {
    const value = error as LanError;
    return { code: value.code ?? 'unavailable', message: String(value.message), requiredBytes: value.requiredBytes, availableBytes: value.availableBytes };
  }
  return { code: 'unavailable', message: String(error) };
}

// Browser preview includes a phone as a download destination.
let previewReceive: ReceiveStatus = { enabled: true, running: true, address: '192.168.1.24:47631', destination: null, deviceName: 'Studio Mac', error: null };
let previewPeers: Peer[] = [{ peerId: 'p1', deviceName: 'Android phone', allowCopy: false }];
let previewDevices: Device[] = [
  { id: 'd1', deviceName: 'Studio Mac', address: '192.168.1.24:47631' },
  { id: 'd2', localPeerId: 'p1', deviceName: 'Android phone', address: '192.168.1.28:47631' },
];
const previewRemote = new Map<string, { started: number; fileName: string; size: number }>();

export async function deviceName(): Promise<string> {
  return native ? invoke('lan_device_name') : 'This computer';
}

export async function receiveStatus(): Promise<ReceiveStatus> {
  return native ? invoke('lan_receive_status') : { ...previewReceive };
}

export async function setReceiving(enabled: boolean, destination?: string): Promise<ReceiveStatus> {
  if (native) return invoke('lan_set_receiving', { enabled, destination });
  previewReceive = { ...previewReceive, enabled, running: enabled, destination: destination ?? previewReceive.destination };
  return { ...previewReceive };
}

export async function createInvite(allowCopy: boolean): Promise<PairingInvite> {
  if (native) return invoke('lan_create_invite', { allowCopy });
  return { address: '192.168.1.24:47631', token: crypto.randomUUID().replaceAll('-', '') + 'preview', certificate: btoa('preview certificate '.repeat(18)) };
}

export async function incomingPeers(): Promise<Peer[]> {
  return native ? invoke('lan_list_incoming_peers') : [...previewPeers];
}

export async function revokePeer(peerId: string): Promise<boolean> {
  if (native) return invoke('lan_revoke_peer', { peerId });
  previewPeers = previewPeers.filter(peer => peer.peerId !== peerId);
  return true;
}

export async function pairDevice(invite: PairingInvite, bothWays: boolean): Promise<Device> {
  if (native) return invoke('lan_pair_device', { invite, deviceName: await deviceName(), bothWays });
  const device = { id: crypto.randomUUID(), localPeerId: bothWays ? crypto.randomUUID() : null, deviceName: 'Office PC', address: invite.address };
  previewDevices = [...previewDevices, device];
  if (device.localPeerId) previewPeers = [...previewPeers, { peerId: device.localPeerId, deviceName: device.deviceName, allowCopy: false }];
  return device;
}

export async function listDevices(): Promise<Device[]> {
  return native ? invoke('lan_list_devices') : [...previewDevices];
}

export async function forgetDevice(deviceId: string): Promise<boolean> {
  if (native) return invoke('lan_forget_device', { deviceId });
  previewDevices = previewDevices.filter(device => device.id !== deviceId);
  return true;
}

export async function deviceSpace(deviceId: string): Promise<Space> {
  if (native) return invoke('lan_device_space', { deviceId });
  const device = previewDevices.find(item => item.id === deviceId);
  if (!device) throw Object.assign(new Error('The paired device is unavailable.'), { code: 'unavailable' });
  const availableBytes = mobileDevice(device.deviceName) ? 63e9 : 410e9;
  return { deviceName: device.deviceName, freeBytes: availableBytes + 2 * 1024 ** 3, availableBytes, reserveBytes: 2 * 1024 ** 3 };
}

export async function probeOnDevice(deviceId: string, url: string): Promise<number | null> {
  if (native) return invoke('lan_probe_download_size', { deviceId, url });
  return 1_800_000_000;
}

export async function sendToDevice(deviceId: string, request: { requestId: string; url: string; fileName?: string; sizeBytes: number }): Promise<RemoteDownload> {
  if (native) return invoke('lan_send_download', { deviceId, request });
  const id = crypto.randomUUID();
  const fileName = request.fileName ?? decodeURIComponent(new URL(request.url).pathname.split('/').pop() || 'download');
  previewRemote.set(id, { started: Date.now(), fileName, size: request.sizeBytes });
  return remoteDownload(deviceId, id);
}

export async function remoteDownload(deviceId: string, downloadId: string): Promise<RemoteDownload> {
  if (native) return invoke('lan_remote_download', { deviceId, downloadId });
  const item = previewRemote.get(downloadId) ?? { started: Date.now() - 60_000, fileName: 'ubuntu-24.04-desktop-amd64.iso', size: 6_100_000_000 };
  const done = Math.min(item.size, (Date.now() - item.started) * 48_000);
  return {
    id: downloadId, fileName: item.fileName, state: done >= item.size ? 'completed' : 'downloading', bytesWritten: done,
    totalBytes: item.size, speedBps: done >= item.size ? 0 : 48_000_000, connections: 8, error: null,
  };
}

const SENT_KEY = 'bodo.sent';

function isSent(value: unknown): value is Sent {
  if (!value || typeof value !== 'object') return false;
  const entry = value as Record<string, unknown>;
  return ['deviceId', 'deviceName', 'requestId', 'downloadId', 'fileName']
    .every(key => typeof entry[key] === 'string');
}

export function loadSent(): Sent[] {
  try {
    const value: unknown = JSON.parse(localStorage.getItem(SENT_KEY) ?? '[]');
    if (Array.isArray(value)) return value.filter(isSent);
  } catch {
    // A broken entry only loses the list of sent downloads, never the downloads.
  }
  return native ? [] : [{ deviceId: 'd1', deviceName: 'Studio Mac', requestId: 'r1', downloadId: 'preview-sent', fileName: 'ubuntu-24.04-desktop-amd64.iso' }];
}

export function saveSent(items: Sent[]) {
  localStorage.setItem(SENT_KEY, JSON.stringify(items.map(({ last, ...item }) => ({ ...item, last }))));
}
