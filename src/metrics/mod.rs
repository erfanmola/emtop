//! Metric collection. Everything is read straight from /proc, /sys and NVML.

mod cpu;
#[cfg(any(test, feature = "demo"))]
pub mod demo;
mod disk;
mod gpu;
mod memory;
mod net;
mod procs;
mod sensors;

use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;

pub use cpu::{Cpu, CpuUsage};
pub use disk::{DiskIo, Filesystem, Partition};
pub use gpu::Gpu;
pub use memory::Memory;
pub use net::Interface;
pub use procs::Process;
pub use sensors::{Fan, TempSensor};

#[derive(Clone, Default, Serialize)]
pub struct Host {
    pub hostname: String,
    pub os: String,
    pub kernel: String,
    pub uptime_secs: u64,
}

#[derive(Clone, Default, Serialize)]
pub struct Snapshot {
    pub seq: u64,
    pub timestamp_ms: u64,
    pub interval_ms: u64,
    /// Time the collectors needed to produce this snapshot.
    pub collect_ms: f32,
    pub host: Host,
    pub cpu: Cpu,
    pub memory: Memory,
    pub gpus: Vec<Gpu>,
    pub gpu_error: Option<String>,
    pub filesystems: Vec<Filesystem>,
    pub unmounted: Vec<Partition>,
    pub disks: Vec<DiskIo>,
    pub networks: Vec<Interface>,
    pub sensors: Vec<TempSensor>,
    pub fans: Vec<Fan>,
    #[serde(skip)]
    pub processes: Vec<Process>,
}

#[derive(Clone, Copy)]
pub struct SampleOptions {
    pub processes: bool,
    pub threads: bool,
}

pub struct Sampler {
    host: Host,
    cpu: cpu::CpuCollector,
    disk: disk::DiskCollector,
    net: net::NetCollector,
    sensors: sensors::SensorCollector,
    gpu: gpu::GpuCollector,
    procs: procs::ProcCollector,
    last: Option<Instant>,
    seq: u64,
}

impl Sampler {
    pub fn new() -> Self {
        let os = read_string("/etc/os-release")
            .and_then(|s| {
                s.lines().find_map(|l| {
                    l.strip_prefix("PRETTY_NAME=")
                        .map(|v| v.trim_matches('"').to_string())
                })
            })
            .unwrap_or_else(|| "Linux".into());
        Sampler {
            host: Host {
                hostname: read_string("/proc/sys/kernel/hostname").unwrap_or_default(),
                os,
                kernel: read_string("/proc/sys/kernel/osrelease").unwrap_or_default(),
                uptime_secs: 0,
            },
            cpu: cpu::CpuCollector::new(),
            disk: disk::DiskCollector::new(),
            net: net::NetCollector::new(),
            sensors: sensors::SensorCollector::new(),
            gpu: gpu::GpuCollector::new(),
            procs: procs::ProcCollector::new(),
            last: None,
            seq: 0,
        }
    }

    pub fn sample(&mut self, opts: SampleOptions) -> Snapshot {
        let started = Instant::now();
        // Seconds since the previous sample; zero on the first one, which makes rates zero.
        let dt = self
            .last
            .map_or(0.0, |l| started.duration_since(l).as_secs_f64());
        self.last = Some(started);
        self.seq += 1;

        let (sensors, fans) = self.sensors.sample();
        let cpu = self.cpu.sample(dt, &sensors);
        let memory = memory::sample();
        let (filesystems, unmounted, disks) = self.disk.sample(dt, &sensors);
        let networks = self.net.sample(dt);
        let (mut gpus, gpu_error) = self.gpu.sample();

        let mut processes = if opts.processes {
            self.procs.sample(memory.total, opts.threads)
        } else {
            Vec::new()
        };
        self.procs.join_gpu(&mut processes, &mut gpus);

        let mut host = self.host.clone();
        host.uptime_secs = read_string("/proc/uptime")
            .and_then(|s| s.split('.').next().and_then(|v| v.parse().ok()))
            .unwrap_or(0);

        Snapshot {
            seq: self.seq,
            timestamp_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as u64),
            interval_ms: (dt * 1000.0) as u64,
            collect_ms: started.elapsed().as_secs_f32() * 1000.0,
            host,
            cpu,
            memory,
            gpus,
            gpu_error,
            filesystems,
            unmounted,
            disks,
            networks,
            sensors,
            fans,
            processes,
        }
    }
}

/// Reads a small text file and trims trailing whitespace.
pub(crate) fn read_string(path: impl AsRef<Path>) -> Option<String> {
    let mut s = String::new();
    File::open(path).ok()?.read_to_string(&mut s).ok()?;
    s.truncate(s.trim_end().len());
    Some(s)
}

pub(crate) fn read_u64(path: impl AsRef<Path>) -> Option<u64> {
    read_string(path)?.parse().ok()
}

/// Rate per second from two monotonically increasing counters.
pub(crate) fn rate(now: u64, before: u64, dt: f64) -> f64 {
    if dt <= 0.0 {
        0.0
    } else {
        now.saturating_sub(before) as f64 / dt
    }
}
