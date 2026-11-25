use std::path::PathBuf;

use anyhow::Result;
use clap::Parser;
use engine_server::GameHost;
use tracing::info;
use tracing_subscriber::EnvFilter;

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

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

    /// Path to default WIT Component `.wasm` file (auto-cached as blake3 `.cwasm`)
    #[arg(long)]
    wasm: Option<PathBuf>,

    /// Log level filter (trace, debug, info, warn, error; overridden by RUST_LOG)
    #[arg(long, default_value = "info")]
    log_level: String,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new(cli.log_level.as_str()));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(true)
        .with_thread_names(true)
        .init();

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
    if let Some(wasm_path) = cli.wasm.as_deref() {
        let bytes = std::fs::read(wasm_path)?;
        let cache_base = wasm_path.with_extension("cwasm");
        unsafe {
            host.wasm
                .compile_or_load_cached("default", &bytes, &cache_base)?;
        }
        host.start_simulation(Some("default".into()));
        info!(path = %wasm_path.display(), "Loaded WIT component (blake3 .cwasm cached)");
    } else {
        host.start_simulation(None);
    }
    info!("🚀 CYG Game Server initialized");
    host.serve_until_shutdown().await?;

    Ok(())
}
