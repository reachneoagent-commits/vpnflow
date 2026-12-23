//! Pure builders and parsers for the `ifconfig`, `route` and `networksetup`
//! calls. Arguments are built from validated types (IpNet, IpAddr, `utunN`),
//! never from raw strings, and commands are run without a shell.

use std::net::IpAddr;

use aegis_macos::pf::valid_tunnel_interface;
use ipnet::IpNet;

pub fn ifconfig_address(iface: &str, addr: &IpNet) -> Vec<String> {
    debug_assert!(valid_tunnel_interface(iface));
    match addr {
        IpNet::V4(n) => vec![
            iface.into(),
            "inet".into(),
            format!("{}/{}", n.addr(), n.prefix_len()),
            n.addr().to_string(),
            "alias".into(),
        ],
        IpNet::V6(n) => vec![
            iface.into(),
            "inet6".into(),
            n.addr().to_string(),
            "prefixlen".into(),
            n.prefix_len().to_string(),
            "alias".into(),
        ],
    }
}

/// Default routes are split in two halves so they win over the real default
/// route without replacing it.
pub fn expand_route(net: &IpNet) -> Vec<IpNet> {
    let parse = |s: &str| s.parse::<IpNet>().expect("static net");
    match net {
        IpNet::V4(n) if n.prefix_len() == 0 => vec![parse("0.0.0.0/1"), parse("128.0.0.0/1")],
        IpNet::V6(n) if n.prefix_len() == 0 => vec![parse("::/1"), parse("8000::/1")],
        other => vec![*other],
    }
}

pub fn route_add_interface(net: &IpNet, iface: &str) -> Vec<String> {
    let fam = if net.addr().is_ipv4() {
        "-inet"
    } else {
        "-inet6"
    };
    vec![
        "-q".into(),
        "-n".into(),
        "add".into(),
        fam.into(),
        net.to_string(),
        "-interface".into(),
        iface.into(),
    ]
}

/// Host route for a WireGuard endpoint via the pre-VPN gateway, so the
/// encrypted packets do not loop into the tunnel.
pub fn route_add_endpoint(ip: IpAddr, gw: &Gateway) -> Vec<String> {
    let fam = if ip.is_ipv4() { "-inet" } else { "-inet6" };
    let mut v = vec![
        "-q".into(),
        "-n".into(),
        "add".into(),
        fam.into(),
        "-host".into(),
        ip.to_string(),
    ];
    match gw {
        Gateway::Via(g) => v.push(g.to_string()),
        Gateway::Interface(i) => {
            v.push("-interface".into());
            v.push(i.clone());
        }
    }
    v
}

/// Route a whole network via the pre-VPN gateway so it skips the tunnel.
pub fn route_add_bypass(net: &IpNet, gw: &Gateway) -> Vec<String> {
    let fam = if net.addr().is_ipv4() {
        "-inet"
    } else {
        "-inet6"
    };
    let mut v = vec![
        "-q".into(),
        "-n".into(),
        "add".into(),
        fam.into(),
        "-net".into(),
        net.to_string(),
    ];
    match gw {
        Gateway::Via(g) => v.push(g.to_string()),
        Gateway::Interface(i) => {
            v.push("-interface".into());
            v.push(i.clone());
        }
    }
    v
}

pub fn route_delete_net(net: &IpNet) -> Vec<String> {
    let fam = if net.addr().is_ipv4() {
        "-inet"
    } else {
        "-inet6"
    };
    vec![
        "-q".into(),
        "-n".into(),
        "delete".into(),
        fam.into(),
        "-net".into(),
        net.to_string(),
    ]
}

/// A host route that fails at once ("unreachable"). Used for a skipped
/// site's IPv6 address when there is no IPv6 route around the VPN, so the
/// browser falls back to IPv4 instead of reaching the site through the VPN.
pub fn route_add_reject(ip: IpAddr) -> Vec<String> {
    let (fam, lo) = if ip.is_ipv4() {
        ("-inet", "127.0.0.1")
    } else {
        ("-inet6", "::1")
    };
    vec![
        "-q".into(),
        "-n".into(),
        "add".into(),
        fam.into(),
        "-host".into(),
        ip.to_string(),
        lo.into(),
        "-reject".into(),
    ]
}

pub fn route_delete_host(ip: IpAddr) -> Vec<String> {
    let fam = if ip.is_ipv4() { "-inet" } else { "-inet6" };
    vec![
        "-q".into(),
        "-n".into(),
        "delete".into(),
        fam.into(),
        "-host".into(),
        ip.to_string(),
    ]
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gateway {
    Via(IpAddr),
    Interface(String),
}

/// One line of `netstat -rn`: where a network goes, and over what.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteEntry {
    pub net: IpNet,
    pub iface: String,
    /// The network is attached to the interface itself, not behind a gateway.
    pub direct: bool,
}

/// `netstat` shortens IPv4 networks: `192.168.20`, `100.64/10`, `10`.
/// Without a prefix it means the classful one, or a host for a full address.
fn parse_netstat_dest(dest: &str) -> Option<IpNet> {
    if dest.contains(':') {
        return match dest.split_once('/') {
            Some(_) => dest.parse().ok(),
            None => dest.parse::<IpAddr>().ok().map(IpNet::from),
        };
    }
    let (addr, prefix) = match dest.split_once('/') {
        Some((a, p)) => (a, Some(p.parse::<u8>().ok()?)),
        None => (dest, None),
    };
    let mut octets = [0u8; 4];
    let mut n = 0;
    for part in addr.split('.') {
        *octets.get_mut(n)? = part.parse().ok()?;
        n += 1;
    }
    let prefix = prefix.unwrap_or(match (n, octets[0]) {
        (4, _) => 32,
        (_, 0..=127) => 8,
        (_, 128..=191) => 16,
        _ => 24,
    });
    IpNet::new(IpAddr::from(octets), prefix).ok()
}

/// Networks from `netstat -rn`. Left out: default and other very wide routes,
/// routes only used by sockets bound to an interface (`I`), entries cloned
/// from another route (`W`), and rejected ones (`R`, `B`).
pub fn parse_route_table(out: &str) -> Vec<RouteEntry> {
    out.lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            let (dest, gw, flags, iface) = (f.next()?, f.next()?, f.next()?, f.next()?);
            if !flags.starts_with('U') || flags.contains(['I', 'W', 'R', 'B']) {
                return None;
            }
            let net = parse_netstat_dest(dest).filter(|n| n.prefix_len() >= 8)?;
            Some(RouteEntry {
                net,
                iface: iface.to_owned(),
                direct: gw.starts_with("link#"),
            })
        })
        .collect()
}

/// Whether another VPN (Tailscale with a subnet route to your home network)
/// already carries `net`. Sending it to the local router instead would cut
/// that network off, so a bypass entry must then leave it alone. A network
/// this computer is directly attached to still counts as local.
pub fn carried_by_other_vpn(net: &IpNet, table: &[RouteEntry], tunnel_if: &str) -> bool {
    let covering = || table.iter().filter(|r| r.net.contains(net));
    covering().any(|r| r.iface.starts_with("utun") && r.iface != tunnel_if)
        && !covering().any(|r| r.direct && !r.iface.starts_with("utun"))
}

/// Parse `route -n get default` (or `-inet6`).
pub fn parse_default_gateway(out: &str) -> Option<Gateway> {
    let mut gw = None;
    let mut iface = None;
    for line in out.lines() {
        let line = line.trim();
        if let Some(v) = line.strip_prefix("gateway:") {
            gw = v
                .trim()
                .split('%')
                .next()
                .and_then(|s| s.parse::<IpAddr>().ok());
        } else if let Some(v) = line.strip_prefix("interface:") {
            iface = Some(v.trim().to_owned());
        }
    }
    match (gw, iface) {
        (Some(g), _) => Some(Gateway::Via(g)),
        (None, Some(i)) if !i.starts_with("utun") => Some(Gateway::Interface(i)),
        _ => None,
    }
}

/// The physical interface from `route -n get default`, if it is one.
pub fn parse_default_interface(out: &str) -> Option<String> {
    out.lines()
        .filter_map(|l| l.trim().strip_prefix("interface:"))
        .map(|v| v.trim().to_owned())
        .find(|i| {
            !i.is_empty()
                && !i.starts_with("utun")
                && i.len() <= 15
                && i.bytes().all(|b| b.is_ascii_alphanumeric())
        })
}

/// A default route scoped to the physical interface. macOS has none for the
/// primary interface once the tunnel's split routes are in, so apps that bind
/// their sockets to Wi-Fi themselves (Tailscale) get "network unreachable".
/// It is used only by sockets bound to that interface; the kill switch still
/// filters them.
pub fn route_add_scoped_default(gw: IpAddr, iface: &str) -> Vec<String> {
    let fam = if gw.is_ipv4() { "-inet" } else { "-inet6" };
    vec![
        "-q".into(),
        "-n".into(),
        "add".into(),
        fam.into(),
        "default".into(),
        gw.to_string(),
        "-ifscope".into(),
        iface.into(),
    ]
}

pub fn route_delete_scoped_default(v6: bool, iface: &str) -> Vec<String> {
    vec![
        "-q".into(),
        "-n".into(),
        "delete".into(),
        if v6 { "-inet6" } else { "-inet" }.into(),
        "default".into(),
        "-ifscope".into(),
        iface.into(),
    ]
}

/// Service names from `networksetup -listallnetworkservices`; skips the
/// header line and disabled (`*`-prefixed) services.
pub fn parse_services(out: &str) -> Vec<String> {
    out.lines()
        .skip(1)
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('*'))
        .map(str::to_owned)
        .collect()
}

/// `networksetup -getdnsservers`: addresses, or empty when none are set.
pub fn parse_dns_servers(out: &str) -> Vec<IpAddr> {
    out.lines().filter_map(|l| l.trim().parse().ok()).collect()
}

/// `networksetup -setdnsservers <service> <ip...|Empty>`.
pub fn set_dns_args(service: &str, servers: &[IpAddr]) -> Vec<String> {
    let mut v = vec!["-setdnsservers".into(), service.into()];
    if servers.is_empty() {
        v.push("Empty".into());
    } else {
        v.extend(servers.iter().map(ToString::to_string));
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn net(s: &str) -> IpNet {
        s.parse().unwrap()
    }

    const AWAY: &str = "Routing tables

Internet:
Destination        Gateway            Flags               Netif Expire
0/1                utun7              UScg                utun7
default            192.168.4.1        UGScg                 en0
default            link#29            UCSIg              utun10
100.64/10          link#29            UCS                utun10
192.168.4/22       link#14            UCS                   en0      !
192.168.20         link#29            UCS                utun10
192.168.20.5/32    192.168.4.1        UGSc                  en0
192.168.20.5       link#29            UHWIig             utun10
";

    #[test]
    fn reads_shortened_netstat_networks() {
        let t = parse_route_table(AWAY);
        let nets: Vec<String> = t.iter().map(|r| r.net.to_string()).collect();
        assert_eq!(
            nets,
            [
                "100.64.0.0/10",
                "192.168.4.0/22",
                "192.168.20.0/24",
                "192.168.20.5/32"
            ]
        );
        assert_eq!(parse_netstat_dest("10"), Some(net("10.0.0.0/8")));
        assert_eq!(parse_netstat_dest("172.16/12"), Some(net("172.16.0.0/12")));
        assert_eq!(parse_netstat_dest("fd00:1::/64"), Some(net("fd00:1::/64")));
        assert_eq!(parse_netstat_dest("default"), None);
        assert_eq!(parse_netstat_dest("1.2.3.4.5"), None);
    }

    #[test]
    fn home_addresses_stay_with_tailscale_when_away() {
        let t = parse_route_table(AWAY);
        // Even while our own pinned route for it is still in the table.
        assert!(carried_by_other_vpn(&net("192.168.20.5/32"), &t, "utun7"));
        assert!(carried_by_other_vpn(&net("192.168.20.0/24"), &t, "utun7"));
        // Not covered by Tailscale, or wider than what it covers.
        assert!(!carried_by_other_vpn(
            &net("192.168.100.100/32"),
            &t,
            "utun7"
        ));
        assert!(!carried_by_other_vpn(&net("192.168.0.0/16"), &t, "utun7"));
        // Our own tunnel is not "another VPN".
        assert!(!carried_by_other_vpn(&net("192.168.20.5/32"), &t, "utun10"));
    }

    #[test]
    fn bypass_stays_local_at_home_or_without_tailscale() {
        let home = "192.168.20 link#14 UCS en0 !\n192.168.20 link#29 UCS utun10\n";
        let t = parse_route_table(home);
        assert!(!carried_by_other_vpn(&net("192.168.20.5/32"), &t, "utun7"));
        let off = "0/1 utun7 UScg utun7\n192.168.4/22 link#14 UCS en0 !\n";
        let t = parse_route_table(off);
        assert!(!carried_by_other_vpn(&net("192.168.20.5/32"), &t, "utun7"));
    }

    #[test]
    fn scoped_default_route() {
        let out = "   route to: default\n    gateway: 192.168.1.1\n  interface: en0\n";
        assert_eq!(parse_default_interface(out).as_deref(), Some("en0"));
        assert_eq!(parse_default_interface("  interface: utun3\n"), None);
        assert_eq!(parse_default_interface("  interface: en0;rm\n"), None);
        assert_eq!(
            route_add_scoped_default("192.168.1.1".parse().unwrap(), "en0").join(" "),
            "-q -n add -inet default 192.168.1.1 -ifscope en0"
        );
        assert_eq!(
            route_delete_scoped_default(false, "en0").join(" "),
            "-q -n delete -inet default -ifscope en0"
        );
    }

    #[test]
    fn reject_route() {
        assert_eq!(
            route_add_reject("2001:db8::7".parse().unwrap()).join(" "),
            "-q -n add -inet6 -host 2001:db8::7 ::1 -reject"
        );
        assert_eq!(
            route_add_reject("198.51.100.7".parse().unwrap()).join(" "),
            "-q -n add -inet -host 198.51.100.7 127.0.0.1 -reject"
        );
    }

    #[test]
    fn default_routes_are_split() {
        assert_eq!(
            expand_route(&net("0.0.0.0/0")),
            vec![net("0.0.0.0/1"), net("128.0.0.0/1")]
        );
        assert_eq!(
            expand_route(&net("::/0")),
            vec![net("::/1"), net("8000::/1")]
        );
        assert_eq!(expand_route(&net("10.0.0.0/8")), vec![net("10.0.0.0/8")]);
    }

    #[test]
    fn address_and_route_args() {
        assert_eq!(
            ifconfig_address("utun4", &net("10.2.0.2/32")),
            ["utun4", "inet", "10.2.0.2/32", "10.2.0.2", "alias"]
        );
        assert_eq!(
            route_add_interface(&net("0.0.0.0/1"), "utun4").join(" "),
            "-q -n add -inet 0.0.0.0/1 -interface utun4"
        );
    }

    #[test]
    fn parses_gateway() {
        let out = "   route to: default\ndestination: default\n       mask: default\n    gateway: 192.168.1.1\n  interface: en0\n";
        assert_eq!(
            parse_default_gateway(out),
            Some(Gateway::Via("192.168.1.1".parse().unwrap()))
        );
        let on_link = "    interface: en0\n";
        assert_eq!(
            parse_default_gateway(on_link),
            Some(Gateway::Interface("en0".into()))
        );
        assert_eq!(parse_default_gateway("    interface: utun3\n"), None);
    }

    #[test]
    fn parses_dns_listings() {
        let out = "An asterisk (*) denotes that a network service is disabled.\nWi-Fi\n*Thunderbolt Bridge\nUSB 10/100/1000 LAN\n";
        assert_eq!(parse_services(out), ["Wi-Fi", "USB 10/100/1000 LAN"]);
        assert!(parse_dns_servers("There aren't any DNS Servers set on Wi-Fi.\n").is_empty());
        assert_eq!(parse_dns_servers("1.1.1.1\n9.9.9.9\n").len(), 2);
        assert_eq!(set_dns_args("Wi-Fi", &[]).last().unwrap(), "Empty");
    }
}
