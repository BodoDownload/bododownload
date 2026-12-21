//! A lost address is a routing problem, never a new pairing. A query carries no
//! device names, certificate fingerprints, bearer tokens or persistent IDs.
use crate::{is_local_address, Client, LanError, PairedDevice, SpaceStatus};
use ring::{
    digest, hmac,
    rand::{SecureRandom, SystemRandom},
};
use std::io::{self, ErrorKind};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::Duration;
use tokio::net::UdpSocket;

const QUERY: &[u8; 8] = b"BODO1-Q?";
const ANSWER: &[u8; 8] = b"BODO1-A!";
const PREFIX: usize = 8 + 16;
const SIZE: usize = PREFIX + 32;

// Winsock reports an error for a datagram larger than its receive buffer.
// Read a whole IPv4 datagram, then accept only an exact-size protocol message.
pub(super) fn packet_buffer() -> Vec<u8> {
    vec![0; u16::MAX as usize]
}

// An ICMP port-unreachable response to an earlier UDP probe can surface on
// the next receive (WSAECONNRESET on Windows) or send. That probe had no
// answer. Keep the original retry interval and deadline for the other probes.
fn probe_result<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Err(e)
            if matches!(
                e.kind(),
                ErrorKind::ConnectionReset | ErrorKind::ConnectionRefused
            ) =>
        {
            Ok(None)
        }
        other => other.map(Some),
    }
}

fn key(digest: &[u8]) -> hmac::Key {
    hmac::Key::new(hmac::HMAC_SHA256, digest)
}

fn sign(message: &mut [u8; SIZE], key: &hmac::Key) {
    let (prefix, tag) = message.split_at_mut(PREFIX);
    tag.copy_from_slice(hmac::sign(key, prefix).as_ref());
}

#[cfg(feature = "host")]
pub(super) fn answer<'a>(
    packet: &[u8],
    peers: impl Iterator<Item = &'a [u8; 32]>,
) -> Option<[u8; SIZE]> {
    if packet.len() != SIZE || !packet.starts_with(QUERY) {
        return None;
    }
    let key = peers
        .map(|digest| key(digest))
        .find(|key| hmac::verify(key, &packet[..PREFIX], &packet[PREFIX..]).is_ok())?;
    let mut answer = [0; SIZE];
    answer[..8].copy_from_slice(ANSWER);
    answer[8..PREFIX].copy_from_slice(&packet[8..PREFIX]);
    sign(&mut answer, &key);
    Some(answer)
}

async fn prepare_probe(mut socket: UdpSocket, receiver_port: u16) -> io::Result<UdpSocket> {
    // A receiver may still be retrying its UDP bind. A probe assigned its
    // port can block every retry and loop back to itself. Keep the first
    // socket bound until the OS chooses a different ephemeral port.
    if socket.local_addr()?.port() == receiver_port {
        socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await?;
    }
    socket.set_broadcast(true)?;
    Ok(socket)
}

impl PairedDevice {
    /// Find this exact receiver. A valid datagram only supplies a candidate
    /// address; authenticate with the original TLS pin before trusting it.
    pub async fn rediscover(&self) -> Result<(Self, Client, SpaceStatus), LanError> {
        let destination = if self.address.ip().is_loopback() {
            Ipv4Addr::LOCALHOST
        } else {
            Ipv4Addr::BROADCAST
        };
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await?;
        let port = self.address.port();
        let socket = prepare_probe(socket, port).await?;
        let key = key(digest::digest(&digest::SHA256, self.token.as_bytes()).as_ref());
        let mut question = [0; SIZE];
        question[..8].copy_from_slice(QUERY);
        SystemRandom::new()
            .fill(&mut question[8..PREFIX])
            .map_err(|_| LanError::Unavailable)?;
        sign(&mut question, &key);
        let locate = async {
            let mut request = tokio::time::interval(Duration::from_millis(500));
            let mut buffer = packet_buffer();
            loop {
                tokio::select! {
                    _ = request.tick() => {
                        probe_result(socket.send_to(&question, (destination, port)).await)?;
                    }
                    incoming = socket.recv_from(&mut buffer) => {
                        let Some((size, sender)) = probe_result(incoming)? else { continue };
                        let SocketAddr::V4(address) = sender else {continue};
                        if size == SIZE && address.port() == port && is_local_address(*address.ip())
                            && buffer.starts_with(ANSWER)
                            && question[8..PREFIX] == buffer[8..PREFIX]
                            && hmac::verify(&key, &buffer[..PREFIX], &buffer[PREFIX..SIZE]).is_ok() {
                            return Ok::<SocketAddrV4, LanError>(address);
                        }
                    }
                }
            }
        };
        let address = tokio::time::timeout(Duration::from_millis(1450), locate)
            .await
            .map_err(|_| LanError::Unavailable)??;
        let mut found = self.clone();
        found.certificate_ip.get_or_insert(*self.address.ip());
        found.address = address;
        let client = Client::new(&found)?;
        let status = tokio::time::timeout(Duration::from_secs(4), client.status())
            .await
            .map_err(|_| LanError::Unavailable)??;
        Ok((found, client, status))
    }
}

#[cfg(all(test, feature = "host"))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn discovery_cannot_occupy_the_receivers_port_while_it_retries_binding() {
        // Force the OS's ephemeral client port to coincide with the receiver's
        // temporarily free UDP port. The receiver must bind during probing.
        let ephemeral = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await.unwrap();
        let port = ephemeral.local_addr().unwrap().port();
        let probe = prepare_probe(ephemeral, port).await.unwrap();
        let receiver = UdpSocket::bind((Ipv4Addr::LOCALHOST, port)).await.unwrap();
        assert_ne!(
            probe.local_addr().unwrap().port(),
            receiver.local_addr().unwrap().port()
        );
    }

    #[test]
    fn unavailable_udp_port_loses_one_probe_but_other_socket_errors_propagate() {
        for kind in [ErrorKind::ConnectionReset, ErrorKind::ConnectionRefused] {
            assert!(probe_result::<usize>(Err(kind.into())).unwrap().is_none());
        }
        assert_eq!(probe_result(Ok(SIZE)).unwrap(), Some(SIZE));
        let denied = probe_result::<usize>(Err(ErrorKind::PermissionDenied.into())).unwrap_err();
        assert_eq!(denied.kind(), ErrorKind::PermissionDenied);
    }

    #[test]
    fn requests_and_replies_are_specific_to_the_pair_and_nonce() {
        let mut query = [0; SIZE];
        query[..8].copy_from_slice(QUERY);
        let peer = [42; 32];
        sign(&mut query, &key(&peer));
        assert!(answer(&query, [&[0; 32]].into_iter()).is_none());
        let response = answer(&query, [&peer].into_iter()).unwrap();
        assert!(answer(&response, [&peer].into_iter()).is_none());
        query[8] ^= 1;
        assert!(answer(&query, [&peer].into_iter()).is_none());
    }
}
