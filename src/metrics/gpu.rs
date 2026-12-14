//! NVIDIA GPUs through NVML.

use std::collections::HashMap;
use std::os::raw::c_uint;

use nvml_wrapper::bitmasks::device::ThrottleReasons;
use nvml_wrapper::enum_wrappers::device::{
    Clock, PcieUtilCounter, TemperatureSensor, TemperatureThreshold,
};
use nvml_wrapper::enums::device::{SampleValue, UsedGpuMemory};
use nvml_wrapper::structs::device::FieldId;
use nvml_wrapper::{Device, Nvml};
use nvml_wrapper_sys::bindings::{NvmlLib, nvmlDevice_t, nvmlReturn_t};
use serde::Serialize;

#[derive(Clone, Default, Serialize)]
pub struct GpuProcess {
    pub pid: u32,
    pub name: String,
    pub user: String,
    /// "C" compute, "G" graphics, "C+G" both.
    pub kind: &'static str,
    pub memory: u64,
    pub sm_pct: u32,
    pub mem_pct: u32,
    pub enc_pct: u32,
    pub dec_pct: u32,
}

#[derive(Clone, Default, Serialize)]
pub struct Gpu {
    pub index: u32,
    pub name: String,
    pub driver: String,
    pub cuda: String,
    pub cores: Option<u32>,
    pub pstate: String,
    /// Graphics / compute engine utilization.
    pub util_pct: u32,
    /// Memory controller utilization.
    pub mem_ctrl_pct: u32,
    pub encoder_pct: Option<u32>,
    pub decoder_pct: Option<u32>,
    pub jpeg_pct: Option<u32>,
    pub ofa_pct: Option<u32>,
    pub mem_total: u64,
    pub mem_used: u64,
    pub temp_c: u32,
    pub temp_mem_c: Option<u32>,
    pub temp_slowdown_c: Option<u32>,
    pub fan_pct: Option<u32>,
    pub power_w: f32,
    pub power_limit_w: f32,
    pub clock_graphics_mhz: u32,
    pub clock_memory_mhz: u32,
    pub clock_video_mhz: u32,
    pub clock_graphics_max_mhz: u32,
    pub clock_memory_max_mhz: u32,
    pub clock_video_max_mhz: u32,
    pub pcie_gen: u32,
    pub pcie_width: u32,
    pub pcie_max_gen: u32,
    pub pcie_max_width: u32,
    pub pcie_rx_bps: f64,
    pub pcie_tx_bps: f64,
    pub throttle: Vec<&'static str>,
    pub processes: Vec<GpuProcess>,
}

/// NVML_FI_DEV_MEMORY_TEMP
const FIELD_MEMORY_TEMP: u32 = 82;

type EngineFn = unsafe extern "C" fn(nvmlDevice_t, *mut c_uint, *mut c_uint) -> nvmlReturn_t;

pub struct GpuCollector {
    nvml: Result<Nvml, String>,
    /// Second handle on the library for calls the safe wrapper does not cover.
    raw: Option<NvmlLib>,
    fixed: HashMap<u32, Gpu>,
    last_sample_us: HashMap<u32, u64>,
}

impl GpuCollector {
    pub fn new() -> Self {
        let nvml = Nvml::init()
            .or_else(|_| {
                Nvml::builder()
                    .lib_path(std::ffi::OsStr::new("libnvidia-ml.so.1"))
                    .init()
            })
            .map_err(|e| format!("NVML unavailable: {e}"));
        // SAFETY: loading the same system library NVML itself was loaded from.
        let raw = nvml
            .as_ref()
            .ok()
            .and_then(|_| unsafe { NvmlLib::new("libnvidia-ml.so.1") }.ok());
        GpuCollector {
            nvml,
            raw,
            fixed: HashMap::new(),
            last_sample_us: HashMap::new(),
        }
    }

    pub fn sample(&mut self) -> (Vec<Gpu>, Option<String>) {
        let nvml = match &self.nvml {
            Ok(n) => n,
            Err(e) => return (Vec::new(), Some(e.clone())),
        };
        let count = match nvml.device_count() {
            Ok(c) => c,
            Err(e) => return (Vec::new(), Some(format!("NVML error: {e}"))),
        };
        let mut out = Vec::new();
        for index in 0..count {
            let Ok(dev) = nvml.device_by_index(index) else {
                continue;
            };
            let fixed = self
                .fixed
                .entry(index)
                .or_insert_with(|| describe(nvml, &dev, index));
            let mut g = fixed.clone();
            read_live(&dev, &mut g);
            if let Some(raw) = &self.raw {
                // SAFETY: the device handle is valid for as long as `nvml`.
                let handle = unsafe { dev.handle() };
                g.jpeg_pct = engine(
                    raw.nvmlDeviceGetJpgUtilization.as_ref().ok().copied(),
                    handle,
                );
                g.ofa_pct = engine(
                    raw.nvmlDeviceGetOfaUtilization.as_ref().ok().copied(),
                    handle,
                );
            }
            let since = self.last_sample_us.get(&index).copied();
            g.processes = processes(&dev, since);
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_micros() as u64);
            self.last_sample_us
                .insert(index, now.saturating_sub(1_000_000));
            out.push(g);
        }
        (out, None)
    }
}

fn engine(f: Option<EngineFn>, handle: nvmlDevice_t) -> Option<u32> {
    let (mut value, mut period) = (0, 0);
    // SAFETY: the handle and both out-pointers are valid for the duration of the call.
    let code = unsafe { f?(handle, &mut value, &mut period) };
    (code == 0).then_some(value)
}

/// Properties that do not change while the process runs.
fn describe(nvml: &Nvml, dev: &Device, index: u32) -> Gpu {
    let cuda = nvml
        .sys_cuda_driver_version()
        .map(|v| format!("{}.{}", v / 1000, (v % 1000) / 10))
        .unwrap_or_default();
    Gpu {
        index,
        name: dev.name().unwrap_or_else(|_| "NVIDIA GPU".into()),
        driver: nvml.sys_driver_version().unwrap_or_default(),
        cuda,
        cores: dev.num_cores().ok(),
        temp_slowdown_c: dev
            .temperature_threshold(TemperatureThreshold::Slowdown)
            .ok(),
        clock_graphics_max_mhz: dev.max_clock_info(Clock::Graphics).unwrap_or(0),
        clock_memory_max_mhz: dev.max_clock_info(Clock::Memory).unwrap_or(0),
        clock_video_max_mhz: dev.max_clock_info(Clock::Video).unwrap_or(0),
        pcie_max_gen: dev.max_pcie_link_gen().unwrap_or(0),
        pcie_max_width: dev.max_pcie_link_width().unwrap_or(0),
        ..Gpu::default()
    }
}

fn read_live(dev: &Device, g: &mut Gpu) {
    if let Ok(u) = dev.utilization_rates() {
        g.util_pct = u.gpu;
        g.mem_ctrl_pct = u.memory;
    }
    g.encoder_pct = dev.encoder_utilization().ok().map(|u| u.utilization);
    g.decoder_pct = dev.decoder_utilization().ok().map(|u| u.utilization);
    if let Ok(m) = dev.memory_info() {
        g.mem_total = m.total;
        g.mem_used = m.used;
    }
    g.temp_c = dev.temperature(TemperatureSensor::Gpu).unwrap_or(0);
    g.temp_mem_c = dev
        .field_values_for(&[FieldId(FIELD_MEMORY_TEMP)])
        .ok()
        .and_then(|v| v.into_iter().next())
        .and_then(|r| r.ok())
        .and_then(|s| match s.value {
            Ok(SampleValue::U32(v)) if v > 0 => Some(v),
            _ => None,
        });
    g.fan_pct = dev.fan_speed(0).ok();
    g.power_w = dev.power_usage().unwrap_or(0) as f32 / 1000.0;
    g.power_limit_w = dev.enforced_power_limit().unwrap_or(0) as f32 / 1000.0;
    g.clock_graphics_mhz = dev.clock_info(Clock::Graphics).unwrap_or(0);
    g.clock_memory_mhz = dev.clock_info(Clock::Memory).unwrap_or(0);
    g.clock_video_mhz = dev.clock_info(Clock::Video).unwrap_or(0);
    g.pcie_gen = dev.current_pcie_link_gen().unwrap_or(0);
    g.pcie_width = dev.current_pcie_link_width().unwrap_or(0);
    // NVML reports KB/s and needs ~20 ms per direction; this runs off the UI thread.
    g.pcie_rx_bps = dev.pcie_throughput(PcieUtilCounter::Receive).unwrap_or(0) as f64 * 1024.0;
    g.pcie_tx_bps = dev.pcie_throughput(PcieUtilCounter::Send).unwrap_or(0) as f64 * 1024.0;
    g.pstate = dev
        .performance_state()
        .map(|p| pstate_name(&format!("{p:?}")))
        .unwrap_or_default();
    if let Ok(r) = dev.current_throttle_reasons() {
        let names = [
            (ThrottleReasons::GPU_IDLE, "idle"),
            (ThrottleReasons::SW_POWER_CAP, "power cap"),
            (ThrottleReasons::HW_SLOWDOWN, "HW slowdown"),
            (ThrottleReasons::SW_THERMAL_SLOWDOWN, "thermal"),
            (ThrottleReasons::HW_THERMAL_SLOWDOWN, "HW thermal"),
            (ThrottleReasons::HW_POWER_BRAKE_SLOWDOWN, "power brake"),
            (ThrottleReasons::APPLICATIONS_CLOCKS_SETTING, "app clocks"),
            (ThrottleReasons::SYNC_BOOST, "sync boost"),
        ];
        g.throttle = names
            .iter()
            .filter(|(f, _)| r.contains(*f))
            .map(|(_, n)| *n)
            .collect();
    }
}

/// NVML's enum prints as words ("Eight"); show the usual "P8".
fn pstate_name(debug: &str) -> String {
    const WORDS: [&str; 16] = [
        "Zero", "One", "Two", "Three", "Four", "Five", "Six", "Seven", "Eight", "Nine", "Ten",
        "Eleven", "Twelve", "Thirteen", "Fourteen", "Fifteen",
    ];
    WORDS
        .iter()
        .position(|w| *w == debug)
        .map(|i| format!("P{i}"))
        .unwrap_or_default()
}

fn processes(dev: &Device, since: Option<u64>) -> Vec<GpuProcess> {
    let mut map: HashMap<u32, GpuProcess> = HashMap::new();
    let lists = [
        (dev.running_compute_processes(), "C"),
        (dev.running_graphics_processes(), "G"),
    ];
    for (list, kind) in lists {
        for p in list.unwrap_or_default() {
            let memory = match p.used_gpu_memory {
                UsedGpuMemory::Used(b) => b,
                UsedGpuMemory::Unavailable => 0,
            };
            map.entry(p.pid)
                .and_modify(|e| {
                    e.kind = "C+G";
                    e.memory = e.memory.max(memory);
                })
                .or_insert(GpuProcess {
                    pid: p.pid,
                    kind,
                    memory,
                    ..GpuProcess::default()
                });
        }
    }
    if !map.is_empty() {
        // Fails with NotFound when no process used the GPU in the window.
        for s in dev.process_utilization_stats(since).unwrap_or_default() {
            if let Some(p) = map.get_mut(&s.pid) {
                p.sm_pct = s.sm_util.min(100);
                p.mem_pct = s.mem_util.min(100);
                p.enc_pct = s.enc_util.min(100);
                p.dec_pct = s.dec_util.min(100);
            }
        }
    }
    let mut out: Vec<GpuProcess> = map.into_values().collect();
    out.sort_by_key(|p| (std::cmp::Reverse(p.memory), p.pid));
    out
}
