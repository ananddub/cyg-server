//! Encrypted raw UDP.
//!
//! Matchmaking, over HTTPS, gives a client a [`Credential`]: a random key and a
//! ticket holding that key and the seat token, sealed so that only the server can
//! read it. Neither the key nor the seat token then crosses UDP in the clear.
//!
//! ```text
//! HELLO    [12][version][client random 16][ticket len u16][ticket][mac 32]
//! WELCOME  [13][client random 16][server random 16][mac 32]
//! DATA     [14][counter u64][ChaCha20-Poly1305 of one frame, tag 16]
//! ```
//!
//! Both sides derive a key for each direction from the credential's key and the
//! two randoms, so every connection has its own keys and recorded packets are
//! worthless on a later one. The server takes a client as connected only once a
//! `DATA` packet proves that it saw the `WELCOME`.

use ring::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, Nonce, UnboundKey};
use ring::rand::{SecureRandom, SystemRandom};
use ring::{hkdf, hmac};

pub const SECURE_HELLO: u8 = 12;
pub const SECURE_WELCOME: u8 = 13;
pub const SECURE_DATA: u8 = 14;
/// Bytes a `DATA` packet adds to the frame inside it.
pub const SECURE_OVERHEAD: usize = DATA_HEADER + TAG;

const VERSION: u8 = 1;
const KEY: usize = 32;
const RANDOM: usize = 16;
const MAC: usize = 32;
const TAG: usize = 16;
const NONCE: usize = 12;
const DATA_HEADER: usize = 9;
const HELLO_HEADER: usize = 2 + RANDOM + 2;
const WELCOME_LEN: usize = 1 + 2 * RANDOM + MAC;
/// Longest seat token a ticket carries.
const MAX_TOKEN: usize = 200;
const MAX_TICKET: usize = NONCE + KEY + MAX_TOKEN + TAG;
/// How far behind the newest packet a late one is still accepted.
const REPLAY_WINDOW: u64 = 128;
const TICKET_CONTEXT: &[u8] = b"cyg-udp-ticket";
const HELLO_CONTEXT: &[u8] = b"cyg-udp-hello";
const WELCOME_CONTEXT: &[u8] = b"cyg-udp-welcome";

fn random<const N: usize>() -> Option<[u8; N]> {
    let mut bytes = [0u8; N];
    SystemRandom::new().fill(&mut bytes).ok()?;
    Some(bytes)
}

fn aead(key: &[u8]) -> Option<LessSafeKey> {
    UnboundKey::new(&CHACHA20_POLY1305, key)
        .ok()
        .map(LessSafeKey::new)
}

fn mac(key: &[u8; KEY], context: &[u8], message: &[u8]) -> hmac::Tag {
    let mut signer = hmac::Context::with_key(&hmac::Key::new(hmac::HMAC_SHA256, key));
    signer.update(context);
    signer.update(message);
    signer.sign()
}

/// Whether `packet` ends with the MAC of what precedes it.
fn authentic(key: &[u8; KEY], context: &[u8], packet: &[u8]) -> bool {
    let Some((message, tag)) = packet.split_last_chunk::<MAC>() else {
        return false;
    };
    let mut signed = context.to_vec();
    signed.extend_from_slice(message);
    hmac::verify(&hmac::Key::new(hmac::HMAC_SHA256, key), &signed, tag).is_ok()
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok())
        .collect()
}

/// The server's key for sealing tickets. A new one each start is enough, as the
/// seats it seals do not outlive the server.
#[derive(Clone, Copy)]
pub struct UdpSecret([u8; KEY]);

impl std::fmt::Debug for UdpSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("UdpSecret(..)")
    }
}

/// A client the server answered but has not yet heard from again.
pub struct Accepted {
    pub seat_token: String,
    pub client_random: [u8; RANDOM],
    pub welcome: Vec<u8>,
    pub link: SecureLink,
}

impl UdpSecret {
    /// `None` if the system has no randomness to give.
    pub fn random() -> Option<Self> {
        random().map(Self)
    }

    /// A credential, as text, for the holder of `seat_token`.
    pub fn issue(&self, seat_token: &str) -> Option<String> {
        if seat_token.is_empty() || seat_token.len() > MAX_TOKEN {
            return None;
        }
        let key: [u8; KEY] = random()?;
        let nonce: [u8; NONCE] = random()?;
        let mut sealed = [&key[..], seat_token.as_bytes()].concat();
        aead(&self.0)?
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(TICKET_CONTEXT),
                &mut sealed,
            )
            .ok()?;
        let ticket = [&nonce[..], &sealed].concat();
        Some(format!("{}.{}", to_hex(&ticket), to_hex(&key)))
    }

    /// Answer a `HELLO` made with a credential of ours.
    pub fn accept(&self, hello: &[u8]) -> Option<Accepted> {
        if hello.len() < HELLO_HEADER + MAC || hello[0] != SECURE_HELLO || hello[1] != VERSION {
            return None;
        }
        let client_random: [u8; RANDOM] = hello[2..2 + RANDOM].try_into().ok()?;
        let length = usize::from(u16::from_le_bytes([hello[18], hello[19]]));
        if !(NONCE + KEY + TAG..=MAX_TICKET).contains(&length)
            || hello.len() != HELLO_HEADER + length + MAC
        {
            return None;
        }
        let ticket = &hello[HELLO_HEADER..HELLO_HEADER + length];
        let (nonce, sealed) = ticket.split_first_chunk::<NONCE>()?;
        let mut sealed = sealed.to_vec();
        let opened = aead(&self.0)?
            .open_in_place(
                Nonce::assume_unique_for_key(*nonce),
                Aad::from(TICKET_CONTEXT),
                &mut sealed,
            )
            .ok()?;
        let (key, token) = opened.split_first_chunk::<KEY>()?;
        if !authentic(key, HELLO_CONTEXT, hello) {
            return None;
        }
        let server_random: [u8; RANDOM] = random()?;
        let mut welcome = vec![SECURE_WELCOME];
        welcome.extend_from_slice(&client_random);
        welcome.extend_from_slice(&server_random);
        let tag = mac(key, WELCOME_CONTEXT, &welcome);
        welcome.extend_from_slice(tag.as_ref());
        Some(Accepted {
            seat_token: std::str::from_utf8(token).ok()?.to_owned(),
            client_random,
            welcome,
            link: SecureLink::new(key, &client_random, &server_random, Side::Server)?,
        })
    }
}

/// What a client connects with.
#[derive(Clone)]
pub struct Credential {
    ticket: Vec<u8>,
    key: [u8; KEY],
}

impl Credential {
    /// Read the text [`UdpSecret::issue`] made.
    pub fn parse(text: &str) -> Option<Self> {
        let (ticket, key) = text.split_once('.')?;
        let ticket = from_hex(ticket)?;
        (ticket.len() <= MAX_TICKET).then_some(())?;
        Some(Self {
            ticket,
            key: from_hex(key)?.try_into().ok()?,
        })
    }
}

/// A client's side of one connection attempt.
pub struct ClientHandshake {
    key: [u8; KEY],
    random: [u8; RANDOM],
    hello: Vec<u8>,
}

impl ClientHandshake {
    pub fn new(credential: &Credential) -> Option<Self> {
        let random: [u8; RANDOM] = random()?;
        let mut hello = vec![SECURE_HELLO, VERSION];
        hello.extend_from_slice(&random);
        hello.extend_from_slice(&u16::try_from(credential.ticket.len()).ok()?.to_le_bytes());
        hello.extend_from_slice(&credential.ticket);
        let tag = mac(&credential.key, HELLO_CONTEXT, &hello);
        hello.extend_from_slice(tag.as_ref());
        Some(Self {
            key: credential.key,
            random,
            hello,
        })
    }

    /// The packet to send, again and again until answered.
    pub fn hello(&self) -> &[u8] {
        &self.hello
    }

    /// The connection, if `welcome` is the server's answer to this attempt.
    pub fn finish(&self, welcome: &[u8]) -> Option<SecureLink> {
        if welcome.len() != WELCOME_LEN
            || welcome[0] != SECURE_WELCOME
            || welcome[1..1 + RANDOM] != self.random
            || !authentic(&self.key, WELCOME_CONTEXT, welcome)
        {
            return None;
        }
        let server_random = welcome[1 + RANDOM..1 + 2 * RANDOM].try_into().ok()?;
        SecureLink::new(&self.key, &self.random, server_random, Side::Client)
    }
}

#[derive(Clone, Copy)]
enum Side {
    Client,
    Server,
}

/// Which counters have arrived: the newest, and one bit for each just before it.
#[derive(Default)]
struct ReplayWindow {
    newest: u64,
    seen: u128,
}

impl ReplayWindow {
    fn is_new(&self, counter: u64) -> bool {
        if counter > self.newest {
            return true;
        }
        let age = self.newest - counter;
        counter != 0 && age < REPLAY_WINDOW && self.seen & (1 << age) == 0
    }

    fn mark(&mut self, counter: u64) {
        if counter > self.newest {
            let step = counter - self.newest;
            self.seen = if step < REPLAY_WINDOW {
                self.seen << step
            } else {
                0
            };
            self.newest = counter;
        }
        self.seen |= 1 << (self.newest - counter);
    }
}

/// An established connection: seals what is sent and opens what arrives.
pub struct SecureLink {
    sending: LessSafeKey,
    receiving: LessSafeKey,
    /// The last counter used; none is used twice.
    sent: u64,
    arrived: ReplayWindow,
}

fn nonce(counter: u64) -> Nonce {
    let mut bytes = [0u8; NONCE];
    bytes[4..].copy_from_slice(&counter.to_le_bytes());
    Nonce::assume_unique_for_key(bytes)
}

impl SecureLink {
    fn new(
        key: &[u8; KEY],
        client_random: &[u8; RANDOM],
        server_random: &[u8; RANDOM],
        side: Side,
    ) -> Option<Self> {
        let salt = [&client_random[..], server_random].concat();
        let secret = hkdf::Salt::new(hkdf::HKDF_SHA256, &salt).extract(key);
        let direction = |label: &[u8]| {
            let info = [label];
            let material = secret.expand(&info, &CHACHA20_POLY1305).ok()?;
            Some(LessSafeKey::new(UnboundKey::from(material)))
        };
        let up = direction(b"cyg-udp-to-server")?;
        let down = direction(b"cyg-udp-to-client")?;
        let (sending, receiving) = match side {
            Side::Client => (up, down),
            Side::Server => (down, up),
        };
        Some(Self {
            sending,
            receiving,
            sent: 0,
            arrived: ReplayWindow::default(),
        })
    }

    /// The `DATA` packet carrying `frame`.
    pub fn seal(&mut self, frame: &[u8]) -> Option<Vec<u8>> {
        self.sent = self.sent.checked_add(1)?;
        let mut packet = Vec::with_capacity(frame.len() + SECURE_OVERHEAD);
        packet.push(SECURE_DATA);
        packet.extend_from_slice(&self.sent.to_le_bytes());
        let mut body = frame.to_vec();
        let header: [u8; DATA_HEADER] = packet[..].try_into().ok()?;
        self.sending
            .seal_in_place_append_tag(nonce(self.sent), Aad::from(header), &mut body)
            .ok()?;
        packet.extend_from_slice(&body);
        Some(packet)
    }

    /// The frame inside a `DATA` packet, or `None` if it is forged, damaged or
    /// has arrived before.
    pub fn open(&mut self, packet: &[u8]) -> Option<Vec<u8>> {
        let (header, body) = packet.split_first_chunk::<DATA_HEADER>()?;
        if header[0] != SECURE_DATA {
            return None;
        }
        let counter = u64::from_le_bytes(header[1..].try_into().ok()?);
        if !self.arrived.is_new(counter) {
            return None;
        }
        let mut body = body.to_vec();
        let length = self
            .receiving
            .open_in_place(nonce(counter), Aad::from(*header), &mut body)
            .ok()?
            .len();
        body.truncate(length);
        // Only genuine packets move the window.
        self.arrived.mark(counter);
        Some(body)
    }
}
