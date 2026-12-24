//! Prefers the network that both devices share, which costs no internet data.
//!
//! Left alone, the network library takes the direct path with the shortest
//! delay. On a hotspot that can be the detour over the phone's own internet
//! address, because a busy Wi-Fi network answers slowly: the data then leaves
//! the phone over mobile data and comes back the same way.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::Duration;

use iroh::endpoint::LocalTransportAddr;
use iroh::endpoint::transports::{PathSelection, PathSelectionContext, PathSelector};
use iroh::{EndpointId, TransportAddr};

use crate::{Conn, Link, Route};

/// So much may pass elsewhere before a copy changes its way.
const STRAY_BYTES: u64 = 256 * 1024;
/// Another path has to be this much faster, so that they do not take turns.
const FASTER_BY: Duration = Duration::from_millis(5);

fn private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => ip.is_private() || ip.is_link_local() || ip.is_loopback(),
        IpAddr::V6(ip) => ip.is_unique_local() || ip.is_unicast_link_local() || ip.is_loopback(),
    }
}

fn same_v6_net(a: Ipv6Addr, b: Ipv6Addr) -> bool {
    a.segments()[..4] == b.segments()[..4]
}

/// How a path leads to `remote`.
pub fn route_of(remote: &TransportAddr, local: &LocalTransportAddr) -> Route {
    let TransportAddr::Ip(remote) = remote else { return Route::Relay };
    let remote = remote.ip().to_canonical();
    let own = if let LocalTransportAddr::Ip(Some(ip)) = local { Some(ip.to_canonical()) } else { None };
    match (remote, own) {
        // A phone sees the detour over its own internet address as a path from
        // that address, so our end matters too.
        _ if private(remote) && own.is_none_or(private) => Route::Local,
        // Hotspots often give out public IPv6 addresses, all with one prefix.
        (IpAddr::V6(remote), Some(IpAddr::V6(own))) if same_v6_net(remote, own) => Route::Local,
        _ => Route::Internet,
    }
}

/// Do these addresses look like the same home network or hotspot?
fn same_net(a: IpAddr, b: IpAddr) -> bool {
    match (a.to_canonical(), b.to_canonical()) {
        (IpAddr::V4(a), IpAddr::V4(b)) => {
            let net = |ip: Ipv4Addr| (ip.is_private() && !ip.is_loopback()).then(|| ip.octets()[..3].to_vec());
            net(a).is_some() && net(a) == net(b)
        }
        (IpAddr::V6(a), IpAddr::V6(b)) => !a.is_loopback() && !a.is_unicast_link_local() && same_v6_net(a, b),
        _ => false,
    }
}

/// The shared network first, then other direct paths, then the relay.
#[derive(Debug)]
pub struct NearFirst;

/// Better routes come first.
type Rank = (u8, Duration);

fn choose<T>(paths: impl Iterator<Item = (T, Rank, bool)>) -> Option<T> {
    let mut best: Option<(T, Rank)> = None;
    let mut current: Option<Rank> = None;
    for (path, rank, is_current) in paths {
        if is_current && current.is_none_or(|c| rank < c) {
            current = Some(rank);
        }
        if best.as_ref().is_none_or(|(_, b)| rank < *b) {
            best = Some((path, rank));
        }
    }
    let (path, (route, delay)) = best?;
    let stay = current.is_some_and(|(r, d)| r == route && delay + FASTER_BY > d);
    (!stay).then_some(path)
}

impl PathSelector for NearFirst {
    fn select(&self, ctx: &PathSelectionContext<'_>) -> PathSelection {
        let paths = ctx.paths().filter_map(|p| {
            let (path, delay) = (p.network_path(), p.stats()?.rtt);
            let route = match route_of(&path.remote().into(), &path.local()) {
                Route::Cable | Route::Local => 0,
                Route::Internet => 1,
                Route::Relay => 2,
            };
            let is_current = Some(path) == ctx.current();
            Some((p, (route, delay), is_current))
        });
        let mut selection = PathSelection::none();
        if let Some(path) = choose(paths) {
            selection.set(&path);
        }
        selection
    }
}

impl Link {
    /// Do we and this device seem to be on the same network?
    pub(crate) fn near(&self, id: EndpointId) -> bool {
        let Some(peer) = self.0.store.peer(id) else { return false };
        let (own, gateways) = (self.own_addrs(), self.0.host.neighbours());
        peer.addrs.iter().map(|a| a.ip()).any(|ip| gateways.contains(&ip) || own.iter().any(|o| same_net(o.ip(), ip)))
    }

    /// Does this device, or do we, pay for internet data?
    pub(crate) fn someone_pays(&self, id: EndpointId) -> bool {
        self.0.host.metered() || self.0.metered.lock().unwrap().contains(&id)
    }

    /// Ends when a connection over the shared network sends or receives the
    /// contents of files some other way. Both devices choose their way of
    /// sending themselves, so this counts bytes instead of asking for ours.
    pub(crate) async fn strayed(&self, conn: &Conn) {
        if conn.cable.is_some() || self.route(conn) != Route::Local {
            return std::future::pending().await;
        }
        let elsewhere = || {
            let paths = conn.conn.paths();
            let paths = paths.iter().filter(|p| route_of(p.remote_addr(), p.local_addr()) != Route::Local);
            paths.map(|p| (p.id(), p.stats())).map(|(id, s)| (id, s.udp_tx.bytes + s.udp_rx.bytes)).collect::<HashMap<_, _>>()
        };
        let mut seen = elsewhere();
        let mut bytes = 0;
        while bytes < STRAY_BYTES {
            tokio::time::sleep(Duration::from_millis(100)).await;
            for (id, now) in elsewhere() {
                bytes += now - seen.insert(id, now).unwrap_or(0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route(remote: &str, own: &str) -> Route {
        route_of(&TransportAddr::Ip(remote.parse().unwrap()), &LocalTransportAddr::Ip(Some(own.parse().unwrap())))
    }

    #[test]
    fn knows_the_shared_network() {
        assert_eq!(route("10.1.2.3:1", "10.1.2.4"), Route::Local);
        assert_eq!(route("[::ffff:192.168.1.5]:1", "::ffff:192.168.1.6"), Route::Local);
        // The phone's address at the mobile operator, and its public one.
        assert_eq!(route("100.64.1.2:1", "10.1.2.4"), Route::Internet);
        assert_eq!(route("203.0.113.7:1", "10.1.2.4"), Route::Internet);
        // The same as the phone sees it.
        assert_eq!(route("10.1.2.4:1", "203.0.113.7"), Route::Internet);
        assert_eq!(route("[2001:db8:1:2::5]:1", "2001:db8:1:2::6"), Route::Local);
        assert_eq!(route("[2001:db8:1:3::5]:1", "2001:db8:1:2::6"), Route::Internet);

        let same = |a: &str, b: &str| same_net(a.parse().unwrap(), b.parse().unwrap());
        assert!(same("10.1.2.3", "10.1.2.4") && same("2001:db8:1:2::5", "2001:db8:1:2::6"));
        assert!(!same("10.1.2.3", "10.1.3.4") && !same("203.0.113.7", "203.0.113.8") && !same("fe80::1", "fe80::2"));
    }

    #[test]
    fn a_slow_shared_network_still_goes_first() {
        let ms = Duration::from_millis;
        let pick = |paths: &[(&'static str, u8, u64, bool)]| choose(paths.iter().map(|&(name, route, delay, current)| (name, (route, ms(delay)), current)));
        // Measured on a hotspot: the library moved away from the first one.
        assert_eq!(pick(&[("shared", 0, 270, true), ("detour", 1, 70, false), ("relay", 2, 105, false)]), None);
        assert_eq!(pick(&[("shared", 0, 270, false), ("detour", 1, 70, true)]), Some("shared"));
        assert_eq!(pick(&[("detour", 1, 200, false), ("relay", 2, 20, true)]), Some("detour"));
        // Between equals, only a clear gain counts.
        assert_eq!(pick(&[("a", 0, 20, true), ("b", 0, 17, false)]), None);
        assert_eq!(pick(&[("a", 0, 20, true), ("b", 0, 15, false)]), Some("b"));
        assert_eq!(pick(&[]), None);
    }
}
