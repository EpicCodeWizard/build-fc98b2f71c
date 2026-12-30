//! Which network adapters a phone can be reached on: Wi-Fi, Ethernet, the Mobile hotspot, the
//! iPhone's own hotspot over USB. Never WSL, Hyper-V, VMware, VirtualBox, Docker or VPN ones.

use std::net::Ipv4Addr;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    /// Windows Mobile hotspot (Wi-Fi Direct virtual adapter, usually 192.168.137.1).
    Hotspot,
    /// The iPhone's Personal Hotspot over USB (Apple Mobile Device Ethernet).
    AppleUsb,
    Wifi,
    Ethernet,
    /// Hyper-V/WSL, VMware, VirtualBox, Docker: only used when it is the PC's only uplink.
    Virtual,
    Vpn,
    Loopback,
}

impl Kind {
    pub fn usable(self) -> bool {
        matches!(self, Kind::Hotspot | Kind::AppleUsb | Kind::Wifi | Kind::Ethernet)
    }
}

const IF_TYPE_ETHERNET: u32 = 6;
const IF_TYPE_PPP: u32 = 23;
const IF_TYPE_LOOPBACK: u32 = 24;
const IF_TYPE_PROP_VIRTUAL: u32 = 53;
const IF_TYPE_IEEE80211: u32 = 71;
const IF_TYPE_TUNNEL: u32 = 131;

const VPN_WORDS: &[&str] = &[
    "vpn", "wireguard", "wintun", "tap-windows", "tap-win", "openvpn", "tailscale", "zerotier", "anyconnect", "fortinet",
    "forticlient", "juniper", "pangp", "globalprotect", "nordlynx", "proton", "mullvad", "cloudflare warp", "hamachi", "sonicwall",
    "checkpoint", "wan miniport",
];
const VIRTUAL_WORDS: &[&str] =
    &["hyper-v", "vethernet", "wsl", "vmware", "virtualbox", "vbox", "docker", "npcap", "loopback", "kernel debug", "parallels", "qemu"];

/// Pure classification from what GetAdaptersAddresses reports.
pub fn classify(description: &str, friendly: &str, if_type: u32) -> Kind {
    let d = description.to_ascii_lowercase();
    let f = friendly.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| d.contains(w) || f.contains(w));
    if if_type == IF_TYPE_LOOPBACK {
        return Kind::Loopback;
    }
    // the hotspot is a "virtual" adapter by name but carries the phone
    if d.contains("wi-fi direct virtual adapter") {
        return Kind::Hotspot;
    }
    if d.contains("apple mobile device ethernet") {
        return Kind::AppleUsb;
    }
    if has(VPN_WORDS) || matches!(if_type, IF_TYPE_PPP | IF_TYPE_TUNNEL | IF_TYPE_PROP_VIRTUAL) {
        return Kind::Vpn;
    }
    if has(VIRTUAL_WORDS) {
        return Kind::Virtual;
    }
    match if_type {
        IF_TYPE_IEEE80211 => Kind::Wifi,
        IF_TYPE_ETHERNET => Kind::Ethernet,
        _ => Kind::Vpn,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Iface {
    pub index: u32,
    pub friendly: String,
    pub description: String,
    pub ip: Ipv4Addr,
    pub prefix_len: u8,
    pub has_gateway: bool,
    pub kind: Kind,
    /// Windows doesn't treat this network as private, or can't be asked.
    pub public: bool,
}

impl Iface {
    /// `peer` is on this adapter's own network, and that network is not the internet.
    pub fn holds(&self, peer: Ipv4Addr) -> bool {
        let bits = self.prefix_len.min(32) as u32;
        let mask = if bits == 0 { 0 } else { u32::MAX << (32 - bits) };
        // a /0 or a provider's network would hold everybody
        let ours = |ip: Ipv4Addr| ip.is_private() || ip.is_link_local() || ip.is_loopback();
        bits >= 8 && ours(self.ip) && ours(peer) && u32::from(self.ip) & mask == u32::from(peer) & mask
    }

    /// 127.0.0.1, for tests.
    pub fn loopback() -> Iface {
        Iface { index: 1, friendly: "loopback".into(), description: String::new(), ip: Ipv4Addr::LOCALHOST, prefix_len: 8, has_gateway: false, kind: Kind::Loopback, public: false }
    }
}

/// The adapters to listen on: every usable one; a virtual one with a gateway only when no
/// usable adapter exists (a Hyper-V external switch carries the real NIC). Link-local
/// addresses only on the Apple USB tether.
pub fn choose(all: &[Iface]) -> Vec<Iface> {
    let ok_addr = |i: &Iface| !i.ip.is_loopback() && !i.ip.is_unspecified() && (!i.ip.is_link_local() || i.kind == Kind::AppleUsb);
    let mut v: Vec<Iface> = all.iter().filter(|i| i.kind.usable() && ok_addr(i)).cloned().collect();
    if v.is_empty() {
        v = all.iter().filter(|i| i.kind == Kind::Virtual && i.has_gateway && ok_addr(i)).cloned().collect();
    }
    v.sort_by_key(|i| (i.kind, i.index));
    v.dedup_by_key(|i| i.ip);
    v
}

/// The adapters whose network Windows doesn't call private: public ones, and a company's, where the firewall rule
/// doesn't count. Adapters it says nothing about are not here.
fn public_adapters() -> windows::core::Result<Vec<windows::core::GUID>> {
    use windows::Win32::Networking::NetworkListManager::{INetworkListManager, NLM_NETWORK_CATEGORY_PRIVATE, NetworkListManager};
    use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize};
    // SAFETY: COM is initialised here and, when this call did it, released after the objects
    unsafe {
        let ours = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let r = (|| {
            let m: INetworkListManager = CoCreateInstance(&NetworkListManager, None, CLSCTX_ALL)?;
            let all = m.GetNetworkConnections()?;
            let mut out = Vec::new();
            loop {
                let (mut one, mut n) = ([None], 0);
                all.Next(&mut one, Some(&mut n))?;
                let Some(c) = one[0].take().filter(|_| n == 1) else { return Ok(out) };
                if c.GetNetwork()?.GetCategory()? != NLM_NETWORK_CATEGORY_PRIVATE {
                    out.push(c.GetAdapterId()?);
                }
            }
        })();
        if ours {
            CoUninitialize();
        }
        r
    }
}

/// `named`: what [`public_adapters`] said. None: nobody knows, so none is taken for private.
fn is_public(named: Option<&[String]>, adapter: &str) -> bool {
    named.is_none_or(|n| n.contains(&adapter.to_ascii_uppercase()))
}

/// Every adapter that is up, with its IPv4 unicast addresses.
pub fn list() -> Vec<Iface> {
    use windows::Win32::NetworkManagement::IpHelper::{
        GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses,
        IP_ADAPTER_ADDRESSES_LH,
    };
    use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};

    let public: Option<Vec<String>> = public_adapters().ok().map(|v| v.iter().map(|g| format!("{{{g:?}}}").to_ascii_uppercase()).collect());
    let flags = GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut size: u32 = 32 << 10;
    let mut buf: Vec<u64> = Vec::new();
    let mut out = Vec::new();
    for _ in 0..4 {
        buf.resize((size as usize).div_ceil(8), 0);
        let p = buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH;
        // SAFETY: the buffer is `size` bytes, 8-byte aligned, as the API asks.
        let r = unsafe { GetAdaptersAddresses(AF_INET.0 as u32, flags, None, Some(p), &mut size) };
        if r == 111 {
            continue; // ERROR_BUFFER_OVERFLOW: size now holds what is needed
        }
        if r != 0 {
            return out;
        }
        let mut a = p as *const IP_ADAPTER_ADDRESSES_LH;
        // SAFETY: a linked list inside `buf`, valid until buf is freed at the end of the call.
        unsafe {
            while !a.is_null() {
                let ad = &*a;
                a = ad.Next;
                if ad.OperStatus != IfOperStatusUp {
                    continue;
                }
                let friendly = ad.FriendlyName.to_string().unwrap_or_default();
                let description = ad.Description.to_string().unwrap_or_default();
                let kind = classify(&description, &friendly, ad.IfType);
                // SAFETY: a NUL-terminated string in the same buffer
                let name = if ad.AdapterName.is_null() { String::new() } else { ad.AdapterName.to_string().unwrap_or_default() };
                let public = is_public(public.as_deref(), &name);
                let has_gateway = !ad.FirstGatewayAddress.is_null();
                let mut u = ad.FirstUnicastAddress;
                while !u.is_null() {
                    let ua = &*u;
                    u = ua.Next;
                    let sa = ua.Address.lpSockaddr;
                    if sa.is_null() || (*sa).sa_family != AF_INET {
                        continue;
                    }
                    let sin = &*(sa as *const SOCKADDR_IN);
                    let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.S_un.S_addr));
                    out.push(Iface {
                        index: ad.Anonymous1.Anonymous.IfIndex,
                        friendly: friendly.clone(),
                        description: description.clone(),
                        ip,
                        prefix_len: ua.OnLinkPrefixLength,
                        has_gateway,
                        kind,
                        public,
                    });
                }
            }
        }
        return out;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn i(desc: &str, friendly: &str, t: u32, ip: [u8; 4], has_gateway: bool) -> Iface {
        Iface { index: ip[3] as u32, friendly: friendly.into(), description: desc.into(), ip: ip.into(), prefix_len: 24, has_gateway, kind: classify(desc, friendly, t), public: false }
    }

    #[test]
    fn real_adapters_only() {
        let all = [
            i("Intel(R) Wi-Fi 6E AX211 160MHz", "Wi-Fi", 71, [192, 168, 1, 20], true),
            i("Microsoft Wi-Fi Direct Virtual Adapter #2", "Local Area Connection* 10", 71, [192, 168, 137, 1], false),
            i("Hyper-V Virtual Ethernet Adapter", "vEthernet (WSL)", 6, [172, 28, 160, 1], false),
            i("VMware Virtual Ethernet Adapter for VMnet1", "VMnet1", 6, [192, 168, 56, 1], false),
            i("WireGuard Tunnel", "wg0", 53, [10, 6, 0, 2], false),
            i("TAP-Windows Adapter V9", "OpenVPN TAP", 6, [10, 8, 0, 2], false),
            i("Intel Ethernet", "Ethernet", 6, [169, 254, 3, 4], false),
            i("Apple Mobile Device Ethernet", "Ethernet 3", 6, [172, 20, 10, 2], true),
        ];
        let c: Vec<_> = choose(&all).iter().map(|x| x.ip).collect();
        assert_eq!(c, [[192, 168, 137, 1], [172, 20, 10, 2], [192, 168, 1, 20]].map(Ipv4Addr::from));
        // only a Hyper-V external switch: it carries the uplink
        let only = [i("Hyper-V Virtual Ethernet Adapter #2", "vEthernet (External)", 6, [192, 168, 1, 9], true)];
        assert_eq!(choose(&only).len(), 1);
    }

    #[test]
    fn only_neighbours() {
        let w = i("Wi-Fi", "Wi-Fi", 71, [192, 168, 1, 20], true);
        assert!(w.holds([192, 168, 1, 77].into()));
        assert!(!w.holds([192, 168, 2, 77].into()) && !w.holds([8, 8, 8, 8].into()) && !w.holds([127, 0, 0, 1].into()));
        let mut open = i("Wi-Fi", "Wi-Fi", 71, [84, 1, 1, 20], true);
        assert!(!open.holds([84, 1, 1, 21].into()), "a public address");
        (open.ip, open.prefix_len) = ([10, 0, 0, 1].into(), 0);
        assert!(!open.holds([10, 0, 0, 2].into()));
        assert!(Iface::loopback().holds(Ipv4Addr::LOCALHOST));
    }

    #[test]
    fn unknown_is_not_private() {
        let named = ["{AB}".to_owned()];
        assert!(is_public(Some(&named), "{ab}") && !is_public(Some(&named), "{cd}") && is_public(None, "{cd}"));
    }

    #[test]
    fn listing_this_pc_works() {
        assert!(list().iter().all(|x| !x.ip.is_unspecified()));
        assert!(public_adapters().is_ok());
    }
}
