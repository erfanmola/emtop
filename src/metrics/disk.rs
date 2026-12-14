use std::collections::{HashMap, HashSet};
use std::ffi::CString;
use std::fs;
use std::time::{Duration, Instant};

use serde::Serialize;

use super::{TempSensor, rate, read_string, read_u64};

#[derive(Clone, Serialize)]
pub struct Filesystem {
    pub mount: String,
    pub device: String,
    pub fstype: String,
    pub total: u64,
    pub used: u64,
    pub available: u64,
}

impl Filesystem {
    /// Share of the space visible to unprivileged users, as `df` reports it.
    pub fn used_fraction(&self) -> f64 {
        let usable = self.used + self.available;
        if usable == 0 {
            0.0
        } else {
            self.used as f64 / usable as f64
        }
    }
}

#[derive(Clone, Serialize)]
pub struct Partition {
    pub name: String,
    pub fstype: String,
    pub label: String,
    pub size: u64,
}

#[derive(Clone, Serialize)]
pub struct DiskIo {
    pub name: String,
    pub model: String,
    pub size: u64,
    pub read_bps: f64,
    pub write_bps: f64,
    pub read_iops: f64,
    pub write_iops: f64,
    pub busy_pct: f32,
    pub temp_c: Option<f32>,
}

#[derive(Clone, Copy, Default)]
struct Counters {
    reads: u64,
    sectors_read: u64,
    writes: u64,
    sectors_written: u64,
    io_ms: u64,
}

#[derive(Default)]
pub struct DiskCollector {
    prev: HashMap<String, Counters>,
    filesystems: Vec<Filesystem>,
    unmounted: Vec<Partition>,
    /// name, model, size, nvme controller
    devices: Vec<(String, String, u64, String)>,
    scanned: Option<Instant>,
}

impl DiskCollector {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn sample(
        &mut self,
        dt: f64,
        sensors: &[TempSensor],
    ) -> (Vec<Filesystem>, Vec<Partition>, Vec<DiskIo>) {
        if self
            .scanned
            .is_none_or(|t| t.elapsed() > Duration::from_secs(5))
        {
            self.scanned = Some(Instant::now());
            self.scan();
        }

        let stats = fs::read_to_string("/proc/diskstats").unwrap_or_default();
        let mut now = HashMap::new();
        for line in stats.lines() {
            let f: Vec<&str> = line.split_ascii_whitespace().collect();
            if f.len() < 13 || !self.devices.iter().any(|d| d.0 == f[2]) {
                continue;
            }
            let n = |i: usize| f[i].parse::<u64>().unwrap_or(0);
            now.insert(
                f[2].to_string(),
                Counters {
                    reads: n(3),
                    sectors_read: n(5),
                    writes: n(7),
                    sectors_written: n(9),
                    io_ms: n(12),
                },
            );
        }

        let disks = self
            .devices
            .iter()
            .map(|(name, model, size, controller)| {
                let c = now.get(name).copied().unwrap_or_default();
                let p = self.prev.get(name).copied();
                let dt = if p.is_some() { dt } else { 0.0 };
                let p = p.unwrap_or_default();
                DiskIo {
                    name: name.clone(),
                    model: model.clone(),
                    size: *size,
                    read_bps: rate(c.sectors_read, p.sectors_read, dt) * 512.0,
                    write_bps: rate(c.sectors_written, p.sectors_written, dt) * 512.0,
                    read_iops: rate(c.reads, p.reads, dt),
                    write_iops: rate(c.writes, p.writes, dt),
                    busy_pct: (rate(c.io_ms, p.io_ms, dt) / 10.0).min(100.0) as f32,
                    temp_c: sensors
                        .iter()
                        .find(|s| s.chip == "nvme" && s.device == *controller)
                        .map(|s| s.temp_c),
                }
            })
            .collect();
        self.prev = now;
        (self.filesystems.clone(), self.unmounted.clone(), disks)
    }

    fn scan(&mut self) {
        let mounts = fs::read_to_string("/proc/self/mounts").unwrap_or_default();
        let mut seen = HashSet::new();
        self.filesystems.clear();
        for line in mounts.lines() {
            let mut it = line.split_ascii_whitespace();
            let (Some(device), Some(mount), Some(fstype)) = (it.next(), it.next(), it.next())
            else {
                continue;
            };
            // Only local block devices: statvfs on a dead network mount would stall sampling.
            let local = (device.starts_with("/dev/") && !device.starts_with("/dev/loop"))
                || fstype == "zfs";
            if !local || !seen.insert(device.to_string()) {
                continue;
            }
            let mount = unescape(mount);
            if let Some((total, used, available)) = statvfs(&mount) {
                self.filesystems.push(Filesystem {
                    mount,
                    device: device.to_string(),
                    fstype: fstype.to_string(),
                    total,
                    used,
                    available,
                });
            }
        }
        self.filesystems.sort_by(|a, b| a.mount.cmp(&b.mount));

        // major:minor of everything that is mounted or used as swap
        let mut busy: HashSet<String> = fs::read_to_string("/proc/self/mountinfo")
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.split_ascii_whitespace().nth(2).map(str::to_string))
            .collect();
        let swaps = fs::read_to_string("/proc/swaps").unwrap_or_default();

        self.devices.clear();
        self.unmounted.clear();
        let Ok(blocks) = fs::read_dir("/sys/block") else {
            return;
        };
        let mut names: Vec<String> = blocks
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .collect();
        names.sort();
        for name in names {
            if ["loop", "ram", "zram", "sr", "fd"]
                .iter()
                .any(|p| name.starts_with(p))
            {
                continue;
            }
            let base = format!("/sys/block/{name}");
            let size = read_u64(format!("{base}/size")).unwrap_or(0) * 512;
            if size == 0 {
                continue;
            }
            let controller = fs::canonicalize(format!("{base}/device"))
                .ok()
                .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                .unwrap_or_default();
            let model = read_string(format!("{base}/device/model")).unwrap_or_default();
            self.devices
                .push((name.clone(), model.trim().to_string(), size, controller));

            let Ok(children) = fs::read_dir(&base) else {
                continue;
            };
            let mut parts: Vec<String> = children
                .flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| n.starts_with(&name))
                .collect();
            parts.sort();
            for part in parts {
                let Some(devno) = read_string(format!("{base}/{part}/dev")) else {
                    continue;
                };
                if busy.remove(&devno) || swaps.contains(&format!("/dev/{part} ")) {
                    continue;
                }
                let udev = read_string(format!("/run/udev/data/b{devno}")).unwrap_or_default();
                let prop = |key: &str| {
                    udev.lines()
                        .find_map(|l| l.strip_prefix("E:")?.strip_prefix(key)?.strip_prefix('='))
                        .unwrap_or_default()
                        .to_string()
                };
                let fstype = prop("ID_FS_TYPE");
                if fstype.is_empty() || fstype == "swap" {
                    continue;
                }
                self.unmounted.push(Partition {
                    size: read_u64(format!("{base}/{part}/size")).unwrap_or(0) * 512,
                    label: prop("ID_FS_LABEL"),
                    fstype,
                    name: part,
                });
            }
        }
    }
}

fn statvfs(path: &str) -> Option<(u64, u64, u64)> {
    let c = CString::new(path).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 || s.f_blocks == 0 {
        return None;
    }
    let unit = s.f_frsize as u64;
    let total = s.f_blocks as u64 * unit;
    let free = s.f_bfree as u64 * unit;
    Some((total, total.saturating_sub(free), s.f_bavail as u64 * unit))
}

/// /proc/mounts escapes spaces and friends as octal.
fn unescape(s: &str) -> String {
    s.replace("\\040", " ")
        .replace("\\011", "\t")
        .replace("\\012", "\n")
        .replace("\\134", "\\")
}
