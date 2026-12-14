use std::collections::HashMap;
use std::ffi::CStr;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::time::{Duration, Instant};

use serde::Serialize;

use super::{rate, read_string};

#[derive(Clone, Serialize)]
pub struct Interface {
    pub name: String,
    pub up: bool,
    pub physical: bool,
    pub speed_mbps: Option<u32>,
    pub addresses: Vec<String>,
    pub rx_bps: f64,
    pub tx_bps: f64,
    pub rx_total: u64,
    pub tx_total: u64,
}

#[derive(Default)]
pub struct NetCollector {
    prev: HashMap<String, (u64, u64)>,
    addresses: HashMap<String, Vec<String>>,
    addresses_read: Option<Instant>,
}

impl NetCollector {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn sample(&mut self, dt: f64) -> Vec<Interface> {
        if self
            .addresses_read
            .is_none_or(|t| t.elapsed() > Duration::from_secs(5))
        {
            self.addresses_read = Some(Instant::now());
            self.addresses = addresses();
        }
        let text = std::fs::read_to_string("/proc/net/dev").unwrap_or_default();
        let mut out = Vec::new();
        let mut now = HashMap::new();
        for line in text.lines().skip(2) {
            let Some((name, rest)) = line.split_once(':') else {
                continue;
            };
            let name = name.trim().to_string();
            if name == "lo" {
                continue;
            }
            let f: Vec<u64> = rest
                .split_ascii_whitespace()
                .map(|v| v.parse().unwrap_or(0))
                .collect();
            if f.len() < 9 {
                continue;
            }
            let (rx, tx) = (f[0], f[8]);
            let before = self.prev.get(&name).copied();
            let dt = if before.is_some() { dt } else { 0.0 };
            let (prx, ptx) = before.unwrap_or_default();
            now.insert(name.clone(), (rx, tx));
            let base = format!("/sys/class/net/{name}");
            let state = read_string(format!("{base}/operstate")).unwrap_or_default();
            out.push(Interface {
                // tunnels report "unknown" while working
                up: state == "up" || state == "unknown",
                physical: std::path::Path::new(&format!("{base}/device")).exists(),
                speed_mbps: read_string(format!("{base}/speed"))
                    .and_then(|s| s.parse::<i64>().ok())
                    .filter(|v| *v > 0)
                    .map(|v| v as u32),
                addresses: self.addresses.get(&name).cloned().unwrap_or_default(),
                rx_bps: rate(rx, prx, dt),
                tx_bps: rate(tx, ptx, dt),
                rx_total: rx,
                tx_total: tx,
                name,
            });
        }
        self.prev = now;
        out.sort_by(|a, b| (!a.physical, !a.up, &a.name).cmp(&(!b.physical, !b.up, &b.name)));
        out
    }
}

fn addresses() -> HashMap<String, Vec<String>> {
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut head) } != 0 {
        return out;
    }
    let mut cur = head;
    while !cur.is_null() {
        // SAFETY: getifaddrs returns a valid linked list until freeifaddrs.
        let ifa = unsafe { &*cur };
        cur = ifa.ifa_next;
        if ifa.ifa_addr.is_null() || ifa.ifa_name.is_null() {
            continue;
        }
        let name = unsafe { CStr::from_ptr(ifa.ifa_name) }
            .to_string_lossy()
            .into_owned();
        let family = unsafe { (*ifa.ifa_addr).sa_family } as i32;
        let addr = if family == libc::AF_INET {
            let a = unsafe { &*(ifa.ifa_addr as *const libc::sockaddr_in) };
            Some(Ipv4Addr::from(u32::from_be(a.sin_addr.s_addr)).to_string())
        } else if family == libc::AF_INET6 {
            let a = unsafe { &*(ifa.ifa_addr as *const libc::sockaddr_in6) };
            let ip = Ipv6Addr::from(a.sin6_addr.s6_addr);
            // link-local addresses are noise
            ((ip.segments()[0] & 0xffc0) != 0xfe80).then(|| ip.to_string())
        } else {
            None
        };
        if let Some(a) = addr {
            out.entry(name).or_default().push(a);
        }
    }
    unsafe { libc::freeifaddrs(head) };
    out
}
