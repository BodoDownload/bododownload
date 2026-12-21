# Paired-device downloads

A phone, tablet or computer can start a download on any other paired device on the same local network. The destination fetches the link directly and saves the file in its own storage. Keep BodoDownload open on the receiving phone or tablet. Mobile operating systems can suspend the app in the background.

## Pair your devices

1. Open **Settings › Devices › Pair a device** on both devices. On either device, select **Show my code** to turn on receiving.
2. On the other device, enable **Pair both ways** before scanning or pasting the code. Leave it off to send only to the device showing the code. To upgrade an existing one-way pairing, show a fresh code on the original receiver and scan or paste it again on the original sender with **Pair both ways** enabled.
3. Open **New download** on the sending device, enter a direct file link, and pick the destination under **Download on**. The destination must be able to reach the link and determine the file size. Track progress under **On your other devices**.
4. Turn off **Accept from paired devices** to pause receiving without affecting outgoing downloads. Remove a pairing to forget its destination and revoke its linked access, even while receiving is off.

Phones can scan a QR code with camera permission. All devices can paste a code. Allow local network access when prompted. Receiving is off initially. The app remembers this choice at launch. On a computer, received downloads are sorted by file type under `Downloads/BodoDownload`. Choose a different receiving folder to save directly there. Selecting the default folder again restores sorting. On iOS and Android files go into BodoDownload storage.

## Connection and permissions

The receiver listens on the device’s local IPv4 address at port 47631. The default free space reserve is 2 GiB. While receiving is enabled, BodoDownload checks for a changed local address every 15 seconds. If a saved destination stops responding while checking devices, sending or tracking a download, the app tries to find that same paired receiver via a local IPv4 broadcast on UDP port 47631. There is no cloud relay. Networks and operating systems that block broadcasts may require scanning a new code.

Discovery messages carry a random challenge authenticated with a key derived from the pairing token. The receiver answers only current pairings. The sender checks the response, then verifies the exact pinned certificate, its original IP name and the saved credential over HTTPS before persisting an address change. The certificate stays with the receiver when its IP changes. An older build that already replaced its certificate requires a fresh pairing.

`lan_create_invite` creates a single-use, two-minute code in the form `BODO1 <address> <token> <certificate>`. When the certificate was issued on a different IP, the address field also includes its original IP after `@`. The sender pins the receiver’s certificate and saves the paired device locally. With **Pair both ways**, the sender also supplies a separate one-time invitation over that connection. The return connection is restricted to the pairing device's IP address. Each direction has its own permission. If the other app only supports one direction or cannot connect back, the original direction still works. File reuse requires separate permission on the device showing the code.

## Download where there’s room

1. `lan_device_space` returns both the raw free bytes and the space the receiver can accept after reservations.
2. `lan_probe_download_size` checks an HTTP(S) file link from the receiver. It reads response headers without starting a transfer. `null` means the size is unknown.
3. `lan_send_download` submits a known positive size, the URL, and an optional filename. Use a stable `requestId` when retrying the same submission. The receiver chooses the output folder, reserves capacity, and fetches the file directly.
4. `lan_remote_download` reads the resulting transfer. The sender can see its own submissions. Pairing can be revoked on the receiver with `lan_revoke_peer`.

## Continue a paused download on a paired device

Pause a local download, open **Details** and choose **Continue on…**. Select a trusted receiver. Both apps must stay open during the copy. The source keeps its paused download and sends the original link (including any access parameters), filename and saved ranges directly to the receiver over pinned HTTPS. No general permission to browse or read partial files is granted. Progress appears under **On your other devices** after import.

The receiver needs enough space for the whole file and must be able to reach the same source. Both devices honor their transfer conditions. A new receiver validates range support, the strong ETag, the resolved resource and total size. It imports only a complete, well-formed checkpoint and queues the remaining ranges in its own folder. It also verifies any supported server-provided file checksum before publication. A strong ETag identifies the remote version and does not independently verify bytes supplied by the sender. Only accept downloads from trusted devices.

When the source lacks a strong validator or its identity changed, resume on the original device or start a new download. An interrupted upload leaves the original paused. Retrying the same handoff uses the same remote request ID.

## Use a verified copy

`lan_find_local_copy` takes an expected SHA-256 and byte count. It checks up to 16 recent completed downloads of the matching size in BodoDownload’s own history. It can return the existing download’s ID for local use.

To let a peer try the same search, explicitly set `allowCopy` when making its invite. `lan_find_peer_copy` returns a single-use copy ID for a match. `lan_save_peer_copy` streams that copy to the chosen local folder and verifies size and SHA-256 before publishing. Files outside the completed-download history stay outside the search, even if they are in the Downloads folder. The receiver can revoke access without removing the files.
