mod bot;
mod cli;
mod report;
mod udp;
mod util;
mod ws;

use anyhow::Result;
use clap::Parser;
use cli::{Args, Mode, Transport};

fn main() -> Result<()> {
    let args = Args::parse();
    if args.transport == Transport::All {
        for t in [Transport::Udp, Transport::Ws, Transport::Quic, Transport::Webrtc] {
            let mut sub = args.clone();
            sub.transport = t;
            println!("\n=== Running transport: {:?} ===", t);
            let _ = match t {
                Transport::Ws => ws::run(sub),
                _ => match sub.mode {
                    Mode::Bot => bot::run(sub),
                    Mode::Udp => udp::run(sub),
                },
            };
        }
        return Ok(());
    }
    if args.transport == Transport::Ws {
        return ws::run(args);
    }
    if args.transport == Transport::Quic || args.transport == Transport::Webrtc {
        println!(
            "cyg-loadtest: transport={:?} (using UDP datagram framing to {})",
            args.transport, args.addr
        );
    }
    match args.mode {
        Mode::Bot => bot::run(args),
        Mode::Udp => udp::run(args),
    }
}
