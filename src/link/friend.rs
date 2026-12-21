//! First use runs inside a verified invitation. Saved sessions use a separate
//! ALPN and the same two authenticated endpoint keys, even if roles switch.

use super::*;
use crate::profiles::{self, Profile};
use iroh::SecretKey;
use ring::pbkdf2::{self, PBKDF2_HMAC_SHA256};
use std::num::NonZeroU32;
use zeroize::Zeroizing;

const FRIEND_ALPN: &[u8] = b"sideview/friend/1";
const ITERATIONS: NonZeroU32 = NonZeroU32::new(600_000).unwrap();
const HANDSHAKE: Duration = Duration::from_secs(20);
const FAILED: &str = "Friend check failed. Match passwords on both PCs.";
const INVALID: &str = "Saved friend unavailable. Pair again by invite.";
const TIMED_OUT: &str = "Friend check timed out. Try again on both PCs.";

// Neither password nor a reusable hash is sent. TLS supplies a different salt
// for each role on each connection. Verify the guest before answering it.
async fn prove_password(peer: &mut Peer, host: bool, password: &str) -> Result<()> {
    for sender_is_host in [false, true] {
        let role: &[u8] = if sender_is_host { b"host" } else { b"guest" };
        let mut salt = Zeroizing::new([0u8; 32]);
        peer.conn
            .export_keying_material(&mut salt[..], b"EXPORTER-Sideview-friend-1", role)
            .map_err(|_| FAILED)?;
        // QUIC and drawing run on a single-threaded runtime. Do the password
        // work off that thread, only once per role at connection time.
        let secret = Zeroizing::new(password.as_bytes().to_vec());
        let mut proof = Zeroizing::new([0u8; 32]);
        if host == sender_is_host {
            let proof = tokio::task::spawn_blocking(move || {
                pbkdf2::derive(
                    PBKDF2_HMAC_SHA256,
                    ITERATIONS,
                    &salt[..],
                    &secret,
                    &mut proof[..],
                );
                proof
            })
            .await
            .map_err(|_| FAILED)?;
            peer.send.write_all(&proof[..]).await.map_err(|_| FAILED)?;
        } else {
            peer.recv
                .read_exact(&mut proof[..])
                .await
                .map_err(|_| FAILED)?;
            let result = tokio::task::spawn_blocking(move || {
                pbkdf2::verify(
                    PBKDF2_HMAC_SHA256,
                    ITERATIONS,
                    &salt[..],
                    &secret,
                    &proof[..],
                )
            })
            .await
            .map_err(|_| FAILED)?;
            if result.is_err() {
                peer.conn.close(1u32.into(), b"friend check failed");
                return Err(FAILED);
            }
        }
    }
    // The host must also know the guest accepted its proof before saving.
    if host {
        let mut ack = [0];
        peer.recv.read_exact(&mut ack).await.map_err(|_| FAILED)?;
        if ack != [1] {
            return Err(FAILED);
        }
    } else {
        peer.send.write_all(&[1]).await.map_err(|_| FAILED)?;
    }
    Ok(())
}

pub(super) async fn remember(
    ep: &Endpoint,
    peer: &mut Peer,
    host: bool,
    name: String,
    mut password: Zeroizing<String>,
) -> Result<Profile> {
    profiles::validate(&name, &password)?;
    let relay = if host {
        let url = ep
            .home_relay_status()
            .get()
            .into_iter()
            .find(|status| status.is_connected())
            .ok_or(RELAY_FAILED)?
            .url()
            .clone();
        Some(url)
    } else {
        None
    };
    let relay = timeout(HANDSHAKE, setup(peer, relay, &password))
        .await
        .map_err(|_| TIMED_OUT)??;
    Ok(Profile {
        name,
        secret: ep.secret_key().to_bytes(),
        peer: *peer.conn.remote_id().as_bytes(),
        password: std::mem::take(&mut *password),
        relay: relay.as_str().to_owned(),
    })
}

// Only the host supplies the relay. Both sides must recognize its exact URL
// in the built-in list, including when the file is reopened on a later day.
async fn setup(peer: &mut Peer, relay: Option<RelayUrl>, password: &str) -> Result<RelayUrl> {
    let host = relay.is_some();
    let url = if let Some(url) = relay {
        let bytes = url.as_str().as_bytes();
        let url = known_relay(bytes).ok_or(INVALID)?;
        let len = u8::try_from(bytes.len()).map_err(|_| INVALID)?;
        peer.send.write_all(&[len]).await.map_err(|_| FAILED)?;
        peer.send.write_all(bytes).await.map_err(|_| FAILED)?;
        url
    } else {
        let mut len = [0];
        peer.recv.read_exact(&mut len).await.map_err(|_| FAILED)?;
        let mut bytes = vec![0; usize::from(len[0])];
        peer.recv.read_exact(&mut bytes).await.map_err(|_| FAILED)?;
        known_relay(&bytes).ok_or(INVALID)?
    };
    prove_password(peer, host, password).await?;
    Ok(url)
}

fn saved_builder(host: bool, mode: RelayMode, secret: &[u8; 32]) -> iroh::endpoint::Builder {
    let config = builder(host, mode).secret_key(SecretKey::from_bytes(secret));
    if host {
        config.alpns(vec![FRIEND_ALPN.to_vec()])
    } else {
        config
    }
}

pub(super) async fn reconnect(
    profile: Profile,
    host: bool,
    ui: &Inbox,
) -> Result<(Endpoint, Peer)> {
    profiles::validate(&profile.name, &profile.password)?;
    let url = known_relay(profile.relay.as_bytes()).ok_or(INVALID)?;
    let pinned = EndpointId::from_bytes(&profile.peer).map_err(|_| INVALID)?;
    let ep = saved_builder(host, RelayMode::custom([url.clone()]), &profile.secret)
        .bind()
        .await
        .map_err(|_| OPEN_FAILED)?;
    timeout(Duration::from_secs(14), ep.online())
        .await
        .map_err(|_| relay_error(&ep))?;
    let conn = if host {
        ui.post(Notice::Waiting)?;
        timeout(WAITING, wait_for_friend(&ep, pinned))
            .await
            .map_err(|_| "Friend did not join. Start hosting again.")??
    } else {
        ui.post(Notice::Progress("Connecting to saved friend…"))?;
        let address = EndpointAddr::new(pinned).with_relay_url(url);
        timeout(Duration::from_secs(15), ep.connect(address, FRIEND_ALPN))
            .await
            .map_err(|_| HOST_FAILED)?
            .map_err(|_| HOST_FAILED)?
    };
    ui.post(Notice::Progress("Checking saved friend…"))?;
    let peer = timeout(
        HANDSHAKE,
        saved_stream(conn, pinned, host, &profile.password),
    )
    .await
    .map_err(|_| TIMED_OUT)??;
    Ok((ep, peer))
}

fn matches_friend(conn: &Connection, pinned: EndpointId) -> bool {
    if conn.remote_id() == pinned && conn.alpn() == FRIEND_ALPN {
        true
    } else {
        conn.close(1u32.into(), b"unknown peer");
        false
    }
}

async fn wait_for_friend(ep: &Endpoint, pinned: EndpointId) -> Result<Connection> {
    while let Some(incoming) = ep.accept().await {
        if let Ok(Ok(conn)) = timeout(Duration::from_secs(10), incoming).await
            && matches_friend(&conn, pinned)
        {
            ep.set_alpns(Vec::new());
            return Ok(conn);
        }
    }
    Err(DISCONNECTED)
}

async fn saved_stream(
    conn: Connection,
    pinned: EndpointId,
    host: bool,
    password: &str,
) -> Result<Peer> {
    if !matches_friend(&conn, pinned) {
        return Err(INVALID);
    }
    let (send, recv) = if host {
        conn.accept_bi().await.map_err(|_| FAILED)?
    } else {
        conn.open_bi().await.map_err(|_| FAILED)?
    };
    let mut peer = Peer { conn, send, recv };
    prove_password(&mut peer, host, password).await?;
    Ok(peer)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PASSWORD: &str = "shared test phrase";

    async fn local(config: iroh::endpoint::Builder) -> Endpoint {
        config
            .clear_ip_transports()
            .bind_addr("127.0.0.1:0")
            .unwrap()
            .bind()
            .await
            .unwrap()
    }

    fn address(ep: &Endpoint) -> EndpointAddr {
        EndpointAddr::new(ep.id()).with_ip_addr(ep.bound_sockets()[0])
    }

    async fn invitation() -> (Endpoint, Endpoint, Peer, Peer) {
        let host = local(builder(true, RelayMode::Disabled)).await;
        let guest = local(builder(false, RelayMode::Disabled)).await;
        let token = rand::random();
        let (a, b) = tokio::join!(accept(&host, token), async {
            let conn = guest.connect(address(&host), ALPN).await.unwrap();
            prove(conn, token).await
        });
        (host, guest, a.unwrap(), b.unwrap())
    }

    #[tokio::test(flavor = "current_thread")]
    async fn mismatched_password_stops_both_before_save() {
        timeout(Duration::from_secs(30), async {
            let (_host, _guest, mut a, mut b) = invitation().await;
            let url = default_relay_map().urls::<Vec<_>>()[0].clone();
            let (a, b) = tokio::join!(
                setup(&mut a, Some(url), PASSWORD),
                setup(&mut b, None, "different test phrase")
            );
            assert_eq!(a, Err(FAILED));
            assert_eq!(b, Err(FAILED));
        })
        .await
        .expect("password rejection timed out");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn pinned_keys_alone_cannot_reconnect_with_mismatched_passwords() {
        timeout(Duration::from_secs(30), async {
            let key = Zeroizing::new(SecretKey::generate().to_bytes());
            let host = local(saved_builder(true, RelayMode::Disabled, &key)).await;
            let guest = local(builder(false, RelayMode::Disabled)).await;
            let (left, right) = tokio::join!(
                async {
                    let conn = wait_for_friend(&host, guest.id()).await.unwrap();
                    saved_stream(conn, guest.id(), true, PASSWORD).await
                },
                async {
                    let conn = guest.connect(address(&host), FRIEND_ALPN).await.unwrap();
                    saved_stream(conn, host.id(), false, "stale password").await
                }
            );
            assert_eq!(left.err(), Some(FAILED));
            assert_eq!(right.err(), Some(FAILED));
        })
        .await
        .expect("saved password rejection timed out");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn guest_rejects_an_unpinned_host_before_proof() {
        timeout(Duration::from_secs(10), async {
            let key = Zeroizing::new(SecretKey::generate().to_bytes());
            let host = local(saved_builder(true, RelayMode::Disabled, &key)).await;
            let guest = local(builder(false, RelayMode::Disabled)).await;
            let (server, client) = tokio::join!(
                wait_for_friend(&host, guest.id()),
                guest.connect(address(&host), FRIEND_ALPN)
            );
            let _server = server.unwrap();
            let other = SecretKey::generate().public();
            let result = saved_stream(client.unwrap(), other, false, PASSWORD).await;
            assert_eq!(result.err(), Some(INVALID));
        })
        .await
        .expect("identity rejection timed out");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn save_then_switch_hosts_and_reject_unknown_caller() {
        timeout(Duration::from_secs(45), async {
            let (first, second, mut a, mut b) = invitation().await;
            // Exercise the real setup bytes without contacting the relay.
            let url = default_relay_map().urls::<Vec<_>>()[0].clone();
            let (left, right) = tokio::join!(
                setup(&mut a, Some(url.clone()), PASSWORD),
                setup(&mut b, None, PASSWORD)
            );
            assert_eq!(left.unwrap(), url);
            assert_eq!(right.unwrap(), url);
            let host_pin = b.conn.remote_id();
            let guest_pin = a.conn.remote_id();
            let host_secret = Zeroizing::new(second.secret_key().to_bytes());
            let guest_secret = Zeroizing::new(first.secret_key().to_bytes());
            drop((a, b));
            tokio::join!(first.close(), second.close());

            let host = local(saved_builder(true, RelayMode::Disabled, &host_secret)).await;
            let guest = local(saved_builder(false, RelayMode::Disabled, &guest_secret)).await;
            let stranger = local(builder(false, RelayMode::Disabled)).await;
            let (mut server, mut client) = tokio::join!(
                async {
                    let conn = wait_for_friend(&host, host_pin).await.unwrap();
                    saved_stream(conn, host_pin, true, PASSWORD).await.unwrap()
                },
                async {
                    // A different identity must not consume the waiting slot.
                    if let Ok(conn) = stranger.connect(address(&host), FRIEND_ALPN).await {
                        conn.closed().await;
                    }
                    let conn = guest.connect(address(&host), FRIEND_ALPN).await.unwrap();
                    saved_stream(conn, guest_pin, false, PASSWORD)
                        .await
                        .unwrap()
                }
            );
            // No handshake bytes can leak into the drawing stream.
            let mut data = [0; 4];
            server.send.write_all(b"ping").await.unwrap();
            client.recv.read_exact(&mut data).await.unwrap();
            assert_eq!(&data, b"ping");
            client.send.write_all(b"pong").await.unwrap();
            server.recv.read_exact(&mut data).await.unwrap();
            assert_eq!(&data, b"pong");
        })
        .await
        .expect("saved reconnect timed out");
    }
}
