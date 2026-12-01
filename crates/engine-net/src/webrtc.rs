//! Sans-I/O WebRTC session wrapper around `str0m` for DataChannel transport.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::time::Instant;

use str0m::change::SdpOffer;
use str0m::channel::ChannelId;
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, Input, Output, Rtc};

use crate::error::NetError;

/// How often a peer reports its statistics, round trip included.
use engine_constants::net::NET_STATS_INTERVAL as STATS_INTERVAL;

/// The address to advertise as an ICE candidate for a socket bound to `bound`.
///
/// A wildcard bind is not a usable candidate, so it is replaced by the address of
/// the default outbound interface (loopback if there is none).
pub fn candidate_addr(bound: SocketAddr) -> SocketAddr {
    if !bound.ip().is_unspecified() {
        return bound;
    }
    let (any, probe, fallback): (IpAddr, IpAddr, IpAddr) = if bound.is_ipv4() {
        (
            Ipv4Addr::UNSPECIFIED.into(),
            Ipv4Addr::new(192, 0, 2, 1).into(),
            Ipv4Addr::LOCALHOST.into(),
        )
    } else {
        (
            Ipv6Addr::UNSPECIFIED.into(),
            Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1).into(),
            Ipv6Addr::LOCALHOST.into(),
        )
    };
    // Connecting a UDP socket only selects a route; nothing is transmitted.
    let ip = UdpSocket::bind((any, 0))
        .and_then(|socket| {
            socket.connect((probe, 9))?;
            socket.local_addr()
        })
        .map(|addr| addr.ip())
        .ok()
        .filter(|ip| !ip.is_unspecified())
        .unwrap_or(fallback);
    SocketAddr::new(ip, bound.port())
}

/// ICE host candidate addresses for a socket bound to `bound`: the local one, plus
/// the same port on `public_ip` when the server sits behind 1:1 NAT.
pub fn announced_candidates(bound: SocketAddr, public_ip: Option<IpAddr>) -> Vec<SocketAddr> {
    let local = candidate_addr(bound);
    let mut out = vec![local];
    if let Some(ip) = public_ip {
        let public = SocketAddr::new(ip, local.port());
        if public != local {
            out.push(public);
        }
    }
    out
}

/// Wraps a single peer's `str0m::Rtc` state machine (zero callbacks, deterministic polling).
pub struct WebRtcPeer {
    pub rtc: Rtc,
    pub reliable_chan: Option<ChannelId>,
    pub unreliable_chan: Option<ChannelId>,
}

impl WebRtcPeer {
    /// Create a WebRTC peer from a client's SDP offer, returning `(Self, answer_sdp)`.
    pub fn from_offer(
        offer_sdp: &str,
        local_candidates: &[SocketAddr],
    ) -> Result<(Self, String), NetError> {
        let offer = SdpOffer::from_sdp_string(offer_sdp)
            .map_err(|e| NetError::WebRtc(format!("invalid SDP offer: {e:?}")))?;
        let now = Instant::now();
        let mut rtc = Rtc::builder()
            .set_stats_interval(Some(STATS_INTERVAL))
            .build(now);

        for &addr in local_candidates {
            if let Ok(cand) = Candidate::host(candidate_addr(addr), "udp") {
                let _ = rtc.add_local_candidate(cand);
            }
        }

        let answer = rtc
            .sdp_api()
            .accept_offer(offer)
            .map_err(|e| NetError::WebRtc(format!("accept_offer failed: {e:?}")))?;

        Ok((
            Self {
                rtc,
                reliable_chan: None,
                unreliable_chan: None,
            },
            answer.to_sdp_string(),
        ))
    }

    pub fn add_remote_candidate(&mut self, cand_str: &str) -> Result<(), NetError> {
        let trimmed = cand_str.trim().trim_start_matches("a=").trim();
        let cand = Candidate::from_sdp_string(trimmed)
            .map_err(|e| NetError::WebRtc(format!("invalid ICE candidate: {e:?}")))?;
        self.rtc.add_remote_candidate(cand);
        Ok(())
    }

    pub fn handle_timeout(&mut self, now: Instant) -> Result<(), NetError> {
        self.rtc
            .handle_input(Input::Timeout(now))
            .map_err(|e| NetError::WebRtc(format!("timeout input failed: {e:?}")))
    }

    /// Check if this `str0m` peer owns the incoming STUN/DTLS packet and process it.
    pub fn accepts_and_handle(
        &mut self,
        from: SocketAddr,
        local: SocketAddr,
        packet: &[u8],
        now: Instant,
    ) -> Result<bool, NetError> {
        let Ok(recv) = Receive::new(Protocol::Udp, from, local, packet) else {
            return Ok(false);
        };
        let input = Input::Receive(now, recv);
        if !self.rtc.accepts(&input) {
            return Ok(false);
        }
        self.rtc
            .handle_input(input)
            .map_err(|e| NetError::WebRtc(format!("handle_input failed: {e:?}")))?;
        Ok(true)
    }

    /// Poll pending `str0m` outputs, updating channel IDs on `ChannelOpen` events.
    pub fn poll_once(&mut self) -> Result<Output, NetError> {
        let out = self
            .rtc
            .poll_output()
            .map_err(|e| NetError::WebRtc(format!("poll_output failed: {e:?}")))?;
        if let Output::Event(Event::ChannelOpen(cid, ref label)) = out {
            if label.contains("unreliable") {
                self.unreliable_chan = Some(cid);
            } else {
                self.reliable_chan = Some(cid);
            }
        }
        Ok(out)
    }

    pub fn send_data(&mut self, reliable: bool, payload: &[u8]) -> Result<bool, NetError> {
        let cid = if reliable {
            self.reliable_chan
        } else {
            self.unreliable_chan.or(self.reliable_chan)
        };
        let Some(cid) = cid else {
            return Ok(false);
        };
        if let Some(mut chan) = self.rtc.channel(cid) {
            chan.write(true, payload)
                .map_err(|e| NetError::WebRtc(format!("channel write failed: {e:?}")))?;
            return Ok(true);
        }
        Ok(false)
    }
}
