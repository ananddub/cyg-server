use std::path::PathBuf;

use anyhow::Result;
use clap::Parser;
use engine_server::GameHost;
use tracing::info;

#[derive(Debug, Parser)]
#[command(name = "cyg-server", about = "CYG high-frequency game server")]
struct Cli {
    /// Path to config.toml
    #[arg(short, long)]
    config: Option<PathBuf>,

    /// Override server UDP port
    #[arg(short, long)]
    port: Option<u16>,

    /// Override signaling HTTP/WS port
    #[arg(short, long)]
    web_port: Option<u16>,

    /// Override simulation tick rate (Hz)
    #[arg(short, long)]
    tick_rate: Option<u32>,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt::init();
    let cli = Cli::parse();

    let mut cfg = engine_config::load_config(cli.config.as_deref())?;
    if let Some(port) = cli.port {
        cfg.port = port;
    }
    if let Some(web_port) = cli.web_port {
        cfg.web_port = web_port;
    }
    if let Some(tick_rate) = cli.tick_rate {
        cfg.tick_rate = tick_rate;
    }

    let host = GameHost::boot(cfg)?;
    host.start_simulation(None);
    info!("🚀 CYG Game Server initialized");
    host.serve_until_shutdown().await?;

    Ok(())
}
