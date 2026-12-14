use std::fs;
use std::path::PathBuf;

use serde::Serialize;

use super::{TempSensor, read_string, read_u64};

/// Percentages of one CPU (or of all CPUs together) over the last interval.
#[derive(Clone, Copy, Default, Serialize)]
pub struct CpuUsage {
    pub total: f32,
    pub user: f32,
    pub system: f32,
    pub irq: f32,
    pub iowait: f32,
    pub steal: f32,
}

#[derive(Clone, Default, Serialize)]
pub struct Core {
    /// Logical CPU number.
    pub id: usize,
    pub core_id: u32,
    /// "P", "E" on hybrid Intel parts, empty otherwise.
    pub kind: &'static str,
    pub usage: CpuUsage,
    pub freq_mhz: u32,
    pub temp_c: Option<f32>,
}

#[derive(Clone, Default, Serialize)]
pub struct Cpu {
    pub model: String,
    pub usage: CpuUsage,
    pub cores: Vec<Core>,
    pub temp_c: Option<f32>,
    pub power_w: Option<f32>,
    /// Why `power_w` is missing.
    pub power_note: Option<&'static str>,
    pub max_freq_mhz: u32,
    pub load: [f64; 3],
    pub procs_running: u32,
    pub procs_blocked: u32,
}

#[derive(Clone, Copy, Default)]
struct Ticks([u64; 8]);

impl Ticks {
    fn usage(self, before: Ticks) -> CpuUsage {
        let mut d = [0u64; 8];
        for i in 0..8 {
            d[i] = self.0[i].saturating_sub(before.0[i]);
        }
        let total: u64 = d.iter().sum();
        if total == 0 {
            return CpuUsage::default();
        }
        let pct = |v: u64| v as f32 * 100.0 / total as f32;
        let [user, nice, system, idle, iowait, irq, softirq, steal] = d;
        CpuUsage {
            total: pct(total - idle - iowait),
            user: pct(user + nice),
            system: pct(system),
            irq: pct(irq + softirq),
            iowait: pct(iowait),
            steal: pct(steal),
        }
    }
}

struct CoreStatic {
    core_id: u32,
    kind: &'static str,
    freq_path: PathBuf,
}

pub struct CpuCollector {
    model: String,
    cores: Vec<CoreStatic>,
    prev_total: Ticks,
    prev: Vec<Ticks>,
    prev_energy: Option<u64>,
    energy_range: u64,
    max_freq_mhz: u32,
}

const RAPL: &str = "/sys/class/powercap/intel-rapl:0";

impl CpuCollector {
    pub fn new() -> Self {
        let info = fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
        let model = info
            .lines()
            .find(|l| l.starts_with("model name"))
            .and_then(|l| l.split_once(':'))
            .map(|(_, v)| v.trim().to_string())
            // ARM and RISC-V have no "model name"; boards name themselves instead.
            .or_else(|| {
                read_string("/proc/device-tree/model").map(|s| s.trim_end_matches('\0').to_string())
            })
            .unwrap_or_else(|| "CPU".into());
        let performance = cpu_list("/sys/devices/cpu_core/cpus");
        let efficiency = cpu_list("/sys/devices/cpu_atom/cpus");
        let count = unsafe { libc::sysconf(libc::_SC_NPROCESSORS_CONF) }.max(1) as usize;
        let cores = (0..count)
            .map(|i| {
                let base = format!("/sys/devices/system/cpu/cpu{i}");
                CoreStatic {
                    core_id: read_u64(format!("{base}/topology/core_id")).unwrap_or(i as u64)
                        as u32,
                    kind: if efficiency.is_empty() {
                        ""
                    } else if efficiency.contains(&i) {
                        "E"
                    } else if performance.contains(&i) {
                        "P"
                    } else {
                        ""
                    },
                    freq_path: format!("{base}/cpufreq/scaling_cur_freq").into(),
                }
            })
            .collect();
        CpuCollector {
            model,
            cores,
            prev_total: Ticks::default(),
            prev: vec![Ticks::default(); count],
            prev_energy: None,
            energy_range: read_u64(format!("{RAPL}/max_energy_range_uj")).unwrap_or(u64::MAX),
            max_freq_mhz: (read_u64("/sys/devices/system/cpu/cpu0/cpufreq/cpuinfo_max_freq")
                .unwrap_or(0)
                / 1000) as u32,
        }
    }

    pub fn sample(&mut self, dt: f64, sensors: &[TempSensor]) -> Cpu {
        let mut cpu = Cpu {
            model: self.model.clone(),
            max_freq_mhz: self.max_freq_mhz,
            cores: self
                .cores
                .iter()
                .enumerate()
                .map(|(id, c)| Core {
                    id,
                    core_id: c.core_id,
                    kind: c.kind,
                    freq_mhz: (read_u64(&c.freq_path).unwrap_or(0) / 1000) as u32,
                    ..Core::default()
                })
                .collect(),
            ..Cpu::default()
        };

        let stat = fs::read_to_string("/proc/stat").unwrap_or_default();
        for line in stat.lines() {
            let mut it = line.split_ascii_whitespace();
            let Some(key) = it.next() else { continue };
            if let Some(n) = key.strip_prefix("cpu") {
                let mut t = Ticks::default();
                for (slot, v) in t.0.iter_mut().zip(it) {
                    *slot = v.parse().unwrap_or(0);
                }
                if n.is_empty() {
                    if dt > 0.0 {
                        cpu.usage = t.usage(self.prev_total);
                    }
                    self.prev_total = t;
                } else if let Ok(i) = n.parse::<usize>()
                    && i < self.prev.len()
                {
                    if dt > 0.0 {
                        cpu.cores[i].usage = t.usage(self.prev[i]);
                    }
                    self.prev[i] = t;
                }
            } else if key == "procs_running" {
                cpu.procs_running = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
            } else if key == "procs_blocked" {
                cpu.procs_blocked = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
            }
        }

        if let Some(s) = read_string("/proc/loadavg") {
            for (slot, v) in cpu.load.iter_mut().zip(s.split_ascii_whitespace()) {
                *slot = v.parse().unwrap_or(0.0);
            }
        }

        // Intel reports "Package id 0" and "Core N"; AMD reports Tctl/Tdie.
        for s in sensors
            .iter()
            .filter(|s| s.chip == "coretemp" || s.chip == "k10temp")
        {
            if s.label.starts_with("Package") || s.label == "Tctl" || s.label == "Tdie" {
                cpu.temp_c.get_or_insert(s.temp_c);
            } else if let Some(n) = s
                .label
                .strip_prefix("Core ")
                .and_then(|n| n.parse::<u32>().ok())
            {
                for c in cpu.cores.iter_mut().filter(|c| c.core_id == n) {
                    c.temp_c = Some(s.temp_c);
                }
            }
        }

        if cpu.temp_c.is_none() {
            cpu.temp_c = sensors
                .iter()
                .find(|s| matches!(s.chip.as_str(), "cpu_thermal" | "soc_thermal" | "zenpower"))
                .map(|s| s.temp_c);
        }

        match fs::read_to_string(format!("{RAPL}/energy_uj")) {
            Ok(s) => {
                if let Ok(now) = s.trim().parse::<u64>() {
                    if let Some(before) = self.prev_energy.filter(|_| dt > 0.0) {
                        let delta = if now >= before {
                            now - before
                        } else {
                            self.energy_range.saturating_sub(before) + now
                        };
                        cpu.power_w = Some((delta as f64 / 1e6 / dt) as f32);
                    }
                    self.prev_energy = Some(now);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                cpu.power_note = Some("root only (see README)");
            }
            Err(_) => cpu.power_note = Some("not exposed"),
        }
        cpu
    }
}

fn cpu_list(path: &str) -> Vec<usize> {
    parse_list(&read_string(path).unwrap_or_default())
}

/// Parses a kernel CPU list such as "0-11,14".
fn parse_list(list: &str) -> Vec<usize> {
    let mut out = Vec::new();
    for part in list.split(',') {
        let (a, b) = part.split_once('-').unwrap_or((part, part));
        if let (Ok(a), Ok(b)) = (a.parse::<usize>(), b.parse::<usize>()) {
            out.extend(a..=b);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kernel_cpu_lists() {
        assert_eq!(parse_list("0-3,6"), [0, 1, 2, 3, 6]);
        assert_eq!(parse_list("5"), [5]);
        assert!(parse_list("").is_empty());
    }

    #[test]
    fn usage_splits_busy_and_idle() {
        let before = Ticks::default();
        let now = Ticks([30, 0, 10, 50, 10, 0, 0, 0]);
        let u = now.usage(before);
        assert_eq!(
            (u.total, u.user, u.system, u.iowait),
            (40.0, 30.0, 10.0, 10.0)
        );
    }
}
