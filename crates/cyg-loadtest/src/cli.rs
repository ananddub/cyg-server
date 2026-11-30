use std::net::SocketAddr;
use std::path::PathBuf;

use clap::{Parser, ValueEnum};

#[derive(Copy, Clone, Debug, Eq, PartialEq, ValueEnum)]
pub enum Mode {
    Udp,
    Bot,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, ValueEnum)]
pub enum Transport {
    Udp,
    Ws,
    Quic,
    Webrtc,
    All,
}

#[derive(Parser, Debug, Clone)]
#[command(
    name = "cyg-loadtest",
    about = "High-throughput UDP, WS, QUIC & WebRTC load generator for cyg-server"
)]
pub struct Args {
    /// Loadtest mode: udp (raw flood) or bot (HTTP matchmake + transport)
    #[arg(short = 'm', long, value_enum, default_value_t = Mode::Udp)]
    pub mode: Mode,

    /// Transport protocol: udp, ws, quic, webrtc, or all
    #[arg(short = 't', long, value_enum, default_value_t = Transport::Udp)]
    pub transport: Transport,

    /// Target server UDP address (ignored when --self-hosted is set)
    #[arg(short = 'a', long, default_value = "127.0.0.1:7777")]
    pub addr: SocketAddr,

    /// Target server HTTP matchmaking address (used in --mode bot when not --self-hosted)
    #[arg(long, default_value = "127.0.0.1:8080")]
    pub http_addr: SocketAddr,

    /// Room name for bot matchmaking
    #[arg(short = 'r', long, default_value = "relay")]
    pub room: String,

    /// Number of concurrent simulated clients
    #[arg(short = 'c', long, default_value_t = 100)]
    pub clients: usize,

    /// Input packets per second per client
    #[arg(short = 'p', long, default_value_t = 20)]
    pub pps: u64,

    /// Test duration in seconds
    #[arg(short = 'd', long, default_value_t = 10)]
    pub duration: u64,

    /// Send frames with FrameFlags::RELIABLE
    #[arg(long, default_value_t = false)]
    pub reliable: bool,

    /// Also send Opcode::Voice frames alongside Opcode::Input
    #[arg(long, default_value_t = false)]
    pub voice: bool,

    /// Boot an in-process GameHost + MioUdpTransport on 127.0.0.1:0 for instant benchmarking
    #[arg(short = 's', long, default_value_t = false)]
    pub self_hosted: bool,

    /// Optional path to write JSON report (e.g. -j report.json)
    #[arg(short = 'j', long)]
    pub json: Option<PathBuf>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults() {
        let a = Args::parse_from(["cyg-loadtest"]);
        assert_eq!(a.mode, Mode::Udp);
        assert_eq!(a.transport, Transport::Udp);
        assert_eq!(a.clients, 100);
        assert_eq!(a.pps, 20);
        assert_eq!(a.duration, 10);
        assert!(!a.self_hosted && !a.reliable && !a.voice);
        assert!(a.json.is_none());
    }

    #[test]
    fn parses_flags() {
        let a = Args::parse_from([
            "cyg-loadtest", "-m", "bot", "-t", "ws", "-a", "10.0.0.1:9", "-c", "5", "-p", "0",
            "-s", "--reliable", "--voice", "-j", "r.json",
        ]);
        assert_eq!(a.mode, Mode::Bot);
        assert_eq!(a.transport, Transport::Ws);
        assert_eq!(a.addr.port(), 9);
        assert_eq!((a.clients, a.pps), (5, 0));
        assert!(a.self_hosted && a.reliable && a.voice);
        assert_eq!(a.json.unwrap().to_str(), Some("r.json"));
    }

    #[test]
    fn rejects_bad_input() {
        assert!(Args::try_parse_from(["cyg-loadtest", "-t", "nope"]).is_err());
        assert!(Args::try_parse_from(["cyg-loadtest", "-a", "notanaddr"]).is_err());
        assert!(Args::try_parse_from(["cyg-loadtest", "-c", "-1"]).is_err());
    }
}
