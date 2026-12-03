use std::path::{Path, PathBuf};

use anyhow::Result;
use clap::Parser;
use engine_server::GameHost;
use tracing::info;
use tracing_subscriber::EnvFilter;

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[derive(Debug, Parser)]
#[command(name = "cyg-server", version, about = "CYG high-frequency game server")]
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

    /// Public IP announced in WebRTC ICE candidates (servers behind 1:1 NAT / cloud / Docker).
    /// Overrides `control.public_ip` from the config.
    #[arg(long, value_name = "IP")]
    public_ip: Option<std::net::IpAddr>,

    /// Path to the default core `.wasm` room module (auto-cached as blake3 `.cwasm`).
    /// Overrides `wasm_module` from the config when given.
    #[arg(long)]
    wasm: Option<PathBuf>,

    /// Log filter used when `RUST_LOG` is unset
    #[arg(long, default_value = "info")]
    log_level: String,
}

/// `cyg.toml` in the working directory is used when `--config` is not given.
fn config_path(explicit: Option<PathBuf>) -> Option<PathBuf> {
    explicit.or_else(|| {
        let p = PathBuf::from("cyg.toml");
        p.is_file().then_some(p)
    })
}

/// The module to boot: an explicit `--wasm` wins; otherwise `wasm_module` from the config file
/// (relative paths resolve against the config's directory) when that file exists.
fn resolve_wasm(cli_wasm: Option<&Path>, config: Option<&Path>, wasm_module: &Path) -> Option<PathBuf> {
    if let Some(w) = cli_wasm {
        return Some(w.to_path_buf());
    }
    let cfg = config?;
    let path = if wasm_module.is_absolute() {
        wasm_module.to_path_buf()
    } else {
        cfg.parent().unwrap_or(Path::new("")).join(wasm_module)
    };
    path.is_file().then_some(path)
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

    let config_file = config_path(cli.config.clone());
    let mut cfg = engine_config::load_config(config_file.as_deref())?;
    if let Some(port) = cli.port {
        cfg.port = port;
    }
    if let Some(web_port) = cli.web_port {
        cfg.web_port = web_port;
    }
    if let Some(tick_rate) = cli.tick_rate {
        cfg.tick_rate = tick_rate;
    }

    if let Some(ip) = cli.public_ip {
        cfg.control.public_ip = Some(ip.to_string());
    }

    let cfg_wasm_module = cfg.wasm_module.clone();
    let host = GameHost::boot(cfg)?;
    let wasm = resolve_wasm(cli.wasm.as_deref(), config_file.as_deref(), &cfg_wasm_module);
    if let Some(wasm_path) = wasm.as_deref() {
        let bytes = std::fs::read(wasm_path)?;
        let cache_base = wasm_path.with_extension("cwasm");
        unsafe {
            host.wasm
                .compile_or_load_cached("default", &bytes, &cache_base)?;
        }
        host.start_simulation(Some("default".into()));
        info!(path = %wasm_path.display(), "Loaded WASM module (blake3 .cwasm cached)");
    } else {
        host.start_simulation(None);
    }
    info!("🚀 CYG Game Server initialized");
    host.serve_until_shutdown().await?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_wasm_flag_wins() {
        let r = resolve_wasm(Some(Path::new("/x/a.wasm")), Some(Path::new("/p/cyg.toml")), Path::new("game.wasm"));
        assert_eq!(r.as_deref(), Some(Path::new("/x/a.wasm")));
    }

    #[test]
    fn wasm_module_resolves_next_to_the_config() {
        let t = tempfile::tempdir().unwrap();
        std::fs::write(t.path().join("game.wasm"), b"\0asm").unwrap();
        let cfg = t.path().join("cyg.toml");
        assert_eq!(resolve_wasm(None, Some(&cfg), Path::new("game.wasm")), Some(t.path().join("game.wasm")));
        assert_eq!(resolve_wasm(None, Some(&cfg), Path::new("missing.wasm")), None);
        let abs = t.path().join("game.wasm");
        assert_eq!(resolve_wasm(None, Some(&cfg), &abs), Some(abs.clone()));
        assert_eq!(resolve_wasm(None, None, Path::new("game.wasm")), None, "no config, no auto module");
    }

    #[test]
    fn explicit_config_path_is_kept() {
        assert_eq!(config_path(Some(PathBuf::from("a.toml"))), Some(PathBuf::from("a.toml")));
    }
}
