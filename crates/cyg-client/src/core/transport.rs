//! The native connection, over UDP or WebSocket. [`ClientState::join_udp`] and
//! [`ClientState::join_ws`] let the session drive it: joining, noticing a dead
//! link, reconnecting and leaving all happen inside [`ClientState::poll_net`].
//! [`ClientState::connect_udp`] only opens a socket.

use std::io;
use std::net::SocketAddr;

use cyg_wire::WriteExt;
use engine_webrtc_protocol::{FragmentAssembler, FrameFlags, ReliableUdpState};

use super::{ClientEvent, ClientState};
use crate::net::UdpTransport;
use crate::session::{
    Action, CLOSE_ABNORMAL, CLOSE_CONSENTED, CLOSE_NORMAL, HEARTBEAT_NONCE, Heartbeat,
    ReconnectPolicy, Session,
};
#[cfg(feature = "ws")]
use crate::websocket::WsTransport;

/// How long a consented leave waits for the server to acknowledge it.
const LEAVE_LINGER_MS: u64 = 1_000;

/// The open connection.
pub(super) enum Socket {
    Udp(Box<UdpTransport>),
    #[cfg(feature = "ws")]
    Ws(Box<WsTransport>),
}

impl Socket {
    fn udp(transport: UdpTransport) -> Self {
        Self::Udp(Box::new(transport))
    }

    fn send(&mut self, state: &mut ClientState, packet: &[u8]) -> bool {
        match self {
            Self::Udp(udp) => udp.send_packet(state, packet).is_ok(),
            #[cfg(feature = "ws")]
            Self::Ws(ws) => ws.send(packet),
        }
    }

    /// Send the goodbye of a consented leave; `false` if nobody can hear it.
    fn say_goodbye(&mut self, state: &mut ClientState) -> bool {
        match self {
            Self::Udp(udp) => {
                let packet = state.encode_leave();
                udp.send_packet(state, &packet).is_ok()
            }
            #[cfg(feature = "ws")]
            Self::Ws(ws) => ws.close(CLOSE_CONSENTED as u16),
        }
    }

    fn poll(&mut self, state: &mut ClientState) -> usize {
        match self {
            Self::Udp(udp) => udp.poll(state),
            #[cfg(feature = "ws")]
            Self::Ws(ws) => ws.poll(state),
        }
    }

    fn take_received(&mut self) -> bool {
        match self {
            Self::Udp(udp) => udp.take_received(),
            #[cfg(feature = "ws")]
            Self::Ws(ws) => ws.take_received(),
        }
    }

    /// The code with which the server, or the network, ended the connection.
    fn take_close_notice(&mut self) -> Option<u16> {
        match self {
            Self::Udp(udp) => udp.take_close_notice(),
            #[cfg(feature = "ws")]
            Self::Ws(ws) => ws.take_close_notice(),
        }
    }

    /// Whether a leave needs no further waiting. A WebSocket is done only once
    /// the server answers the close, which arrives as a close notice.
    fn leave_delivered(&self, link: &ReliableUdpState) -> bool {
        match self {
            Self::Udp(_) => link.in_flight_count() == 0 && link.backlog_count() == 0,
            #[cfg(feature = "ws")]
            Self::Ws(_) => false,
        }
    }
}

/// How to open another connection to the same seat.
enum Target {
    Udp {
        /// Already resolved: a lookup inside `poll_net` could stall the caller.
        address: SocketAddr,
        /// Empty when encrypted: the credential holds the seat.
        token: String,
        /// The credential of an encrypted connection.
        credential: Option<String>,
    },
    /// The URL carries the seat token.
    #[cfg(feature = "ws")]
    Ws { url: String },
}

/// Where the session reconnects to, and a leave it is still delivering.
pub(super) struct Remote {
    target: Target,
    /// How long to wait for a UDP seat before asking again, and when to do so.
    ask_every: u64,
    ask_at: u64,
    /// When to stop waiting for the leave to be acknowledged.
    leaving_until: Option<u64>,
}

impl ClientState {
    /// Open a UDP socket to `addr` without joining. The caller handles the rest.
    pub fn connect_udp(&mut self, addr: &str) -> Result<(), io::Error> {
        let udp = UdpTransport::connect(addr)?;
        self.start_over(Socket::udp(udp));
        Ok(())
    }

    /// Join the room at `addr` over UDP with a matchmaking seat token, and keep
    /// the seat: [`Self::poll_net`] pings the server, and reconnects as `policy`
    /// says if it falls silent. Watch for `Joined`, `Dropped`, `Reconnected`,
    /// `AttemptFailed` and `Left` events.
    pub fn join_udp(
        &mut self,
        addr: &str,
        seat_token: &str,
        policy: ReconnectPolicy,
        heartbeat: Heartbeat,
    ) -> Result<(), io::Error> {
        let udp = UdpTransport::connect(addr)?;
        self.join_over(udp, seat_token, None, policy, heartbeat);
        Ok(())
    }

    /// [`Self::join_udp`], encrypted: `credential` is the reservation's
    /// `udpCredential`, which should have been fetched over HTTPS.
    pub fn join_udp_secure(
        &mut self,
        addr: &str,
        credential: &str,
        policy: ReconnectPolicy,
        heartbeat: Heartbeat,
    ) -> Result<(), io::Error> {
        let udp = UdpTransport::connect_secure(addr, credential)?;
        self.join_over(udp, "", Some(credential.to_owned()), policy, heartbeat);
        Ok(())
    }

    fn join_over(
        &mut self,
        udp: UdpTransport,
        token: &str,
        credential: Option<String>,
        policy: ReconnectPolicy,
        heartbeat: Heartbeat,
    ) {
        let target = Target::Udp {
            address: udp.remote_addr(),
            token: token.to_owned(),
            credential,
        };
        self.start_over(Socket::udp(udp));
        self.start_session(target, policy, heartbeat);
        self.join_net(token);
    }

    /// Like [`Self::join_udp`] over a WebSocket. `url` is the seat's address with
    /// its token, as [`crate::matchmake::seat_url`] builds it. Returns without
    /// waiting for the connection.
    #[cfg(feature = "ws")]
    pub fn join_ws(
        &mut self,
        url: &str,
        policy: ReconnectPolicy,
        heartbeat: Heartbeat,
    ) -> Result<(), io::Error> {
        let socket = Socket::Ws(Box::new(WsTransport::connect_trusting(
            url,
            self.trusted_roots(),
        )?));
        self.start_over(socket);
        let target = Target::Ws {
            url: url.to_owned(),
        };
        self.start_session(target, policy, heartbeat);
        Ok(())
    }

    /// Also accept `wss://` servers certified by the PEM certificates in `pem`,
    /// such as a private authority or a self-signed certificate. Returns `false`
    /// if it holds no usable certificate.
    #[cfg(feature = "tls")]
    pub fn trust_certificate(&mut self, pem: &[u8]) -> bool {
        use rustls::pki_types::CertificateDer;
        use rustls::pki_types::pem::PemObject;
        let Ok(certificates) = CertificateDer::pem_slice_iter(pem).collect::<Result<Vec<_>, _>>()
        else {
            return false;
        };
        let mut check = rustls::RootCertStore::empty();
        if certificates.is_empty() || certificates.iter().any(|c| check.add(c.clone()).is_err()) {
            return false;
        }
        self.trusted
            .extend(certificates.iter().map(|c| c.as_ref().to_vec()));
        true
    }

    #[cfg(feature = "ws")]
    fn trusted_roots(&self) -> &[Vec<u8>] {
        #[cfg(feature = "tls")]
        return &self.trusted;
        #[cfg(not(feature = "tls"))]
        &[]
    }

    /// Close the connection at once, telling nobody.
    pub fn disconnect(&mut self) {
        self.socket = None;
        self.remote = None;
        self.session = Session::default();
    }

    /// Send an input. While reconnecting, reliable inputs wait for the new
    /// connection and unreliable ones are discarded.
    pub fn send_input_net(&mut self, reliable: bool, tick: u32, payload: &[u8]) -> bool {
        let pkt = self.encode_input(reliable, tick, payload);
        self.send_or_hold(&pkt)
    }

    pub fn send_msg_net(&mut self, kind: &str, payload: &[u8]) -> bool {
        let pkt = self.encode_message(kind, payload);
        self.send_or_hold(&pkt)
    }

    /// [`Self::command`] and send it, returning its number. `None` while not
    /// seated, when the command is not recorded: it could only arrive too late.
    pub fn send_command_net(&mut self, data: &[u8]) -> Option<u32> {
        if self.session.is_holding() {
            return None;
        }
        let frame = self.command(data)?;
        self.send_net(&frame).then(|| self.last_command())
    }

    /// [`Self::send_command_net`], applied to the prediction at once (see
    /// [`Self::predict`]).
    pub fn send_predicted_command_net(
        &mut self,
        data: &[u8],
        step: impl FnMut(&mut [f32], &[u8]),
    ) -> Option<u32> {
        if self.session.is_holding() {
            return None;
        }
        let frame = self.predicted_command(data, step)?;
        self.send_net(&frame).then(|| self.last_command())
    }

    /// Send an already encoded frame, for example from [`Self::encode_ping`].
    pub fn send_packet_net(&mut self, packet: &[u8]) -> bool {
        self.send_or_hold(packet)
    }

    /// Leave the room on purpose; poll afterwards so the farewell is delivered.
    /// After a `join_*` call a `Left` event follows.
    pub fn leave_net(&mut self) -> bool {
        if self.remote.is_none() {
            let pkt = self.encode_leave();
            return self.send_net(&pkt);
        }
        self.session.leave(true);
        let now = self.now_ms();
        self.drive_session(now);
        true
    }

    /// Present a matchmaking seat token over UDP before sending inputs.
    pub fn join_net(&mut self, seat_token: &str) -> bool {
        let pkt = self.encode_join(seat_token);
        self.send_net(&pkt)
    }

    /// Receive, acknowledge and retransmit; call it every frame. Returns the number
    /// of server payloads applied.
    pub fn poll_net(&mut self) -> usize {
        self.set_time(self.clock_now());
        let mut applied = 0;
        // Read before judging the link, so a stalled caller sees what is waiting.
        if let Some(mut socket) = self.socket.take() {
            applied = socket.poll(self);
            let heard = socket.take_received();
            let notice = socket.take_close_notice();
            self.socket = Some(socket);
            let now = self.now_ms();
            if heard {
                self.session.heard(now);
            }
            if let Some(code) = notice {
                self.server_closed(u32::from(code), now);
            }
        }
        if self.remote.is_some() {
            let now = self.now_ms();
            self.drive_session(now);
        }
        if self.session.is_seated()
            && self.socket.is_some()
            && let Some(ping) = self.clock_ping(self.clock_now())
        {
            self.send_net(&ping);
        }
        if self.session.is_seated()
            && self.socket.is_some()
            && let Some(frame) = self.resend_commands(self.clock_now())
        {
            self.send_net(&frame);
        }
        applied
    }

    /// The server's clock in milliseconds now, once known. The local clock is the
    /// one [`Self::poll_net`] uses.
    pub fn server_time_now(&mut self) -> Option<f64> {
        self.server_time(self.clock_now())
    }

    /// [`Self::render_time`] for now, on the clock [`Self::poll_net`] uses.
    pub fn render_time_now(&mut self) -> Option<f64> {
        self.render_time(self.clock_now())
    }

    /// The native transport's local clock, in milliseconds.
    fn clock_now(&self) -> f64 {
        self.epoch.elapsed().as_secs_f64() * 1_000.0
    }

    fn now_ms(&self) -> u64 {
        self.epoch.elapsed().as_millis() as u64
    }

    /// Forget the previous room and use `socket`.
    fn start_over(&mut self, socket: Socket) {
        self.remote = None;
        self.session = Session::default();
        for id in self.entity_ids() {
            self.push_event(ClientEvent::EntityRemoved(id));
        }
        self.reset_state();
        self.replace_socket(socket);
    }

    fn start_session(&mut self, target: Target, policy: ReconnectPolicy, heartbeat: Heartbeat) {
        let now = self.now_ms();
        self.session.set_heartbeat(Some(heartbeat));
        self.session.start(policy, true, now);
        let ask_every = u64::from(heartbeat.interval_ms);
        self.remote = Some(Remote {
            target,
            ask_every,
            ask_at: now.saturating_add(ask_every),
            leaving_until: None,
        });
    }

    /// A new connection has its own sequence numbers and partial messages.
    fn replace_socket(&mut self, socket: Socket) {
        self.socket = Some(socket);
        self.link = ReliableUdpState::new();
        self.fragments = FragmentAssembler::new();
    }

    fn send_net(&mut self, pkt: &[u8]) -> bool {
        let Some(mut socket) = self.socket.take() else {
            return false;
        };
        let sent = socket.send(self, pkt);
        self.socket = Some(socket);
        sent
    }

    fn send_or_hold(&mut self, pkt: &[u8]) -> bool {
        if !self.session.is_holding() {
            return self.send_net(pkt);
        }
        is_reliable(pkt) && self.session.hold(pkt)
    }

    /// The connection ended: the server said so, or the network did.
    fn server_closed(&mut self, code: u32, now: u64) {
        self.socket = None;
        let Some(remote) = self.remote.as_mut() else {
            self.push_event(ClientEvent::Left { code });
            return;
        };
        let leaving = remote.leaving_until.take().is_some();
        let code = if leaving { CLOSE_CONSENTED } else { code };
        self.session.closed(code, now);
    }

    /// Report the link's condition to the session and carry out what it asks.
    fn drive_session(&mut self, now: u64) {
        let leaving_until = self.remote.as_ref().and_then(|r| r.leaving_until);
        if let Some(until) = leaving_until {
            let delivered = self
                .socket
                .as_ref()
                .is_none_or(|s| s.leave_delivered(&self.link));
            if delivered || now >= until || self.link.is_broken() {
                self.end_leave();
                self.session.closed(CLOSE_CONSENTED, now);
            }
        } else if self.socket.is_some() && self.link.is_broken() {
            self.socket = None;
            self.session.closed(CLOSE_ABNORMAL, now);
        }
        self.session_tick(now);
        while let Some(action) = self.session.pop_action() {
            self.perform(action, now);
        }
        self.ask_again(now);
        // A session with nothing left to do is over.
        let over = !self.session.is_holding()
            && self.session.deadline().is_none()
            && self
                .remote
                .as_ref()
                .is_some_and(|r| r.leaving_until.is_none());
        if over {
            self.remote = None;
        }
    }

    fn perform(&mut self, action: Action, now: u64) {
        match action {
            Action::Open => self.reopen(now),
            Action::Abandon => self.socket = None,
            Action::Close { consented } => self.close_socket(consented, now),
            Action::Send(mut frame) => {
                // The frame was numbered for the old connection.
                if is_reliable(&frame) {
                    let seq = self.link.next_tx_seq();
                    (&mut frame[2..4]).put_num(seq);
                }
                self.send_net(&frame);
            }
            Action::Ping => {
                let pkt = self.encode_ping(HEARTBEAT_NONCE);
                self.send_net(&pkt);
            }
            // The `Joined` event has already announced the seat.
            Action::Joined => {}
            Action::Reconnected => self.push_event(ClientEvent::Reconnected),
            Action::Dropped { code } => {
                self.socket = None;
                self.push_event(ClientEvent::Dropped { code });
            }
            Action::AttemptFailed { code } => {
                self.socket = None;
                self.push_event(ClientEvent::AttemptFailed { code });
            }
            Action::Left { code } => {
                self.end_leave();
                self.push_event(ClientEvent::Left { code });
            }
        }
    }

    /// Say goodbye if it is consented and there is someone to tell, and report the
    /// connection closed once that is done.
    fn close_socket(&mut self, consented: bool, now: u64) {
        let mut telling = false;
        if consented && let Some(mut socket) = self.socket.take() {
            telling = socket.say_goodbye(self);
            self.socket = Some(socket);
        }
        match self.remote.as_mut() {
            Some(remote) if telling => {
                remote.leaving_until = Some(now.saturating_add(LEAVE_LINGER_MS));
            }
            _ => {
                self.socket = None;
                let code = if consented {
                    CLOSE_CONSENTED
                } else {
                    CLOSE_NORMAL
                };
                self.session.closed(code, now);
            }
        }
    }

    /// The server acknowledges a UDP join it cannot honour yet, for example while
    /// it still counts the lost connection, so one request is not enough. Over a
    /// WebSocket the server answers or closes.
    fn ask_again(&mut self, now: u64) {
        if self.socket.is_none() || !self.session.is_awaiting_seat() {
            return;
        }
        let Some(remote) = self.remote.as_mut() else {
            return;
        };
        if now < remote.ask_at {
            return;
        }
        remote.ask_at = now.saturating_add(remote.ask_every);
        #[allow(irrefutable_let_patterns)] // without the `ws` feature
        if let Target::Udp { token, .. } = &remote.target {
            let token = token.clone();
            self.join_net(&token);
        }
    }

    fn end_leave(&mut self) {
        self.socket = None;
        if let Some(remote) = self.remote.as_mut() {
            remote.leaving_until = None;
        }
    }

    /// A fresh connection for a reconnection attempt.
    fn reopen(&mut self, now: u64) {
        #[cfg(feature = "ws")]
        let roots = self.trusted_roots().to_vec();
        let Some(remote) = self.remote.as_mut() else {
            return;
        };
        remote.ask_at = now.saturating_add(remote.ask_every);
        let opened = match &remote.target {
            Target::Udp {
                address,
                token,
                credential,
            } => {
                let address = address.to_string();
                match credential {
                    Some(credential) => UdpTransport::connect_secure(&address, credential),
                    None => UdpTransport::connect(&address),
                }
                .map(|udp| (Socket::udp(udp), Some(token.clone())))
            }
            #[cfg(feature = "ws")]
            Target::Ws { url } => WsTransport::connect_trusting(url, &roots)
                .map(|ws| (Socket::Ws(Box::new(ws)), None)),
        };
        match opened {
            Ok((socket, token)) => {
                self.replace_socket(socket);
                if let Some(token) = token {
                    self.join_net(&token);
                }
            }
            Err(_) => self.session.closed(CLOSE_ABNORMAL, now),
        }
    }
}

fn is_reliable(frame: &[u8]) -> bool {
    frame.len() >= 8 && frame[1] & FrameFlags::RELIABLE.bits() != 0
}
