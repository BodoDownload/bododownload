# Paired-device transfers

The desktop receiver is off at startup. A local caller can start it on an explicit local IPv4 address with `lan_start_host`, choose the destination folder, and set a disk reserve. The default reserve is 2 GiB. `lan_create_invite` returns a single-use, two-minute invite for the sender’s `lan_pair_device` command. The sender pins the receiver’s certificate and stores the paired device locally. A receiver with a changed IP address needs a new pairing. There is no automatic discovery or cloud relay.

## Download where there’s room

1. `lan_device_space` returns both the raw free bytes and the space the receiver can accept after reservations.
2. `lan_probe_download_size` checks an HTTP(S) file link from the receiver. It reads response headers without starting a transfer. `null` means the size is unknown.
3. `lan_send_download` submits a known positive size, the URL, and an optional filename. Use a stable `requestId` when retrying the same submission. The receiver chooses the output folder, reserves capacity, and fetches the file directly.
4. `lan_remote_download` reads the resulting transfer. The sender can see its own submissions. Pairing can be revoked on the receiver with `lan_revoke_peer`.

## Use a verified copy

`lan_find_local_copy` takes an expected SHA-256 and byte count. It checks up to 16 recent completed downloads of the matching size in BodoDownload’s own history. It can return the existing download’s ID for local use.

To let a peer try the same search, explicitly set `allowCopy` when making its invite. `lan_find_peer_copy` returns a single-use copy ID for a match. `lan_save_peer_copy` streams that copy to the chosen local folder and verifies size and SHA-256 before publishing. Files outside the completed-download history stay outside the search, even if they are in the Downloads folder. The receiver can revoke access without removing the files.
