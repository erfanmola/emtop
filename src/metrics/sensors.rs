use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::Serialize;

use super::{read_string, read_u64};

#[derive(Clone, Serialize)]
pub struct TempSensor {
    /// hwmon driver name, e.g. "coretemp" or "nvme".
    pub chip: String,
    /// Device behind the chip, e.g. "nvme0".
    pub device: String,
    pub label: String,
    pub temp_c: f32,
    pub crit_c: Option<f32>,
}

#[derive(Clone, Serialize)]
pub struct Fan {
    pub chip: String,
    pub label: String,
    pub rpm: u32,
}

struct Input {
    path: PathBuf,
    sensor: TempSensor,
    /// NVMe and SMBus sensors cost real bus traffic, so they refresh less often.
    slow: bool,
}

struct FanInput {
    path: PathBuf,
    fan: Fan,
}

#[derive(Default)]
pub struct SensorCollector {
    temps: Vec<Input>,
    fans: Vec<FanInput>,
    scanned: Option<Instant>,
    slow_read: Option<Instant>,
}

impl SensorCollector {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn sample(&mut self) -> (Vec<TempSensor>, Vec<Fan>) {
        if self
            .scanned
            .is_none_or(|t| t.elapsed() > Duration::from_secs(60))
        {
            self.scan();
        }
        let read_slow = self
            .slow_read
            .is_none_or(|t| t.elapsed() > Duration::from_secs(3));
        if read_slow {
            self.slow_read = Some(Instant::now());
        }
        for input in &mut self.temps {
            if input.slow && !read_slow {
                continue;
            }
            input.sensor.temp_c = read_temp(&input.path).unwrap_or(f32::NAN);
        }
        let temps = self
            .temps
            .iter()
            .filter(|i| i.sensor.temp_c.is_finite())
            .map(|i| i.sensor.clone())
            .collect();
        let fans = self
            .fans
            .iter()
            .map(|f| Fan {
                rpm: read_u64(&f.path).unwrap_or(0) as u32,
                ..f.fan.clone()
            })
            .collect();
        (temps, fans)
    }

    fn scan(&mut self) {
        self.scanned = Some(Instant::now());
        self.slow_read = None;
        self.temps.clear();
        self.fans.clear();
        let Ok(dirs) = fs::read_dir("/sys/class/hwmon") else {
            return;
        };
        let mut dirs: Vec<PathBuf> = dirs.flatten().map(|e| e.path()).collect();
        dirs.sort();
        for dir in dirs {
            let chip = read_string(dir.join("name")).unwrap_or_default();
            let device = fs::canonicalize(dir.join("device"))
                .ok()
                .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                .unwrap_or_default();
            let Ok(files) = fs::read_dir(&dir) else {
                continue;
            };
            let mut names: Vec<String> = files
                .flatten()
                .filter_map(|f| f.file_name().into_string().ok())
                .filter(|n| n.ends_with("_input"))
                .collect();
            // temp2 before temp10
            names.sort_by_key(|n| (n.len(), n.clone()));
            for name in names {
                let stem = name.trim_end_matches("_input").to_string();
                let label =
                    read_string(dir.join(format!("{stem}_label"))).unwrap_or_else(|| stem.clone());
                if stem.starts_with("temp") {
                    let crit = read_temp(&dir.join(format!("{stem}_crit")))
                        .filter(|v| *v > 0.0 && *v < 200.0);
                    self.temps.push(Input {
                        path: dir.join(&name),
                        slow: chip != "coretemp" && chip != "k10temp",
                        sensor: TempSensor {
                            chip: chip.clone(),
                            device: device.clone(),
                            label,
                            temp_c: f32::NAN,
                            crit_c: crit,
                        },
                    });
                } else if stem.starts_with("fan") {
                    self.fans.push(FanInput {
                        path: dir.join(&name),
                        fan: Fan {
                            chip: chip.clone(),
                            label,
                            rpm: 0,
                        },
                    });
                }
            }
        }
    }
}

fn read_temp(path: &PathBuf) -> Option<f32> {
    let milli: i64 = read_string(path)?.parse().ok()?;
    let c = milli as f32 / 1000.0;
    (-60.0..200.0).contains(&c).then_some(c)
}
