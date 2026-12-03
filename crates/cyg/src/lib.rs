//! `cyg`: scaffold (`new`), run (`dev`) and ship (`build`) a CYG game with zero config.
//!
//! A project is a directory holding a `cyg.toml` (the server config, plus an optional `[cli]`
//! table) and, by convention, `room/` (the authoritative wasm room; or a single root crate producing `game.wasm`), `predict/` (the optional
//! browser prediction wasm) and `client/` (an optional web client; `cyg dev` never runs it). Everything is discovered; nothing needs
//! to be configured.

pub mod builder;
pub mod cli;
pub mod config;
pub mod dev;
pub mod discover;
pub mod doctor;
pub mod dts;
pub mod ports;
pub mod scaffold;
pub mod server;
pub mod stale;
pub mod tsgen;
pub mod wasm;
pub mod watch;

use std::ffi::OsString;

use anyhow::Result;
use clap::Parser;

pub use cli::{Cli, Command, Template};

/// Parse `args` and run the selected command.
pub fn run<I, T>(args: I) -> Result<()>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let cli = Cli::parse_from(args);
    match cli.command {
        Command::New(a) => {
            let dir = scaffold::create(&a)?;
            println!("created {}", dir.display());
            println!("\n{}", dev::next_steps_after_new(&dir, dir.join("client").is_dir()));
            Ok(())
        }
        Command::Dev(a) => dev::run(&a),
        Command::Doctor(a) => doctor::run(&a),
        Command::Build(a) => {
            let out = builder::build_project(&a)?;
            println!("\nbuilt -> {}", out.display());
            Ok(())
        }
    }
}
