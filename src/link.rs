//! One private, ordered annotation stream. No networking until Host or Join.
//! The host proves its ephemeral identity to iroh. The guest then proves
//! possession of the invitation over that authenticated QUIC connection.

use std::{
    cell::Cell,
    collections::VecDeque,
    net::{Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

mod friend;

use crate::profiles::Profile;
use data_encoding::{BASE32_NOPAD, BASE64URL_NOPAD};
use iroh::{
    Endpoint, EndpointAddr, EndpointId, RelayMode, RelayUrl, Watcher,
    defaults::prod::default_relay_map,
    endpoint::{
        Connection, Incoming, PortmapperConfig, QuicTransportConfig, RecvStream, SendStream,
        presets,
    },
};
use subtle::ConstantTimeEq;
use tokio::{
    sync::{mpsc, oneshot},
    time::timeout,
};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{PostMessageW, WM_APP},
};
use zeroize::Zeroizing;

pub const WAKE: u32 = WM_APP + 20;
const ALPN: &[u8] = b"sideview/ink/1";
const PREFIX: &str = "SV1-";
const INTERNET: &str = "SV2-";
const SETUP: &str = "SVF-";
const SETUP_ALPN: &[u8] = b"sideview/setup/1";
const MAX_FRAME: usize = 64;
const QUEUE: usize = 512;
const MAX_LAN_ROUTES: usize = 4;
const DISCONNECTED: &str = "Peer disconnected";
const OPEN_FAILED: &str = "Windows could not open the network connection.";
const RELAY_FAILED: &str = "Relay unreachable here. Check network or VPN access.";
const HOST_FAILED: &str = "Host unreachable. Keep host waiting or swap who hosts.";
const LAN_FAILED: &str = "LAN only. For different networks, choose Internet invite.";
const EXPIRED: &str = "Invite expired. Create a fresh invite.";
const PROOF_FAILED: &str = "Invite not confirmed. Copy a new code from the host.";
const WAITING: Duration = Duration::from_secs(600);
type Token = [u8; 24];
type Result<T> = std::result::Result<T, &'static str>;

enum Action {
    Internet,
    Lan,
    Join(String),
    Setup {
        name: String,
        password: Zeroizing<String>,
        code: Option<String>,
    },
    Reconnect {
        profile: Profile,
        host: bool,
    },
}

pub enum Notice {
    Progress(&'static str),
    Waiting,
    Invite(String),
    InviteLan(String),
    Remember(Profile),
    Connected,
    Data(Vec<u8>),
    Closed(String),
}

// Only wake the UI on an empty -> nonempty transition. Never put Rust
// pointers or a copy of the invite into the system message queue.
struct Inbox {
    hwnd: usize,
    queue: Mutex<VecDeque<Notice>>,
}

impl Inbox {
    fn post(&self, event: Notice) -> Result<()> {
        let mut queue = self.queue.lock().unwrap();
        if queue.len() >= QUEUE && !matches!(event, Notice::Closed(_)) {
            return Err("Too many updates. Please reconnect.");
        }
        let wake = queue.is_empty();
        queue.push_back(event);
        drop(queue);
        if wake && self.hwnd != 0 {
            unsafe { PostMessageW(self.hwnd as HWND, WAKE, 0, 0) };
        }
        Ok(())
    }
}

pub struct Link {
    // Dropping this sender cancels binding, waiting, connecting or streaming.
    _stop: oneshot::Sender<()>,
    outgoing: mpsc::Sender<Vec<u8>>,
    incoming: Arc<Inbox>,
    connected: Cell<bool>,
}

impl Link {
    pub fn host(parent: HWND) -> Self {
        Self::start(parent, Action::Internet)
    }

    pub fn lan(parent: HWND) -> Self {
        Self::start(parent, Action::Lan)
    }

    pub fn join(parent: HWND, invite: String) -> Self {
        Self::start(parent, Action::Join(invite))
    }

    pub fn setup(
        parent: HWND,
        name: String,
        password: Zeroizing<String>,
        code: Option<String>,
    ) -> Self {
        Self::start(
            parent,
            Action::Setup {
                name,
                password,
                code,
            },
        )
    }

    pub fn reconnect(parent: HWND, profile: Profile, host: bool) -> Self {
        Self::start(parent, Action::Reconnect { profile, host })
    }

    fn start(parent: HWND, action: Action) -> Self {
        let (stop, cancel) = oneshot::channel();
        let (outgoing, rx) = mpsc::channel(QUEUE);
        let incoming = Arc::new(Inbox {
            hwnd: parent as usize,
            queue: Mutex::default(),
        });
        let ui = incoming.clone();
        let worker = std::thread::Builder::new()
            .name("sideview-link".into())
            .spawn(move || {
                let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    let _ = ui.post(Notice::Closed("Couldn't start networking".into()));
                    return;
                };
                if let Err(reason) = runtime.block_on(run(action, &ui, rx, cancel)) {
                    let _ = ui.post(Notice::Closed(reason.into()));
                }
                runtime.shutdown_timeout(Duration::from_secs(1));
            });
        if worker.is_err() {
            let _ = incoming.post(Notice::Closed("Couldn't start networking".into()));
        }
        Self {
            _stop: stop,
            outgoing,
            incoming,
            connected: Cell::new(false),
        }
    }

    // A failed send requires a reconnect. Skipping one event could leave an
    // eraser or an undo operation out of sync with the other screen.
    pub fn send(&self, data: Vec<u8>) -> bool {
        self.connected.get()
            && (1..=MAX_FRAME).contains(&data.len())
            && self.outgoing.try_send(data).is_ok()
    }

    pub fn poll(&self) -> Option<Notice> {
        let notice = self.incoming.queue.lock().unwrap().pop_front()?;
        match notice {
            Notice::Connected => self.connected.set(true),
            Notice::Closed(_) => self.connected.set(false),
            _ => {}
        }
        Some(notice)
    }
}

struct Invite {
    host: EndpointAddr,
    backup: Option<EndpointAddr>,
    token: Token,
}

// LAN is always explicitly selected. Never substitute private addresses
// for an Internet invite when the relay takes a while to come online.
fn lan_invite(ep: &Endpoint, token: &Token) -> Result<Notice> {
    let mut bytes = ep.id().as_bytes().to_vec();
    bytes.extend(token);
    bytes.push(b'L');
    let addr = ep.addr();
    let routes = addr.ip_addrs().filter_map(|addr| match addr {
        SocketAddr::V4(v4) if v4.ip().is_private() && v4.port() >= 1024 => Some(v4),
        _ => None,
    });
    let start = bytes.len();
    for route in routes.take(MAX_LAN_ROUTES) {
        bytes.extend(route.ip().octets());
        bytes.extend(route.port().to_be_bytes());
    }
    if bytes.len() == start {
        return Err("No local IPv4 address. Try Internet invite.");
    }
    Ok(Notice::InviteLan(format!(
        "{PREFIX}{}",
        BASE64URL_NOPAD.encode(&bytes)
    )))
}

fn known_relay(name: &[u8]) -> Option<RelayUrl> {
    default_relay_map()
        .urls::<Vec<_>>()
        .into_iter()
        .find(|url| url.as_str().as_bytes() == name)
}

// A single secret authorizes the two temporary listeners. Use only letters
// and digits in the payload so Discord text formatting cannot eat underscores.
fn internet_code(
    token: &Token,
    primary: &EndpointAddr,
    backup: Option<&EndpointAddr>,
) -> Result<String> {
    let mut data = token.to_vec();
    for route in std::iter::once(primary).chain(backup) {
        let url = route
            .relay_urls()
            .next()
            .ok_or(RELAY_FAILED)?
            .as_str()
            .as_bytes();
        data.extend(route.id.as_bytes());
        data.push(u8::try_from(url.len()).map_err(|_| RELAY_FAILED)?);
        data.extend(url);
    }
    Ok(format!("{INTERNET}{}", BASE32_NOPAD.encode(&data)))
}

fn route(bytes: &[u8]) -> Option<(EndpointAddr, &[u8])> {
    let (id, remaining) = bytes.split_first_chunk::<32>()?;
    let (&size, rest) = remaining.split_first()?;
    let (name, rest) = rest.split_at_checked(size.into())?;
    let addr =
        EndpointAddr::new(EndpointId::from_bytes(id).ok()?).with_relay_url(known_relay(name)?);
    Some((addr, rest))
}

pub fn clipboard_code(text: &str) -> Option<&str> {
    let code = text.trim().trim_matches('`').trim();
    (code.len() <= 512
        && code.is_ascii()
        && (code.starts_with(PREFIX) || code.starts_with(INTERNET) || code.starts_with(SETUP)))
    .then_some(code)
}

fn parse_invite(code: &str) -> Option<Invite> {
    let code = clipboard_code(code)?;
    if let Some(payload) = code.strip_prefix(INTERNET) {
        let bytes = BASE32_NOPAD.decode(payload.as_bytes()).ok()?;
        let (token, remaining) = bytes.split_first_chunk::<24>()?;
        let (host, rest) = route(remaining)?;
        let backup = if rest.is_empty() {
            None
        } else {
            let (other, tail) = route(rest)?;
            if !tail.is_empty()
                || other.id == host.id
                || other.relay_urls().next() == host.relay_urls().next()
            {
                return None;
            }
            Some(other)
        };
        return Some(Invite {
            host,
            backup,
            token: *token,
        });
    }
    // Keep accepting existing Sideview SV1 Internet and LAN codes.
    let bytes = BASE64URL_NOPAD
        .decode(code.strip_prefix(PREFIX)?.as_bytes())
        .ok()?;
    let (id, rest) = bytes.split_first_chunk::<32>()?;
    let (token, rest) = rest.split_first_chunk::<24>()?;
    let mut host = EndpointAddr::new(EndpointId::from_bytes(id).ok()?);
    match rest {
        [b'R', name @ ..] => {
            // Match an installed relay verbatim. Never parse a URL from the clipboard.
            let url = known_relay(name)?;
            host = host.with_relay_url(url);
        }
        [b'L', routes @ ..] if (6..=6 * MAX_LAN_ROUTES).contains(&routes.len()) => {
            let (entries, extra) = routes.as_chunks::<6>();
            if !extra.is_empty() {
                return None;
            }
            for &[a, b, c, d, hi, lo] in entries {
                let ip = Ipv4Addr::new(a, b, c, d);
                let port = u16::from_be_bytes([hi, lo]);
                if !ip.is_private() || port < 1024 {
                    return None;
                }
                host = host.with_ip_addr((ip, port).into());
            }
        }
        _ => return None,
    }
    Some(Invite {
        host,
        backup: None,
        token: *token,
    })
}

fn builder(host: bool, mode: RelayMode) -> iroh::endpoint::Builder {
    // No address lookup publisher, router port mappings, or public directory.
    // Only the guest can open a stream. Small windows bound queued QUIC data.
    let transport = QuicTransportConfig::builder()
        .max_concurrent_bidi_streams(u32::from(host).into())
        .max_concurrent_uni_streams(0u32.into())
        .datagram_receive_buffer_size(None)
        .stream_receive_window(32768u32.into())
        .receive_window(32768u32.into())
        .send_window(32768)
        .build();
    let builder = Endpoint::builder(presets::Minimal)
        .relay_mode(mode)
        .portmapper_config(PortmapperConfig::Disabled)
        .transport_config(transport);
    if host {
        builder.alpns(vec![ALPN.to_vec()])
    } else {
        builder
    }
}

// Limit the endpoint to the connected region before sharing its address.
// Without this a later network report can move the listener off the relay
// named in a still-valid invitation.
struct Listener {
    ep: Endpoint,
    addr: EndpointAddr,
}

fn relay_error(ep: &Endpoint) -> &'static str {
    let status = ep.home_relay_status().get();
    if status.iter().any(|s| s.is_protocol_incompatible()) {
        "Relay protocol changed. Update Sideview on both PCs."
    } else if status.iter().any(|s| s.auth_denied_reason().is_some()) {
        "Relay access denied. Try another internet invite."
    } else {
        RELAY_FAILED
    }
}

async fn listener(exclude: Option<&RelayUrl>, relay_only: bool) -> Result<Listener> {
    let urls: Vec<_> = default_relay_map()
        .urls::<Vec<_>>()
        .into_iter()
        .filter(|url| Some(url) != exclude)
        .collect();
    let mut config = builder(true, RelayMode::custom(urls.clone()));
    if relay_only {
        config = config.clear_ip_transports();
    }
    let ep = config.bind().await.map_err(|_| OPEN_FAILED)?;
    timeout(Duration::from_secs(14), ep.online())
        .await
        .map_err(|_| relay_error(&ep))?;
    let selected = ep
        .home_relay_status()
        .get()
        .into_iter()
        .find(|s| s.is_connected() && urls.contains(s.url()))
        .ok_or(RELAY_FAILED)?
        .url()
        .clone();
    for other in urls {
        if other != selected {
            ep.remove_relay(&other).await;
        }
    }
    let addr = EndpointAddr::new(ep.id()).with_relay_url(selected);
    Ok(Listener { ep, addr })
}

async fn run(
    action: Action,
    ui: &Inbox,
    outgoing: mpsc::Receiver<Vec<u8>>,
    mut cancel: oneshot::Receiver<()>,
) -> Result<()> {
    let (ep, peer) = tokio::select! {
        biased;
        _ = &mut cancel => return Ok(()),
        result = pair(action,ui) => result?,
    };
    let result = tokio::select! {
        biased;
        _ = &mut cancel => Ok(()),
        result = peer.exchange(ui,outgoing) => result,
    };
    ep.close().await;
    result
}

async fn pair(action: Action, ui: &Inbox) -> Result<(Endpoint, Peer)> {
    match action {
        Action::Reconnect { profile, host } => friend::reconnect(profile, host, ui).await,
        Action::Setup {
            name,
            password,
            code,
        } => {
            crate::profiles::validate(&name, &password)?;
            let host = code.is_none();
            let (ep, mut peer) = if let Some(code) = code {
                let payload = code
                    .strip_prefix(SETUP)
                    .ok_or("Use the setup code created on the Friends page.")?;
                let invite = parse_invite(&format!("{INTERNET}{payload}"))
                    .ok_or("Invalid friend code. Copy the full setup code.")?;
                join_routes(invite, ui, SETUP_ALPN).await?
            } else {
                internet_host(ui, true).await?
            };
            ui.post(Notice::Progress("Checking shared password…"))?;
            let profile = friend::remember(&ep, &mut peer, host, name, password).await?;
            ui.post(Notice::Remember(profile))?;
            Ok((ep, peer))
        }
        Action::Join(code) => {
            if code.starts_with(SETUP) {
                return Err("Open Friends and use Join with code for setup.");
            }
            let invite =
                parse_invite(&code).ok_or("Invalid invite. Copy the full message and retry.")?;
            join_routes(invite, ui, ALPN).await
        }
        Action::Lan => {
            let ep = builder(true, RelayMode::Disabled)
                .bind()
                .await
                .map_err(|_| OPEN_FAILED)?;
            let token = rand::random::<Token>();
            ui.post(lan_invite(&ep, &token)?)?;
            let peer = timeout(WAITING, accept(&ep, token))
                .await
                .map_err(|_| EXPIRED)??;
            Ok((ep, peer))
        }
        Action::Internet => internet_host(ui, false).await,
    }
}

async fn internet_host(ui: &Inbox, setup: bool) -> Result<(Endpoint, Peer)> {
    let (first, second) = match listener(None, false).await {
        Ok(primary) => {
            ui.post(Notice::Progress("Checking a second internet route…"))?;
            let spare = timeout(
                Duration::from_secs(7),
                listener(primary.addr.relay_urls().next(), true),
            )
            .await
            .ok()
            .and_then(|result| result.ok());
            (primary, spare)
        }
        Err(_) => {
            ui.post(Notice::Progress("Trying a relay-only connection…"))?;
            (listener(None, true).await?, None)
        }
    };
    let token = rand::random::<Token>();
    let code = internet_code(&token, &first.addr, second.as_ref().map(|s| &s.addr))?;
    let code = if setup {
        // Negotiate setup separately so changing the displayed prefix
        // can never turn a password check into a drawing session.
        for listener in std::iter::once(&first).chain(second.iter()) {
            listener.ep.set_alpns(vec![SETUP_ALPN.to_vec()]);
        }
        code.replacen(INTERNET, SETUP, 1)
    } else {
        code
    };
    ui.post(Notice::Invite(code))?;
    timeout(WAITING, accept_routes(first, second, token))
        .await
        .map_err(|_| EXPIRED)?
}

// tokio::select! polls these futures serially. Only the winner can write
// the acceptance byte. Cancel the other listener as soon as one is used.
async fn accept_routes(
    first: Listener,
    second: Option<Listener>,
    token: Token,
) -> Result<(Endpoint, Peer)> {
    let Some(other) = second else {
        let peer = accept(&first.ep, token).await?;
        return Ok((first.ep, peer));
    };
    let (use_second, peer) = tokio::select! {
        Ok(peer) = accept(&first.ep,token) => (false,peer),
        Ok(peer) = accept(&other.ep,token) => (true,peer),
        else => return Err("Host stopped. Create a fresh invite."),
    };
    let winner = if use_second { other } else { first };
    Ok((winner.ep, peer))
}

struct Peer {
    conn: Connection,
    send: SendStream,
    recv: RecvStream,
}

async fn dial(host: EndpointAddr, relay_only: bool, alpn: &[u8]) -> Result<(Endpoint, Connection)> {
    let relay = host.relay_urls().next().cloned();
    let internet = relay.is_some();
    let mode = match relay {
        Some(url) => RelayMode::custom([url]),
        None => RelayMode::Disabled,
    };
    let mut config = builder(false, mode);
    if relay_only {
        config = config.clear_ip_transports();
    }
    let ep = config.bind().await.map_err(|_| OPEN_FAILED)?;
    if internet {
        // online() is specific to the invited relay here, not any nearby relay.
        timeout(Duration::from_secs(8), ep.online())
            .await
            .map_err(|_| relay_error(&ep))?;
    }
    let failed = if internet { HOST_FAILED } else { LAN_FAILED };
    let conn = timeout(Duration::from_secs(10), ep.connect(host, alpn))
        .await
        .map_err(|_| failed)?
        .map_err(|_| failed)?;
    Ok((ep, conn))
}

async fn reach_host(invite: &Invite, ui: &Inbox, alpn: &[u8]) -> Result<(Endpoint, Connection)> {
    let internet = invite.host.relay_urls().next().is_some();
    ui.post(Notice::Progress(if internet {
        "Connecting to the host’s internet relay…"
    } else {
        "LAN only  ·  Looking for the host on the local network…"
    }))?;
    if !internet {
        return dial(invite.host.clone(), false, alpn).await;
    }
    let backup = invite.backup.as_ref().unwrap_or(&invite.host);
    // Give the low-latency path a head start. If it's slow or fails, try
    // a relay-only path while the first attempt is still in progress.
    let primary = dial(invite.host.clone(), false, alpn);
    tokio::pin!(primary);
    let early_error = tokio::select! {
        result=&mut primary=> match result{
            Ok(pair)=>return Ok(pair),
            Err(error)=>Some(error),
        },
        _=tokio::time::sleep(Duration::from_secs(3))=>None,
    };
    ui.post(Notice::Progress("Trying the relay-only backup…"))?;
    let spare = dial(backup.clone(), true, alpn);
    tokio::pin!(spare);
    let (first, second) = if let Some(error) = early_error {
        (error, spare.await)
    } else {
        tokio::select! {
            result=&mut primary=> match result {
                Ok(pair)=>return Ok(pair),
                Err(error)=>(error,spare.await),
            },
            result=&mut spare=> match result {
                Ok(pair)=>return Ok(pair),
                Err(error)=>(error,primary.await),
            },
        }
    };
    second.map_err(|other| if first == HOST_FAILED { first } else { other })
}

async fn join_routes(invite: Invite, ui: &Inbox, alpn: &[u8]) -> Result<(Endpoint, Peer)> {
    let (ep, conn) = reach_host(&invite, ui, alpn).await?;
    // Never retry a one-use invitation after sending the secret.
    ui.post(Notice::Progress(
        "Host reached. Confirming the private invite…",
    ))?;
    let peer = timeout(Duration::from_secs(12), prove(conn, invite.token))
        .await
        .map_err(|_| PROOF_FAILED)??;
    Ok((ep, peer))
}

async fn prove(conn: Connection, token: Token) -> Result<Peer> {
    // The dial has verified the host key from the invite.
    let (mut send, mut recv) = conn.open_bi().await.map_err(|_| PROOF_FAILED)?;
    send.write_all(&token).await.map_err(|_| PROOF_FAILED)?;
    let mut ack = [0u8; 1];
    recv.read_exact(&mut ack).await.map_err(|_| PROOF_FAILED)?;
    if ack != [1] {
        return Err(PROOF_FAILED);
    }
    Ok(Peer { conn, send, recv })
}

#[cfg(test)]
async fn connect(ep: &Endpoint, invite: Invite) -> Result<Peer> {
    let conn = ep
        .connect(invite.host, ALPN)
        .await
        .map_err(|_| HOST_FAILED)?;
    prove(conn, invite.token).await
}

async fn accept(ep: &Endpoint, token: Token) -> Result<Peer> {
    while let Some(incoming) = ep.accept().await {
        // Discard invalid or stalled handshakes without consuming the invitation.
        if let Ok(Some(peer)) =
            timeout(Duration::from_secs(12), authenticate(incoming, &token)).await
        {
            ep.set_alpns(Vec::new());
            return Ok(peer);
        }
    }
    Err("Host stopped")
}

async fn authenticate(incoming: Incoming, token: &Token) -> Option<Peer> {
    let conn = incoming.await.ok()?;
    let (mut send, mut recv) = conn.accept_bi().await.ok()?;
    let mut proof = [0u8; 24];
    recv.read_exact(&mut proof).await.ok()?;
    if !bool::from(token.ct_eq(&proof)) {
        conn.close(1u32.into(), b"invalid invite");
        return None;
    }
    send.write_all(&[1]).await.ok()?;
    Some(Peer { conn, send, recv })
}

impl Peer {
    async fn exchange(mut self, ui: &Inbox, mut outgoing: mpsc::Receiver<Vec<u8>>) -> Result<()> {
        ui.post(Notice::Connected)?;
        // Keep the two stream halves independent. Cancelling read_exact on
        // each outbound point could lose a partially received frame.
        let result = tokio::select! {
            result = receive(&mut self.recv, ui) => result,
            result = async {
                let mut frame = [0u8; MAX_FRAME + 1];
                while let Some(data) = outgoing.recv().await {
                    frame[0] = data.len() as u8;
                    frame[1..=data.len()].copy_from_slice(&data);
                    timeout(Duration::from_secs(5), self.send.write_all(&frame[..=data.len()]))
                        .await.map_err(|_| "Connection stalled")?.map_err(|_| DISCONNECTED)?;
                }
                Ok(())
            } => result,
        };
        self.conn.close(0u32.into(), b"bye");
        result
    }
}

async fn receive(recv: &mut RecvStream, ui: &Inbox) -> Result<()> {
    let mut second = Instant::now();
    let mut count = 0;
    loop {
        let mut size = [0u8; 1];
        recv.read_exact(&mut size).await.map_err(|_| DISCONNECTED)?;
        if !(1..=MAX_FRAME).contains(&(size[0] as usize)) {
            return Err("Invalid drawing data");
        }
        if second.elapsed() >= Duration::from_secs(1) {
            second = Instant::now();
            count = 0;
        }
        count += 1;
        if count > 2048 {
            return Err("Too many drawing updates");
        }
        let mut data = vec![0; size[0] as usize];
        recv.read_exact(&mut data).await.map_err(|_| DISCONNECTED)?;
        ui.post(Notice::Data(data))?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_internet_code_keeps_both_identities_and_only_known_relays() {
        let urls = default_relay_map().urls::<Vec<_>>();
        let first =
            EndpointAddr::new(iroh::SecretKey::generate().public()).with_relay_url(urls[0].clone());
        let other =
            EndpointAddr::new(iroh::SecretKey::generate().public()).with_relay_url(urls[1].clone());
        let key = rand::random();
        let code = internet_code(&key, &first, Some(&other)).unwrap();
        assert!(code.starts_with(INTERNET) && code.len() < 500);
        assert!(
            code.strip_prefix(INTERNET)
                .unwrap()
                .chars()
                .all(|c| c.is_ascii_alphanumeric())
        );
        let copied = format!(" ```\n{code}\n``` ");
        let parsed = parse_invite(&copied).unwrap();
        assert_eq!(parsed.host, first);
        assert_eq!(parsed.backup, Some(other));
        assert!(parsed.token == key);
        assert!(parse_invite(&format!("{code}junk")).is_none());
        let mut data = BASE32_NOPAD
            .decode(code.strip_prefix(INTERNET).unwrap().as_bytes())
            .unwrap();
        *data.last_mut().unwrap() = b'x';
        assert!(parse_invite(&format!("{INTERNET}{}", BASE32_NOPAD.encode(&data))).is_none());
        assert!(parse_invite(&internet_code(&key, &first, Some(&first)).unwrap()).is_none());
        assert!(
            parse_invite(&internet_code(&key, &first, None).unwrap())
                .unwrap()
                .backup
                .is_none()
        );
    }

    #[test]
    fn invite_only_accepts_known_relays_or_private_ipv4() {
        let id = iroh::SecretKey::generate().public();
        let code = |kind: u8, route: &[u8]| {
            let mut data = id.as_bytes().to_vec();
            data.extend([2u8; 24]);
            data.push(kind);
            data.extend(route);
            format!("{PREFIX}{}", BASE64URL_NOPAD.encode(&data))
        };
        let relay = default_relay_map().urls::<Vec<_>>().pop().unwrap();
        let invite = parse_invite(&code(b'R', relay.as_str().as_bytes())).unwrap();
        assert_eq!(invite.host.id, id);
        assert_eq!(invite.host.relay_urls().next(), Some(&relay));
        assert_eq!(invite.token, [2; 24]);
        let lan = parse_invite(&code(b'L', &[192, 168, 1, 123, 5, 0])).unwrap();
        assert_eq!(
            lan.host.ip_addrs().next(),
            Some(&"192.168.1.123:1280".parse().unwrap())
        );
        assert!(parse_invite(&code(b'R', b"https://example.org/")).is_none());
        assert!(parse_invite(&code(b'L', &[127, 0, 0, 1, 5, 0])).is_none());
        assert!(parse_invite(&code(b'L', &[192, 168, 0, 1, 0, 80])).is_none());
        assert!(parse_invite(&code(b'L', &[192, 168, 0])).is_none());
        assert!(parse_invite(&code(b'L', &[0; 600])).is_none());
        assert!(parse_invite("SV1-").is_none());
    }

    async fn local_endpoint(host: bool) -> Endpoint {
        builder(host, RelayMode::Disabled)
            .clear_ip_transports()
            .bind_addr("127.0.0.1:0")
            .unwrap()
            .bind()
            .await
            .unwrap()
    }

    // Real relay test. Neither endpoint can use direct UDP, even when both
    // run on the same PC, so a loopback path cannot hide a relay failure.
    #[tokio::test(flavor = "current_thread")]
    #[ignore = "uses the public relay with direct connections disabled"]
    async fn relay_only_round_trip() {
        if std::env::var_os("SIDEVIEW_PAIR_TEST").is_none() {
            return;
        }
        let start = Instant::now();
        let host = builder(true, RelayMode::Default)
            .clear_ip_transports()
            .bind()
            .await
            .unwrap();
        assert!(host.bound_sockets().is_empty());
        timeout(Duration::from_secs(18), host.online())
            .await
            .expect("relay-only host failed to register");
        let key = rand::random::<Token>();
        let selected = host
            .home_relay_status()
            .get()
            .into_iter()
            .find(|s| s.is_connected())
            .unwrap()
            .url()
            .clone();
        let addr = EndpointAddr::new(host.id()).with_relay_url(selected);
        let code = internet_code(&key, &addr, None).unwrap();
        let invite = parse_invite(&code).unwrap();
        let relay = invite.host.relay_urls().next().unwrap().clone();
        println!("Host online via {relay} in {:?}", start.elapsed());
        let second = default_relay_map()
            .urls::<Vec<_>>()
            .into_iter()
            .find(|url| *url != relay)
            .unwrap();
        let guest = builder(false, RelayMode::custom([second.clone()]))
            .clear_ip_transports()
            .bind()
            .await
            .unwrap();
        assert!(guest.bound_sockets().is_empty());
        timeout(Duration::from_secs(18), guest.online())
            .await
            .expect("guest relay registration failed");
        println!("Guest online via {second} in {:?}", start.elapsed());
        timeout(Duration::from_secs(25), async {
            let (mut a, mut b) =
                tokio::try_join!(accept(&host, key), connect(&guest, invite)).unwrap();
            println!("Paired after {:?}", start.elapsed());
            round_trip(&mut a, &mut b).await;
        })
        .await
        .expect("relay-only exchange timed out");
        tokio::join!(host.close(), guest.close());
    }

    async fn round_trip(from: &mut Peer, to: &mut Peer) {
        from.send.write_all(b"ping").await.unwrap();
        let mut buf = [0; 4];
        to.recv.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"ping");
        to.send.write_all(b"pong").await.unwrap();
        from.recv.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"pong");
    }

    #[tokio::test(flavor = "current_thread")]
    #[ignore = "uses public relays to verify an invite with a lost primary route"]
    async fn recovers_when_primary_is_unreachable() {
        if std::env::var_os("SIDEVIEW_PAIR_TEST").is_none() {
            return;
        }
        let first = listener(None, false).await.unwrap();
        let spare = listener(first.addr.relay_urls().next(), true)
            .await
            .unwrap();
        assert!(spare.ep.bound_sockets().is_empty());
        let key = rand::random();
        let code = internet_code(&key, &first.addr, Some(&spare.addr)).unwrap();
        let expected = spare.ep.id();
        first.ep.close().await;
        let inbox = Inbox {
            hwnd: 0,
            queue: Mutex::default(),
        };
        let start = Instant::now();
        timeout(Duration::from_secs(34), async {
            let ((host, mut a), (guest, mut b)) = tokio::try_join!(
                accept_routes(first, Some(spare), key),
                pair(Action::Join(code), &inbox)
            )
            .unwrap();
            assert_eq!(host.id(), expected);
            assert!(guest.bound_sockets().is_empty());
            round_trip(&mut a, &mut b).await;
            println!(
                "Recovered using only the backup relay in {:?}",
                start.elapsed()
            );
            tokio::join!(host.close(), guest.close());
        })
        .await
        .expect("backup timed out");
    }

    fn next(link: &Link) -> Notice {
        let start = Instant::now();
        loop {
            if let Some(notice) = link.poll() {
                if let Notice::Progress(_) = notice {
                    continue;
                }
                if let Notice::Closed(reason) = notice {
                    panic!("{reason}");
                }
                return notice;
            }
            assert!(
                start.elapsed() < Duration::from_secs(60),
                "pairing timed out"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    #[ignore = "requires SIDEVIEW_PAIR_TEST and public relay access"]
    fn reconnect_after_restarting_both_clients() {
        if std::env::var_os("SIDEVIEW_PAIR_TEST").is_none() {
            return;
        }
        let hwnd = std::ptr::null_mut();
        let password = Zeroizing::new(format!("test-{}", rand::random::<u64>()));
        let a = Link::setup(hwnd, "B".into(), password.clone(), None);
        let Notice::Invite(code) = next(&a) else {
            panic!("missing setup code")
        };
        assert!(code.starts_with(SETUP) && parse_invite(&code).is_none());
        let b = Link::setup(hwnd, "A".into(), password, Some(code));
        let restore = |link: &Link| {
            let Notice::Remember(profile) = next(link) else {
                panic!("missing saved friend")
            };
            assert!(matches!(next(link), Notice::Connected));
            let dir = std::env::temp_dir().join(format!("sideview-pair-{}", rand::random::<u64>()));
            crate::profiles::save(&dir, &[profile]).unwrap();
            let saved = crate::profiles::load(&dir).unwrap().pop().unwrap();
            std::fs::remove_file(dir.join("friends.dat")).unwrap();
            std::fs::remove_dir(dir).unwrap();
            saved
        };
        let first = restore(&a);
        let second = restore(&b);
        drop((a, b));
        std::thread::sleep(Duration::from_secs(1));
        let host = Link::reconnect(hwnd, second, true);
        let started = Instant::now();
        loop {
            if let Some(notice) = host.poll() {
                match notice {
                    Notice::Waiting => break,
                    Notice::Closed(reason) => panic!("{reason}"),
                    _ => {}
                }
            }
            assert!(started.elapsed() < Duration::from_secs(25));
            std::thread::sleep(Duration::from_millis(10));
        }
        let guest = Link::reconnect(hwnd, first, false);
        assert!(matches!(next(&guest), Notice::Connected));
        assert!(matches!(next(&host), Notice::Connected));
        for (sender, receiver) in [(&host, &guest), (&guest, &host)] {
            let bytes = crate::ink::Event::Clear.packet(1);
            assert!(sender.send(bytes.clone()));
            assert!(matches!(next(receiver),Notice::Data(received) if received==bytes));
        }
    }

    /// Opt in separately. This uses the normal rendezvous service with two
    /// ephemeral endpoints on this computer. Nothing goes to another user.
    #[test]
    #[ignore = "requires SIDEVIEW_PAIR_TEST and access to the public rendezvous service"]
    fn pair_two_local_clients() {
        use crate::ink::{Brush, Event};
        if std::env::var_os("SIDEVIEW_PAIR_TEST").is_none() {
            return;
        }
        let host = Link::host(std::ptr::null_mut());
        let code = match next(&host) {
            Notice::Invite(s) => s,
            Notice::InviteLan(_) => panic!("Only LAN available"),
            _ => panic!("Expected an invite"),
        };
        let guest = Link::join(std::ptr::null_mut(), code);
        assert!(matches!(next(&guest), Notice::Connected));
        assert!(matches!(next(&host), Notice::Connected));
        for (sender, receiver) in [(&host, &guest), (&guest, &host)] {
            let events = [
                Event::Begin(Brush::default(), 0.07, 0.2),
                Event::Point(0.7, 0.3),
                Event::End,
                Event::Undo,
                Event::Redo,
                Event::Clear,
            ];
            for (i, event) in events.into_iter().enumerate() {
                assert!(sender.send(event.packet(i as u64 * 8)));
            }
            for (i, event) in events.into_iter().enumerate() {
                let Notice::Data(bytes) = next(receiver) else {
                    panic!("expected a drawing event")
                };
                assert_eq!(Event::from_packet(&bytes), Some((event, i as u64 * 8)));
            }
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn loopback_rejects_wrong_token_and_delivers_both_directions() {
        timeout(Duration::from_secs(15), async {
            let host = local_endpoint(true).await;
            let guest = local_endpoint(false).await;
            let address = host.bound_sockets()[0];
            assert!(address.ip().is_loopback());
            let invite = |token| Invite {
                host: EndpointAddr::new(host.id()).with_ip_addr(address), backup:None,
                token,
            };
            let (a, b) = tokio::join!(accept(&host, [1; 24]), async {
                assert!(connect(&guest, invite([2; 24])).await.is_err());
                connect(&guest, invite([1; 24])).await
            });
            let (a, b) = (a.unwrap(), b.unwrap());
            let inbox = || Inbox { hwnd: 0, queue: Mutex::default() };
            let (left, right) = (inbox(), inbox());
            let (to_right, from_left) = mpsc::channel(4);
            let (to_left, from_right) = mpsc::channel(4);
            tokio::select! {
                status = a.exchange(&left, from_left) => panic!("early host exit: {status:?}"),
                status = b.exchange(&right, from_right) => panic!("early guest exit: {status:?}"),
                _ = async {
                    to_right.send(vec![1; MAX_FRAME]).await.unwrap();
                    to_right.send(vec![3]).await.unwrap();
                    to_left.send(vec![4]).await.unwrap();
                    while left.queue.lock().unwrap().len() < 2 || right.queue.lock().unwrap().len() < 3 {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                    let mut left = left.queue.lock().unwrap();
                    let mut right = right.queue.lock().unwrap();
                    assert!(matches!(left.pop_front(), Some(Notice::Connected)));
                    assert!(matches!(right.pop_front(), Some(Notice::Connected)));
                    assert!(matches!(left.pop_front(), Some(Notice::Data(v)) if v == [4]));
                    assert!(matches!(right.pop_front(), Some(Notice::Data(v)) if v == [1; MAX_FRAME]));
                    assert!(matches!(right.pop_front(), Some(Notice::Data(v)) if v == [3]));
                } => {}
            }
            tokio::join!(host.close(), guest.close());
        }).await.expect("loopback timed out");
    }
}
