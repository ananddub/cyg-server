//! Command-line surface.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};

#[derive(Debug, Parser)]
#[command(name = "cyg", version, about = "Scaffold, run and ship a CYG game")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Scaffold a ready-to-run game project (`cyg init` is the same command).
    #[command(visible_alias = "init")]
    New(NewArgs),
    /// Build, serve and watch: room/predict wasm, generated types and cyg-server (no client dev server).
    Dev(DevArgs),
    /// Release-build room.wasm and predict.wasm (plus the client bundle unless `--no-client`) into one folder.
    Build(BuildArgs),
    /// Check this machine: which `cyg` and `cyg-server` run, Rust / Node, the ports `cyg dev` would use and stale generated files. Exits non-zero on a real problem.
    Doctor(DoctorArgs),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Template {
    /// Authoritative room + Vite client.
    Basic,
    /// A predicted multiplayer starter: one shared `step` the server runs and the browser predicts with (`game.predict.wasm`).
    Predict,
}

#[derive(Debug, Args)]
pub struct NewArgs {
    /// Project name (also the directory created under `--dir`).
    pub name: String,
    #[arg(long, value_enum, default_value = "basic")]
    pub template: Template,
    /// Parent directory to create the project in.
    #[arg(long, default_value = ".")]
    pub dir: PathBuf,
    /// Path to a cyg-server checkout (engine-sdk etc.); defaults to the one this `cyg` was built from.
    #[arg(long)]
    pub sdk_path: Option<PathBuf>,
    /// Depend on `engine-sdk` / `cyg-shared-engine` from this git repository instead of the checkout's path
    /// (the generated manifests then hold no machine-specific path).
    #[arg(long)]
    pub sdk_git: Option<String>,
}

#[derive(Debug, Args)]
pub struct DevArgs {
    /// Project directory (or any directory below it); defaults to the current one.
    #[arg(long, default_value = ".")]
    pub dir: PathBuf,
    /// Game server UDP port.
    #[arg(long)]
    pub port: Option<u16>,
    /// Game server HTTP/WebSocket (matchmaking) port.
    #[arg(long)]
    pub web_port: Option<u16>,
}

#[derive(Debug, Args)]
pub struct DoctorArgs {
    /// Project directory (or any directory below it); defaults to the current one. Outside a project the default ports are checked.
    #[arg(long, default_value = ".")]
    pub dir: PathBuf,
}

#[derive(Debug, Args)]
pub struct BuildArgs {
    /// Project directory (or any directory below it); defaults to the current one.
    #[arg(long, default_value = ".")]
    pub dir: PathBuf,
    /// Output folder (default: `<project>/dist`).
    #[arg(long)]
    pub out: Option<PathBuf>,
    /// Skip bundling the web client (backend/wasm artifacts only).
    #[arg(long)]
    pub no_client: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Cli {
        Cli::try_parse_from(std::iter::once("cyg").chain(args.iter().copied())).expect("parses")
    }

    #[test]
    fn new_defaults_to_basic_in_cwd() {
        let Command::New(a) = parse(&["new", "my-game"]).command else { panic!() };
        assert_eq!((a.name.as_str(), a.template, a.dir.to_str()), ("my-game", Template::Basic, Some(".")));
        assert!(a.sdk_path.is_none());
    }

    #[test]
    fn new_accepts_predict_template() {
        let Command::New(a) = parse(&["new", "g", "--template", "predict"]).command else { panic!() };
        assert_eq!(a.template, Template::Predict);
        assert!(Cli::try_parse_from(["cyg", "new", "g", "--template", "nope"]).is_err());
        assert!(Cli::try_parse_from(["cyg", "new"]).is_err());
    }

    #[test]
    fn dev_flags() {
        let Command::Dev(a) = parse(&["dev"]).command else { panic!() };
        assert_eq!((a.port, a.web_port), (None, None));
        let Command::Dev(a) =
            parse(&["dev", "--dir", "x/y", "--port", "1", "--web-port", "2"]).command
        else {
            panic!()
        };
        assert_eq!((a.dir.to_str(), a.port, a.web_port), (Some("x/y"), Some(1), Some(2)));
        assert!(Cli::try_parse_from(["cyg", "dev", "--port", "70000"]).is_err());
        assert!(Cli::try_parse_from(["cyg", "dev", "--client-port", "1"]).is_err());
    }

    #[test]
    fn build_flags() {
        let Command::Build(a) = parse(&["build", "--dir", "p", "--out", "o"]).command else { panic!() };
        assert_eq!((a.dir.to_str(), a.out.as_deref().and_then(|o| o.to_str())), (Some("p"), Some("o")));
        let Command::Build(a) = parse(&["build"]).command else { panic!() };
        assert!(a.out.is_none() && !a.no_client);
        let Command::Build(a) = parse(&["build", "--no-client"]).command else { panic!() };
        assert!(a.no_client);
    }

    #[test]
    fn unknown_command_is_rejected() {
        assert!(Cli::try_parse_from(["cyg", "frobnicate"]).is_err());
        assert!(Cli::try_parse_from(["cyg"]).is_err());
    }
}
