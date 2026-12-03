//! Port handling for `cyg dev`: is a port free, who holds it, and which free one to use instead.
//!
//! A port the user did not choose (the server default, or the `cyg.toml` default) that is busy is replaced by the
//! next free one and the choice is printed. A port the user chose (`--port` / `--web-port`, or a `port` / `web_port`
//! key in `cyg.toml`) is never changed: if it is busy `cyg dev` stops and names the process holding it.

use std::net::{TcpListener, UdpSocket};

use anyhow::{Result, bail};

/// Server UDP port when neither a flag nor `cyg.toml` sets one (the `cyg-server` default).
pub const DEFAULT_UDP_PORT: u16 = 8080;
/// HTTP/WebSocket (matchmaking) port default of `cyg-server`.
pub const DEFAULT_WEB_PORT: u16 = 3000;
/// How many ports above the busy one are tried.
const SCAN: u16 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Proto {
    Tcp,
    Udp,
}

impl Proto {
    fn name(self) -> &'static str {
        match self {
            Proto::Tcp => "TCP",
            Proto::Udp => "UDP",
        }
    }
}

/// Which of the server's ports this is (for messages and for the flag to suggest).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Web,
    Udp,
}

impl Kind {
    fn proto(self) -> Proto {
        match self {
            Kind::Web => Proto::Tcp,
            Kind::Udp => Proto::Udp,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Kind::Web => "web port (HTTP/WebSocket matchmaking)",
            Kind::Udp => "game UDP port",
        }
    }
    fn flag(self) -> &'static str {
        match self {
            Kind::Web => "--web-port",
            Kind::Udp => "--port",
        }
    }
    fn key(self) -> &'static str {
        match self {
            Kind::Web => "web_port",
            Kind::Udp => "port",
        }
    }
}

/// The process listening on a port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Holder {
    pub pid: u32,
    pub cmdline: String,
}

/// Can `port` be bound right now (on every interface, which also conflicts with a loopback-only listener)?
pub fn is_free(port: u16, proto: Proto) -> bool {
    match proto {
        Proto::Tcp => TcpListener::bind(("0.0.0.0", port)).is_ok(),
        Proto::Udp => UdpSocket::bind(("0.0.0.0", port)).is_ok(),
    }
}

/// The socket a server on `port` (`kind`) cannot get, if any: the server binds UDP `port`, a WebSocket game listener on
/// TCP `port + 1`, and TCP `web_port`; each port of the pair must differ from `taken`.
pub fn blocked(kind: Kind, port: u16, taken: &[u16], free: &dyn Fn(u16, Proto) -> bool) -> Option<(Proto, u16)> {
    let want: &[(Proto, u16)] = &match kind {
        Kind::Web => [(Proto::Tcp, port), (Proto::Tcp, port)],
        Kind::Udp => [(Proto::Udp, port), (Proto::Tcp, port.saturating_add(1))],
    };
    want.iter().copied().find(|(proto, p)| taken.contains(p) || !free(*p, *proto))
}

/// First port above `busy` the server could use (`blocked` is `None`).
pub fn next_free(busy: u16, blocked: &dyn Fn(u16) -> Option<(Proto, u16)>) -> Option<u16> {
    (1..=SCAN).filter_map(|d| busy.checked_add(d)).find(|p| blocked(*p).is_none())
}

/// A decided port: the number, and whether it replaced a busy default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chosen {
    pub port: u16,
    pub moved_from: Option<u16>,
}

/// Decide the port for `kind`. `wanted` is the port to use; `explicit` says the user chose it (a flag or `cyg.toml`).
/// Pure over `blocked` / `holder` so it is unit-tested.
pub fn choose(
    kind: Kind,
    wanted: u16,
    explicit: bool,
    blocked: &dyn Fn(u16) -> Option<(Proto, u16)>,
    holder: &dyn Fn(Proto, u16) -> Option<Holder>,
) -> Result<Chosen> {
    let Some((proto, busy)) = blocked(wanted) else {
        return Ok(Chosen { port: wanted, moved_from: None });
    };
    let alt = next_free(wanted, blocked);
    if !explicit {
        return match alt {
            Some(port) => Ok(Chosen { port, moved_from: Some(wanted) }),
            None => bail!(
                "{} {wanted} is busy and no free port was found in {}..={}. Free one up, or pick a port: `cyg dev {} <port>`.",
                kind.label(),
                wanted + 1,
                wanted.saturating_add(SCAN),
                kind.flag()
            ),
        };
    }
    let what = if busy == wanted {
        format!("{} {busy}", proto.name())
    } else {
        format!("{} port {busy} (the server's WebSocket game port is the UDP port + 1)", proto.name())
    };
    let who = match holder(proto, busy) {
        Some(h) => format!("it is held by pid {} ({}). Stop it with `kill {}`", h.pid, h.cmdline, h.pid),
        None => format!(
            "the process holding it could not be read (it may belong to another user). Find it with `{}`, then stop it",
            lookup_hint(proto, busy)
        ),
    };
    let alt = alt.map_or(String::new(), |p| format!(", or run `cyg dev {} {p}`", kind.flag()));
    bail!("{} {wanted} cannot be used, {what} is already in use (set with `{}` or `{}` in cyg.toml): {who}{alt}.", kind.label(), kind.flag(), kind.key())
}

fn lookup_hint(proto: Proto, port: u16) -> String {
    match proto {
        Proto::Tcp => format!("ss -ltnp 'sport = :{port}'"),
        Proto::Udp => format!("ss -lunp 'sport = :{port}'"),
    }
}

/// Resolve both server ports. `udp` / `web` are `(wanted, explicit)`.
pub fn resolve(udp: (u16, bool), web: (u16, bool)) -> Result<(Chosen, Chosen)> {
    resolve_with(udp, web, &is_free, &|proto, port| holder(port, proto))
}

/// [`resolve`] over injectable `free` / `holder`.
pub fn resolve_with(
    udp: (u16, bool),
    web: (u16, bool),
    free: &dyn Fn(u16, Proto) -> bool,
    holder: &dyn Fn(Proto, u16) -> Option<Holder>,
) -> Result<(Chosen, Chosen)> {
    let web_c = choose(Kind::Web, web.0, web.1, &|p| blocked(Kind::Web, p, &[], free), holder)?;
    let udp_c = choose(Kind::Udp, udp.0, udp.1, &|p| blocked(Kind::Udp, p, &[web_c.port], free), holder)?;
    Ok((udp_c, web_c))
}

/// The one-line notice printed when a default port was busy.
pub fn moved_notice(kind_is_web: bool, c: &Chosen) -> Option<String> {
    let from = c.moved_from?;
    let (what, proto) = if kind_is_web { ("web port", "TCP") } else { ("game UDP port", "UDP") };
    Some(format!("cyg: {what} {from} ({proto}) is busy, using free port {} instead", c.port))
}

/// Who listens on `port`, read from the OS.
pub fn holder(port: u16, proto: Proto) -> Option<Holder> {
    #[cfg(target_os = "linux")]
    {
        linux::holder(port, proto)
    }
    #[cfg(not(target_os = "linux"))]
    {
        lsof_holder(port, proto)
    }
}

#[cfg(not(target_os = "linux"))]
fn lsof_holder(port: u16, proto: Proto) -> Option<Holder> {
    let spec = match proto {
        Proto::Tcp => format!("-iTCP:{port}"),
        Proto::Udp => format!("-iUDP:{port}"),
    };
    let mut cmd = std::process::Command::new("lsof");
    cmd.args(["-nP", "-Fp", &spec]);
    if proto == Proto::Tcp {
        cmd.arg("-sTCP:LISTEN");
    }
    let out = cmd.output().ok()?;
    let pid: u32 = String::from_utf8_lossy(&out.stdout).lines().find_map(|l| l.strip_prefix('p')?.parse().ok())?;
    let ps = std::process::Command::new("ps").args(["-o", "args=", "-p", &pid.to_string()]).output().ok()?;
    Some(Holder { pid, cmdline: String::from_utf8_lossy(&ps.stdout).trim().to_string() })
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{Holder, Proto};

    /// Socket inodes bound to `port` in a `/proc/net/{tcp,udp}[6]` table (`LISTEN` only for TCP).
    pub fn inodes(table: &str, port: u16, proto: Proto) -> Vec<u64> {
        table
            .lines()
            .skip(1)
            .filter_map(|l| {
                let f: Vec<&str> = l.split_whitespace().collect();
                let local_port = u16::from_str_radix(f.get(1)?.rsplit(':').next()?, 16).ok()?;
                let listening = f.get(3).copied() == Some("0A");
                (local_port == port && (proto == Proto::Udp || listening)).then(|| f.get(9)?.parse().ok()).flatten()
            })
            .collect()
    }

    pub fn holder(port: u16, proto: Proto) -> Option<Holder> {
        let files = match proto {
            Proto::Tcp => ["/proc/net/tcp", "/proc/net/tcp6"],
            Proto::Udp => ["/proc/net/udp", "/proc/net/udp6"],
        };
        let inodes: Vec<u64> =
            files.iter().filter_map(|f| std::fs::read_to_string(f).ok()).flat_map(|t| inodes(&t, port, proto)).collect();
        if inodes.is_empty() {
            return None;
        }
        let wanted: Vec<String> = inodes.iter().map(|i| format!("socket:[{i}]")).collect();
        for entry in std::fs::read_dir("/proc").ok()?.flatten() {
            let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
            let Ok(fds) = std::fs::read_dir(entry.path().join("fd")) else { continue };
            let owns = fds.flatten().any(|fd| {
                std::fs::read_link(fd.path()).is_ok_and(|t| t.to_str().is_some_and(|t| wanted.iter().any(|w| w == t)))
            });
            if owns {
                let raw = std::fs::read(entry.path().join("cmdline")).unwrap_or_default();
                let mut cmdline = raw.split(|b| *b == 0).filter(|a| !a.is_empty()).map(|a| String::from_utf8_lossy(a).into_owned()).collect::<Vec<_>>().join(" ");
                if cmdline.is_empty() {
                    cmdline = std::fs::read_to_string(entry.path().join("comm")).unwrap_or_default().trim().to_string();
                }
                return Some(Holder { pid, cmdline });
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(_: Proto, p: u16) -> Option<Holder> {
        (p == 3000).then(|| Holder { pid: 42, cmdline: "node server.js".into() })
    }
    fn web(free: impl Fn(u16, Proto) -> bool + 'static) -> impl Fn(u16) -> Option<(Proto, u16)> {
        move |p| blocked(Kind::Web, p, &[], &free)
    }

    #[test]
    fn free_port_is_kept() {
        let c = choose(Kind::Web, 3000, false, &web(|_, _| true), &h).unwrap();
        assert_eq!(c, Chosen { port: 3000, moved_from: None });
    }

    #[test]
    fn busy_default_moves_to_the_next_free_port_and_says_so() {
        let c = choose(Kind::Web, 3000, false, &web(|p, _| p >= 3003), &h).unwrap();
        assert_eq!(c, Chosen { port: 3003, moved_from: Some(3000) });
        let n = moved_notice(true, &c).unwrap();
        assert!(n.contains("3000") && n.contains("3003") && n.contains("busy"), "{n}");
        assert!(moved_notice(true, &Chosen { port: 1, moved_from: None }).is_none());
    }

    #[test]
    fn busy_explicit_port_fails_naming_pid_command_and_the_fix() {
        let e = choose(Kind::Web, 3000, true, &web(|p, _| p != 3000), &h).unwrap_err().to_string();
        assert!(e.contains("pid 42") && e.contains("node server.js") && e.contains("kill 42"), "{e}");
        assert!(e.contains("--web-port 3001"), "suggests a free port: {e}");
    }

    #[test]
    fn busy_explicit_port_with_unreadable_holder_says_how_to_find_it() {
        let b = |p| blocked(Kind::Udp, p, &[], &|p, proto| !(proto == Proto::Udp && p == 8080));
        let e = choose(Kind::Udp, 8080, true, &b, &|_, _| None).unwrap_err().to_string();
        assert!(e.contains("ss -lunp 'sport = :8080'") && e.contains("--port 8081"), "{e}");
    }

    #[test]
    fn the_udp_port_needs_its_websocket_neighbour_free_and_not_the_web_port() {
        // TCP 8081 (= 8080 + 1) is taken by someone else: 8080 is unusable though UDP 8080 is free
        let free = |p: u16, proto: Proto| !(proto == Proto::Tcp && p == 8081);
        assert_eq!(blocked(Kind::Udp, 8080, &[], &free), Some((Proto::Tcp, 8081)));
        let e = choose(Kind::Udp, 8080, true, &|p| blocked(Kind::Udp, p, &[], &free), &|_, _| None).unwrap_err().to_string();
        assert!(e.contains("TCP port 8081") && e.contains("UDP port + 1"), "{e}");
        let c = choose(Kind::Udp, 8080, false, &|p| blocked(Kind::Udp, p, &[], &free), &|_, _| None).unwrap();
        assert_eq!(c.port, 8081, "UDP 8081 + WebSocket TCP 8082 are both free");
        // the chosen web port is not reusable as the UDP neighbour
        let (u, w) = resolve_with((8080, false), (8081, true), &|_, _| true, &|_, _| None).unwrap();
        assert_eq!((u.port, w.port), (8082, 8081));
    }

    #[test]
    fn next_free_gives_up() {
        assert_eq!(next_free(10, &|_| None), Some(11));
        assert_eq!(next_free(10, &|p| Some((Proto::Tcp, p))), None);
        let e = choose(Kind::Web, 3000, false, &web(|_, _| false), &h).unwrap_err().to_string();
        assert!(e.contains("no free port") && e.contains("cyg dev --web-port"), "{e}");
    }

    #[test]
    fn is_free_sees_a_real_listener_and_holder_names_this_process() {
        let l = TcpListener::bind("0.0.0.0:0").unwrap();
        let port = l.local_addr().unwrap().port();
        assert!(!is_free(port, Proto::Tcp));
        let u = UdpSocket::bind("0.0.0.0:0").unwrap();
        let uport = u.local_addr().unwrap().port();
        assert!(!is_free(uport, Proto::Udp));
        #[cfg(target_os = "linux")]
        {
            let me = std::process::id();
            assert_eq!(holder(port, Proto::Tcp).map(|h| h.pid), Some(me));
            assert_eq!(holder(uport, Proto::Udp).map(|h| h.pid), Some(me));
            assert!(!holder(port, Proto::Tcp).unwrap().cmdline.is_empty());
        }
        drop((l, u));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn proc_net_table_is_parsed() {
        let t = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   0: 00000000:0BB8 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 777 1 0 100 0 0 10 0\n   1: 00000000:0BB9 0A0A0A0A:0050 01 00000000:00000000 00:00000000 00000000  1000        0 888 1 0 100 0 0 10 0\n";
        assert_eq!(linux::inodes(t, 3000, Proto::Tcp), [777]);
        assert!(linux::inodes(t, 3001, Proto::Tcp).is_empty(), "an established connection is not a listener");
    }
}
