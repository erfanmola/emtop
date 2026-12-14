//! Invented but plausible data, for screenshots and for render tests.
//!
//! Compiled only with `--features demo` or under `cargo test`, so a release
//! binary cannot show anything but the real machine.

use std::time::{SystemTime, UNIX_EPOCH};

use super::cpu::{Core, Cpu, CpuUsage};
use super::gpu::GpuProcess;
use super::{DiskIo, Fan, Filesystem, Gpu, Host, Interface, Memory, Process, Snapshot, TempSensor};

const GIB: u64 = 1 << 30;
const MIB: u64 = 1 << 20;

/// Deterministic jitter in 0..1.
fn noise(t: i64, seed: u64) -> f32 {
    let mut x = (t as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ seed.wrapping_mul(0xC2B2_AE3D);
    x ^= x >> 29;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 32;
    (x % 10_000) as f32 / 10_000.0
}

fn wave(t: i64, period: f32, phase: f32) -> f32 {
    0.5 + 0.5 * ((t as f32 / period + phase) * std::f32::consts::TAU).sin()
}

/// Jitter that changes gently from one tick to the next.
fn drift(t: i64, seed: u64) -> f32 {
    let (a, f) = (t.div_euclid(6), t.rem_euclid(6) as f32 / 6.0);
    noise(a, seed) * (1.0 - f) + noise(a + 1, seed) * f
}

/// Share of the machine a build is using: it comes and goes.
fn build(t: i64) -> f32 {
    match (t + 70).rem_euclid(150) {
        0..=54 => 1.0,
        55..=60 => 0.5,
        _ => 0.0,
    }
}

fn usage(total: f32) -> CpuUsage {
    let total = total.clamp(0.0, 100.0);
    CpuUsage {
        total,
        user: total * 0.82,
        system: total * 0.14,
        irq: total * 0.02,
        iowait: total * 0.02,
        steal: 0.0,
    }
}

fn cpu(t: i64) -> Cpu {
    let busy = 8.0 + 14.0 * wave(t, 90.0, 0.1) + 52.0 * build(t);
    let cores: Vec<Core> = (0..20)
        .map(|id| {
            let seed = id as u64 + 11;
            let load = (busy * (0.45 + 1.1 * drift(t, seed)) + 6.0 * noise(t, seed)).min(100.0);
            let performance = id < 12;
            Core {
                id,
                core_id: if performance {
                    (id / 2 * 4) as u32
                } else {
                    (id + 12) as u32
                },
                kind: if performance { "P" } else { "E" },
                usage: usage(load),
                freq_mhz: if load > 25.0 {
                    if performance { 5100 } else { 3900 }
                } else {
                    800 + (load * 90.0) as u32
                },
                temp_c: Some((36.0 + load * 0.38 + 3.0 * noise(t, seed + 100)).round()),
            }
        })
        .collect();
    let total = cores.iter().map(|c| c.usage.total).sum::<f32>() / cores.len() as f32;
    Cpu {
        model: "Intel(R) Core(TM) i5-14600K".into(),
        usage: usage(total),
        temp_c: Some((38.0 + total * 0.42).round()),
        power_w: Some(28.0 + total * 1.45),
        power_note: None,
        max_freq_mhz: 5300,
        load: [
            total as f64 / 9.0,
            total as f64 / 11.0 + 0.4,
            total as f64 / 14.0 + 0.6,
        ],
        procs_running: 1 + (total / 8.0) as u32,
        procs_blocked: 0,
        cores,
    }
}

fn gpu(t: i64) -> Gpu {
    // Training steps with a short pause for every checkpoint.
    let pause = (t + 17).rem_euclid(63) < 4;
    let util = if pause {
        6 + (20.0 * noise(t, 3)) as u32
    } else {
        91 + (9.0 * drift(t, 4)) as u32
    };
    let process = |pid, name: &str, kind, memory, sm, enc| GpuProcess {
        pid,
        name: name.into(),
        user: "dev".into(),
        kind,
        memory,
        sm_pct: sm,
        mem_pct: sm / 2,
        enc_pct: enc,
        dec_pct: 0,
    };
    Gpu {
        index: 0,
        name: "NVIDIA GeForce RTX 3090".into(),
        driver: "620.85".into(),
        cuda: "13.5".into(),
        cores: Some(10496),
        pstate: "P2".into(),
        util_pct: util,
        mem_ctrl_pct: util * 3 / 5,
        encoder_pct: Some((30.0 + 20.0 * drift(t, 5)) as u32),
        decoder_pct: Some((12.0 * drift(t, 6)) as u32),
        jpeg_pct: Some(0),
        ofa_pct: Some(0),
        mem_total: 24 * GIB,
        mem_used: 18 * GIB + (900.0 * MIB as f32 * wave(t, 70.0, 0.3)) as u64,
        temp_c: 61 + util / 10 + (3.0 * wave(t, 120.0, 0.0)) as u32,
        temp_mem_c: None,
        temp_slowdown_c: Some(95),
        fan_pct: Some(42 + util / 6),
        power_w: 90.0 + util as f32 * 2.45 + 12.0 * noise(t, 7),
        power_limit_w: 370.0,
        clock_graphics_mhz: 1860,
        clock_memory_mhz: 9501,
        clock_video_mhz: 1650,
        clock_graphics_max_mhz: 2115,
        clock_memory_max_mhz: 9751,
        clock_video_max_mhz: 1965,
        pcie_gen: 4,
        pcie_width: 16,
        pcie_max_gen: 4,
        pcie_max_width: 16,
        pcie_rx_bps: 1.2e9 * (0.3 + drift(t, 8) as f64),
        pcie_tx_bps: 2.4e8 * (0.3 + drift(t, 9) as f64),
        throttle: if util > 97 {
            vec!["power cap"]
        } else {
            Vec::new()
        },
        processes: vec![
            process(38112, "python", "C", 17 * GIB, util.saturating_sub(6), 0),
            process(39880, "ffmpeg", "C", 612 * MIB, 4, 38),
            process(2905, "firefox", "G", 388 * MIB, 2, 0),
        ],
    }
}

/// pid, parent, user, command, CPU%, resident MiB, threads, follows the build
type Row = (u32, u32, &'static str, &'static str, f32, u64, u32, bool);

const PROCESSES: &[Row] = &[
    (
        1,
        0,
        "root",
        "/usr/lib/systemd/systemd --system",
        0.0,
        13,
        1,
        false,
    ),
    (
        402,
        1,
        "root",
        "/usr/lib/systemd/systemd-journald",
        0.3,
        48,
        1,
        false,
    ),
    (
        441,
        1,
        "root",
        "/usr/lib/systemd/systemd-udevd",
        0.0,
        9,
        1,
        false,
    ),
    (
        611,
        1,
        "dbus",
        "/usr/bin/dbus-broker-launch --scope system",
        0.1,
        6,
        1,
        false,
    ),
    (
        640,
        1,
        "root",
        "/usr/bin/NetworkManager --no-daemon",
        0.2,
        21,
        4,
        false,
    ),
    (
        812,
        1,
        "root",
        "sshd: /usr/bin/sshd -D [listener]",
        0.0,
        7,
        1,
        false,
    ),
    (
        901,
        1,
        "root",
        "/usr/bin/dockerd -H fd://",
        1.1,
        96,
        34,
        false,
    ),
    (
        977,
        901,
        "root",
        "containerd --config /run/docker/containerd.toml",
        0.7,
        52,
        28,
        false,
    ),
    (
        1103,
        1,
        "http",
        "nginx: master process /usr/bin/nginx",
        0.0,
        8,
        1,
        false,
    ),
    (
        1104,
        1103,
        "http",
        "nginx: worker process",
        1.8,
        19,
        1,
        false,
    ),
    (
        1502,
        977,
        "postgres",
        "postgres -D /var/lib/postgres/data",
        0.4,
        142,
        1,
        false,
    ),
    (
        1544,
        1502,
        "postgres",
        "postgres: checkpointer",
        0.2,
        38,
        1,
        false,
    ),
    (
        1551,
        1502,
        "postgres",
        "postgres: app app 172.18.0.4(51022) idle",
        3.2,
        74,
        1,
        false,
    ),
    (
        1730,
        1,
        "ollama",
        "/usr/bin/ollama serve",
        0.1,
        58,
        19,
        false,
    ),
    (
        2210,
        812,
        "dev",
        "sshd-session: dev@pts/0",
        0.2,
        8,
        1,
        false,
    ),
    (2214, 2210, "dev", "-zsh", 0.0, 9, 1, false),
    (2300, 2214, "dev", "tmux new -s work", 0.3, 12, 1, false),
    (
        2905,
        1,
        "dev",
        "/usr/lib/firefox/firefox",
        4.6,
        912,
        88,
        false,
    ),
    (3110, 2300, "dev", "nvim src/main.rs", 0.9, 64, 3, false),
    (3188, 3110, "dev", "rust-analyzer", 7.5, 1640, 24, false),
    (
        38112,
        2300,
        "dev",
        "python train.py --config configs/vit-large.yaml",
        112.0,
        4380,
        42,
        false,
    ),
    (
        38140,
        38112,
        "dev",
        "python train.py (dataloader 0)",
        46.0,
        690,
        3,
        false,
    ),
    (
        38141,
        38112,
        "dev",
        "python train.py (dataloader 1)",
        41.0,
        688,
        3,
        false,
    ),
    (
        38142,
        38112,
        "dev",
        "python train.py (dataloader 2)",
        44.0,
        701,
        3,
        false,
    ),
    (
        39880,
        2300,
        "dev",
        "ffmpeg -hwaccel cuda -i input.mkv -c:v hevc_nvenc out.mp4",
        38.0,
        402,
        17,
        false,
    ),
    (
        40210,
        2214,
        "dev",
        "node server.js --port 3000",
        6.4,
        214,
        11,
        false,
    ),
    (
        41201,
        2300,
        "dev",
        "cargo build --release",
        3.0,
        182,
        9,
        true,
    ),
    (
        41240,
        41201,
        "dev",
        "rustc --crate-name ratatui --edition=2024",
        196.0,
        820,
        8,
        true,
    ),
    (
        41241,
        41201,
        "dev",
        "rustc --crate-name serde_derive --edition=2021",
        143.0,
        610,
        8,
        true,
    ),
    (
        41255,
        41201,
        "dev",
        "rustc --crate-name crossterm --edition=2021",
        98.0,
        344,
        6,
        true,
    ),
    (
        41260,
        41201,
        "dev",
        "rustc --crate-name toml --edition=2024",
        87.0,
        291,
        6,
        true,
    ),
    (
        41277,
        41201,
        "dev",
        "rustc --crate-name libc --edition=2021",
        71.0,
        188,
        4,
        true,
    ),
    (44001, 2214, "dev", "emtop", 0.9, 11, 4, false),
];

fn processes(t: i64, total: u64, gpu: &Gpu) -> Vec<Process> {
    PROCESSES
        .iter()
        .filter(|r| !r.7 || build(t) > 0.0)
        .map(|&(pid, ppid, user, command, cpu, mib, threads, _)| {
            let program = command.split_whitespace().next().unwrap_or(command);
            let name = program
                .rsplit('/')
                .next()
                .unwrap_or(program)
                .trim_start_matches('-')
                .trim_end_matches(':');
            let cpu_pct = cpu * (0.75 + 0.5 * drift(t, pid as u64));
            let on_gpu = gpu.processes.iter().find(|p| p.pid == pid);
            let rss = mib * MIB;
            Process {
                pid,
                ppid,
                uid: if user == "dev" { 1000 } else { 0 },
                user: user.into(),
                name: name.into(),
                command: command.into(),
                state: if cpu_pct > 40.0 { 'R' } else { 'S' },
                priority: 20,
                nice: 0,
                threads,
                virt: rss * 4 + 200 * MIB,
                rss,
                shared: rss / 5,
                cpu_pct,
                mem_pct: (rss as f64 * 100.0 / total as f64) as f32,
                cpu_secs: (pid % 97) as f64 * 3.7 + cpu as f64 * (t + 900) as f64 / 100.0,
                read_bps: (user == "dev").then(|| {
                    if cpu > 30.0 {
                        4.0e6 * drift(t, 2) as f64
                    } else {
                        0.0
                    }
                }),
                write_bps: (user == "dev").then(|| {
                    if cpu > 80.0 {
                        9.0e6 * drift(t, 1) as f64
                    } else {
                        0.0
                    }
                }),
                gpu_mem: on_gpu.map_or(0, |p| p.memory),
                gpu_pct: on_gpu.map_or(0, |p| p.sm_pct),
                start_ticks: 0,
                kernel: false,
                is_thread: false,
            }
        })
        .collect()
}

fn sensors(t: i64, cpu: &Cpu) -> Vec<TempSensor> {
    let make = |chip: &str, device: &str, label: &str, temp: f32, crit: Option<f32>| TempSensor {
        chip: chip.into(),
        device: device.into(),
        label: label.into(),
        temp_c: temp.round(),
        crit_c: crit,
    };
    let mut out = vec![
        make(
            "coretemp",
            "coretemp.0",
            "Package id 0",
            cpu.temp_c.unwrap_or(40.0),
            Some(100.0),
        ),
        make(
            "nvme",
            "nvme0",
            "Composite",
            44.0 + 6.0 * drift(t, 21),
            Some(95.0),
        ),
        make(
            "nvme",
            "nvme1",
            "Composite",
            39.0 + 3.0 * drift(t, 22),
            Some(95.0),
        ),
        make(
            "spd5118",
            "1-0050",
            "temp1",
            41.0 + 3.0 * drift(t, 23),
            Some(85.0),
        ),
        make(
            "spd5118",
            "1-0052",
            "temp1",
            40.0 + 3.0 * drift(t, 24),
            Some(85.0),
        ),
        make("acpitz", "thermal_zone0", "temp1", 29.0, None),
    ];
    out.extend(
        cpu.cores
            .iter()
            .filter(|c| c.id >= 12 || c.id % 2 == 0)
            .map(|c| {
                make(
                    "coretemp",
                    "coretemp.0",
                    &format!("Core {}", c.core_id),
                    c.temp_c.unwrap_or(40.0),
                    Some(100.0),
                )
            }),
    );
    out
}

/// The machine at tick `t`. Negative ticks are the past, used to fill graphs.
pub fn at(t: i64) -> Snapshot {
    let cpu = cpu(t);
    let gpu = gpu(t);
    let total = 32 * GIB - 900 * MIB;
    let used = 11 * GIB + (3.0 * GIB as f32 * (0.5 * wave(t, 210.0, 0.2) + 0.5 * build(t))) as u64;
    let memory = Memory {
        total,
        used,
        available: total - used,
        free: (total - used) / 4,
        buffers: 410 * MIB,
        cached: (total - used) * 2 / 3,
        shared: 620 * MIB,
        dirty: 84 * MIB,
        swap_total: 16 * GIB,
        swap_used: 310 * MIB,
    };
    let filesystem = |mount: &str, device: &str, fstype: &str, size: u64, used: u64| Filesystem {
        mount: mount.into(),
        device: device.into(),
        fstype: fstype.into(),
        total: size * GIB,
        used: used * GIB,
        available: (size - used) * GIB,
    };
    let burst = |seed| ((drift(t, seed) - 0.45).max(0.0) * 1.8) as f64;
    let disk = |name: &str, model: &str, size, read: f64, write: f64, temp| DiskIo {
        name: name.into(),
        model: model.into(),
        size,
        read_bps: read,
        write_bps: write,
        read_iops: read / 64_000.0,
        write_iops: write / 64_000.0,
        busy_pct: ((read + write) / 2.0e7).min(100.0) as f32,
        temp_c: Some(temp),
    };
    let interface = |name: &str, physical, address: &str, down: f64, up: f64, speed| Interface {
        name: name.into(),
        up: true,
        physical,
        speed_mbps: speed,
        addresses: vec![address.into()],
        rx_bps: down,
        tx_bps: up,
        rx_total: (41 * GIB) + (t + 900) as u64 * 9 * MIB,
        tx_total: (6 * GIB) + (t + 900) as u64 * MIB,
    };
    let down = 2.0e6 + 6.0e7 * burst(31) + 3.0e6 * noise(t, 32) as f64;
    let up = 4.0e5 + 9.0e6 * burst(33) + 3.0e5 * noise(t, 34) as f64;
    let processes = processes(t, total, &gpu);
    let sensors = sensors(t, &cpu);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);

    Snapshot {
        seq: t.max(0) as u64 + 1,
        timestamp_ms: now,
        interval_ms: 1000,
        collect_ms: 3.0,
        host: Host {
            hostname: "devbox".into(),
            os: "Arch Linux".into(),
            kernel: "7.3.8".into(),
            uptime_secs: 3 * 86_400 + 4 * 3600 + (t + 900) as u64,
        },
        cpu,
        memory,
        gpus: vec![gpu],
        gpu_error: None,
        filesystems: vec![
            filesystem("/", "/dev/nvme0n1p2", "ext4", 931, 402),
            filesystem("/boot", "/dev/nvme0n1p1", "vfat", 1, 0),
            filesystem("/data", "/dev/nvme1n1p1", "btrfs", 1863, 1337),
        ],
        unmounted: Vec::new(),
        disks: vec![
            disk(
                "nvme0n1",
                "NVMe SSD 1TB",
                931 * GIB,
                9.0e8 * burst(41),
                2.4e8 * burst(42),
                45.0,
            ),
            disk(
                "nvme1n1",
                "NVMe SSD 2TB",
                1863 * GIB,
                4.0e8 * burst(43),
                6.0e7 * burst(44),
                40.0,
            ),
        ],
        networks: vec![
            interface("enp5s0", true, "192.168.1.42", down, up, Some(2500)),
            interface("wg0", false, "10.8.0.2", down * 0.3, up * 0.5, None),
        ],
        sensors,
        fans: vec![Fan {
            chip: "nct6798".into(),
            label: "fan1".into(),
            rpm: 900 + (500.0 * build(t)) as u32,
        }],
        processes,
    }
}
