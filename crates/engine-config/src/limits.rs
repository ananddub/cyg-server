//! What one network address may use, so that one machine cannot take everything.

use std::net::{IpAddr, Ipv6Addr};

use serde::{Deserialize, Serialize};
use smart_default::SmartDefault;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, SmartDefault)]
#[serde(default)]
pub struct LimitsConfig {
    /// Game connections, and separately signaling sockets, one address may hold at
    /// once; `0` for no limit. Players behind one router share an address.
    #[default = 64]
    pub connections_per_ip: u32,
    /// Matchmaking requests one address may make each second; `0` for no limit.
    #[default = 20]
    pub matchmake_per_ip_per_second: u32,
    /// Requests an address may make at once after being quiet.
    #[default = 40]
    pub matchmake_burst_per_ip: u32,
    /// Do not limit clients on this machine. A reverse proxy on this machine hides
    /// its clients' addresses, so it has to limit them itself.
    #[default = true]
    pub exempt_loopback: bool,
}

impl LimitsConfig {
    /// What `address` is counted as, or `None` if it is not limited. An IPv6
    /// customer is given a whole /64, so that is counted as one.
    pub fn counted_address(&self, address: IpAddr) -> Option<IpAddr> {
        let address = address.to_canonical();
        if self.exempt_loopback && address.is_loopback() {
            return None;
        }
        Some(match address {
            IpAddr::V4(_) => address,
            IpAddr::V6(v6) => {
                let prefix = v6.to_bits() & !u128::from(u64::MAX);
                IpAddr::V6(Ipv6Addr::from_bits(prefix))
            }
        })
    }
}
