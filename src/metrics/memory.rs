use serde::Serialize;

/// All sizes in bytes.
#[derive(Clone, Default, Serialize)]
pub struct Memory {
    pub total: u64,
    /// total - available
    pub used: u64,
    pub available: u64,
    pub free: u64,
    pub buffers: u64,
    pub cached: u64,
    pub shared: u64,
    pub dirty: u64,
    pub swap_total: u64,
    pub swap_used: u64,
}

pub fn sample() -> Memory {
    let text = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let mut m = Memory::default();
    let (mut reclaimable, mut swap_free) = (0, 0);
    for line in text.lines() {
        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        let slot = match key {
            "MemTotal" => &mut m.total,
            "MemFree" => &mut m.free,
            "MemAvailable" => &mut m.available,
            "Buffers" => &mut m.buffers,
            "Cached" => &mut m.cached,
            "Shmem" => &mut m.shared,
            "Dirty" => &mut m.dirty,
            "SReclaimable" => &mut reclaimable,
            "SwapTotal" => &mut m.swap_total,
            "SwapFree" => &mut swap_free,
            _ => continue,
        };
        *slot = rest
            .split_ascii_whitespace()
            .next()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0)
            * 1024;
    }
    m.cached += reclaimable;
    m.used = m.total.saturating_sub(m.available);
    m.swap_used = m.swap_total.saturating_sub(swap_free);
    m
}
