# Paired-device downloads

A phone, tablet or computer can start a download on any other paired device on the same local network. The destination fetches the link directly and saves the file in its own storage. Keep BodoDownload open on the receiving phone or tablet. Mobile operating systems can suspend the app in the background.

## Pair your devices

1. Open **Settings › Devices › Pair a device** on both devices. On either device, select **Show my code** to turn on receiving.
2. On the other device, enable **Pair both ways** before scanning or pasting the code. Leave it off to send only to the device showing the code. To upgrade an existing one-way pairing, show a fresh code on the original receiver and scan or paste it again on the original sender with **Pair both ways** enabled.
3. Open **New download** on the sending device, enter a direct file link, and pick the destination under **Download on**. The destination must be able to reach the link and determine the file size. Track progress under **On your other devices**.
4. Turn off **Accept from paired devices** to pause receiving without affecting outgoing downloads. Remove a pairing to forget its destination and revoke its linked access, even while receiving is off.

Phones can scan a QR code with camera permission. All devices can paste a code. Allow local network access when prompted. Receiving is off initially. The app remembers this choice at launch. On a computer you can change the receiving folder. On iOS and Android files go into BodoDownload storage.

## Connection and permissions

The receiver listens on the device’s local IPv4 address at port 47631. The default free space reserve is 2 GiB. A changed IP address requires pairing again. There is no cloud relay or automatic discovery.

`lan_create_invite` creates a single-use, two-minute code in the form `BODO1 <address> <token> <certificate>`. The sender pins the receiver’s certificate and saves the paired device locally. With **Pair both ways**, the sender also supplies a separate one-time invitation over that connection. The return connection is restricted to the pairing device's IP address. Each direction has its own permission. If the other app only supports one direction or cannot connect back, the original direction still works. File reuse requires separate permission on the device showing the code.

## Download where there’s room

1. `lan_device_space` returns both the raw free bytes and the space the receiver can accept after reservations.
2. `lan_probe_download_size` checks an HTTP(S) file link from the receiver. It reads response headers without starting a transfer. `null` means the size is unknown.
3. `lan_send_download` submits a known positive size, the URL, and an optional filename. Use a stable `requestId` when retrying the same submission. The receiver chooses the output folder, reserves capacity, and fetches the file directly.
4. `lan_remote_download` reads the resulting transfer. The sender can see its own submissions. Pairing can be revoked on the receiver with `lan_revoke_peer`.

## Use a verified copy

`lan_find_local_copy` takes an expected SHA-256 and byte count. It checks up to 16 recent completed downloads of the matching size in BodoDownload’s own history. It can return the existing download’s ID for local use.

To let a peer try the same search, explicitly set `allowCopy` when making its invite. `lan_find_peer_copy` returns a single-use copy ID for a match. `lan_save_peer_copy` streams that copy to the chosen local folder and verifies size and SHA-256 before publishing. Files outside the completed-download history stay outside the search, even if they are in the Downloads folder. The receiver can revoke access without removing the files.
