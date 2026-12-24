# Paired-device downloads

A phone, tablet or computer can start a download on any other paired device on the same local network. The destination fetches the link directly and saves the file in its own storage. Keep BodoDownload open on the receiving phone or tablet. Mobile operating systems can suspend the app in the background.

## Pair your devices

1. On either device, open **Settings › Devices › Pair a device** and select **Show my code** to turn on receiving.
2. Point the camera of the other phone or tablet at the code and open the link. BodoDownload asks before it connects. On a computer, copy the code and paste it under **Pair a device**. Phones can also scan or paste it there. Enable **Pair both ways** before connecting, or leave it off to send only to the device showing the code. To upgrade an existing one-way pairing, show a fresh code on either device and scan or paste it on the other with **Pair both ways** enabled.
3. Open **New download** on the sending device, enter a direct file link, and pick the destination under **Download on**. The destination must be able to reach the link and determine the file size. Track progress under **On your other devices**.
4. Choose **Send only** to pause receiving without affecting outgoing downloads. Remove a pairing to forget its destination and revoke its linked access, even while receiving is off.

Scanning inside the app needs camera permission. The phone’s own camera app doesn’t. All devices can paste a code. Allow local network access when prompted. Receiving is off initially. The app remembers this choice at launch. On a computer, received downloads are sorted by file type under `Downloads/BodoDownload`. Choose a different receiving folder to save directly there. Selecting the default folder again restores sorting. If the chosen folder is missing, for example on an unplugged drive, receiving waits until it returns or you choose another folder. On iOS and Android files go into BodoDownload storage.

## Connection and permissions

The receiver listens on the device’s local IPv4 address at port 47631. It uses a Wi-Fi or Ethernet address, even when a VPN or a cellular connection carries the internet traffic. The default free space reserve is 2 GiB. While receiving is enabled, BodoDownload checks for a changed local address every 15 seconds. On iOS and Android it also restarts a listener that the system closed while the app was suspended. Without a local network, receiving stays on and starts once the device connects to one. If a saved destination stops responding while checking devices, sending or tracking a download, the app tries to find that same paired receiver via a local IPv4 broadcast on UDP port 47631. There is no cloud relay. Networks and operating systems that block broadcasts may require scanning a new code.

Discovery messages carry a random challenge authenticated with a key derived from the pairing token. The receiver answers only current pairings. The sender checks the response, then verifies the exact pinned certificate, its original IP name and the saved credential over HTTPS before persisting an address change. The certificate stays with the receiver when its IP changes. An older build that already replaced its certificate requires a fresh pairing.

**Show my code** creates a single-use, two-minute code in the form `BODO1 <address> <token> <certificate>`. When the certificate was issued on a different IP, the address field also includes its original IP after `@`. The QR code holds the same fields as a link, `https://bododownload.com/pair#BODO1~<address>~<token>~<certificate>~<device name>`, with the certificate in unpadded URL-safe Base64. A browser never sends the part after `#`, so the website cannot see the code. A phone that opens the link in its browser gets a button for `bododownload://pair#…`, which opens the app. The app always asks before pairing from a link, because any website or app can open one. The device name is only shown in that prompt. Versions up to 0.1.20 cannot scan this QR code. Copy the code and paste it there instead. The sender pins the receiver’s certificate and saves the paired device locally. With **Pair both ways**, the sender also supplies a separate one-time invitation over that connection. The return connection is restricted to the pairing device's IP address. Each direction has its own permission. If the other app only supports one direction or cannot connect back, the original direction still works.

## Download where there’s room

1. **Settings › Devices** and the **Download on** list show the space each receiver can accept after its reserve and unfinished downloads.
2. The receiver checks the HTTP(S) file link itself. It reads response headers without starting a transfer. A link without a known size cannot be sent.
3. The sender submits the size, the URL and an optional filename. Retrying an unchanged form repeats the same request, so a lost reply does not add the file twice. An edited form is a new request. The receiver chooses the output folder, reserves capacity and fetches the file directly.
4. The sender can follow its own submissions under **On your other devices**. A failed row updates after a retry on the receiver, once the sender opens or refreshes its devices. Removing the pairing on the receiver ends this access.

## Continue a paused download on a paired device

Pause a local download, open **Details** and choose **Continue on…**. Select a trusted receiver. Both apps must stay open during the copy. The source keeps its paused download and sends the original link (including any access parameters), filename and saved ranges directly to the receiver over pinned HTTPS. No general permission to browse or read partial files is granted. Progress appears under **On your other devices** after import. During the copy only this download is locked. Choose **Stop sending** in **Continue on…** to keep downloading here instead. Quit asks before it stops a copy.

The receiver needs enough space for the whole file and must be able to reach the same source. Both devices honor their transfer conditions. A new receiver validates range support, the strong ETag, the resolved resource and total size. It imports only a complete, well-formed checkpoint and queues the remaining ranges in its own folder. It also verifies any supported server-provided file checksum before publication. A strong ETag identifies the remote version and does not independently verify bytes supplied by the sender. Only accept downloads from trusted devices.

Some hosts sign a new address for every request, so the two devices never see the same one. The source sends an `x-bodo-handoff-file` header with a hash of the final address without its query, plus the entity tag. The receiver accepts a matching hash and length in place of the exact address. Older apps ignore the header and keep requiring the exact address.

When the source lacks a strong validator or its identity changed, resume on the original device or start a new download. An interrupted upload leaves the original paused. Retrying the same handoff uses the same remote request ID.

## Copies of completed files

The LAN crate can also find a completed file by SHA-256 and byte count and stream it to a peer whose code allowed copies. The app does not use this, so its codes never allow it. A device paired with an earlier code can still show **can reuse files**. Remove it and pair again to end that permission.
