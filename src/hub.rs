//! The sampler thread and the state it shares with the TUI and the HTTP server.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, RwLock, RwLockReadGuard};
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::metrics::{SampleOptions, Sampler, Snapshot};

/// Samples kept per series: ten minutes at the default interval.
pub const HISTORY: usize = 600;

pub type Series = VecDeque<f32>;

fn push(s: &mut Series, v: f32) {
    if s.len() == HISTORY {
        s.pop_front();
    }
    s.push_back(v);
}

#[derive(Default, Serialize)]
pub struct GpuHistory {
    pub util: Series,
    pub mem_ctrl: Series,
    pub vram_pct: Series,
    pub temp_c: Series,
    pub power_w: Series,
    pub encoder: Series,
    pub decoder: Series,
}

#[derive(Default, Serialize)]
pub struct Duplex {
    /// receive / read, bytes per second
    pub down: Series,
    /// transmit / write, bytes per second
    pub up: Series,
}

#[derive(Default, Serialize)]
pub struct History {
    pub cpu: Series,
    pub cpu_temp_c: Series,
    pub cores: Vec<Series>,
    pub memory_pct: Series,
    pub swap_pct: Series,
    pub gpus: Vec<GpuHistory>,
    pub networks: HashMap<String, Duplex>,
    pub disks: HashMap<String, Duplex>,
    /// Keyed by "device/label" or "chip/label".
    pub temps: HashMap<String, Series>,
}

impl History {
    fn record(&mut self, s: &Snapshot) {
        push(&mut self.cpu, s.cpu.usage.total);
        if let Some(t) = s.cpu.temp_c {
            push(&mut self.cpu_temp_c, t);
        }
        self.cores.resize_with(s.cpu.cores.len(), Series::default);
        for (h, c) in self.cores.iter_mut().zip(&s.cpu.cores) {
            push(h, c.usage.total);
        }
        let pct = |a: u64, b: u64| {
            if b == 0 {
                0.0
            } else {
                (a as f64 * 100.0 / b as f64) as f32
            }
        };
        push(&mut self.memory_pct, pct(s.memory.used, s.memory.total));
        push(
            &mut self.swap_pct,
            pct(s.memory.swap_used, s.memory.swap_total),
        );
        self.gpus.resize_with(s.gpus.len(), GpuHistory::default);
        for (h, g) in self.gpus.iter_mut().zip(&s.gpus) {
            push(&mut h.util, g.util_pct as f32);
            push(&mut h.mem_ctrl, g.mem_ctrl_pct as f32);
            push(&mut h.vram_pct, pct(g.mem_used, g.mem_total));
            push(&mut h.temp_c, g.temp_c as f32);
            push(&mut h.power_w, g.power_w);
            push(&mut h.encoder, g.encoder_pct.unwrap_or(0) as f32);
            push(&mut h.decoder, g.decoder_pct.unwrap_or(0) as f32);
        }
        for n in &s.networks {
            let d = self.networks.entry(n.name.clone()).or_default();
            push(&mut d.down, n.rx_bps as f32);
            push(&mut d.up, n.tx_bps as f32);
        }
        self.networks
            .retain(|k, _| s.networks.iter().any(|n| &n.name == k));
        for k in &s.disks {
            let d = self.disks.entry(k.name.clone()).or_default();
            push(&mut d.down, k.read_bps as f32);
            push(&mut d.up, k.write_bps as f32);
        }
        for t in &s.sensors {
            push(
                self.temps
                    .entry(temp_key(&t.chip, &t.device, &t.label))
                    .or_default(),
                t.temp_c,
            );
        }
    }
}

pub fn temp_key(chip: &str, device: &str, label: &str) -> String {
    format!("{chip}:{device}:{label}")
}

pub struct Data {
    pub snapshot: Arc<Snapshot>,
    pub history: History,
}

pub struct Hub {
    data: RwLock<Data>,
    seq: Mutex<u64>,
    changed: Condvar,
    interval_ms: AtomicU64,
    pub show_threads: AtomicBool,
    /// Set while a TUI is attached, which always wants the process list.
    pub interactive: AtomicBool,
    /// Millisecond (since start) until which an API client wants processes.
    processes_until: AtomicU64,
    started: Instant,
    poke: Mutex<Option<Sender<()>>>,
}

impl Hub {
    pub fn start(
        interval_ms: u64,
        interactive: bool,
        on_sample: impl Fn() + Send + 'static,
    ) -> Arc<Hub> {
        let (tx, rx) = mpsc::channel();
        let hub = Arc::new(Hub {
            data: RwLock::new(Data {
                snapshot: Arc::default(),
                history: History::default(),
            }),
            seq: Mutex::new(0),
            changed: Condvar::new(),
            interval_ms: AtomicU64::new(interval_ms),
            show_threads: AtomicBool::new(false),
            interactive: AtomicBool::new(interactive),
            processes_until: AtomicU64::new(0),
            started: Instant::now(),
            poke: Mutex::new(Some(tx)),
        });
        let worker = hub.clone();
        thread::Builder::new()
            .name("sampler".into())
            .spawn(move || worker.run(rx, on_sample))
            .expect("spawn sampler");
        hub
    }

    fn run(&self, poke: Receiver<()>, on_sample: impl Fn()) {
        let mut next = self.source();
        loop {
            let started = Instant::now();
            let snapshot = next(self.options());
            let seq = snapshot.seq;
            {
                let mut data = self.data.write().unwrap_or_else(|e| e.into_inner());
                data.history.record(&snapshot);
                data.snapshot = Arc::new(snapshot);
            }
            *lock(&self.seq) = seq;
            self.changed.notify_all();
            on_sample();
            let wait = self.interval().saturating_sub(started.elapsed());
            // A poke means "sample now"; give counters a moment so rates stay meaningful.
            if poke.recv_timeout(wait).is_ok() {
                thread::sleep(Duration::from_millis(250));
                while poke.try_recv().is_ok() {}
            }
        }
    }

    /// Where snapshots come from: this machine, or invented data in demo builds.
    fn source(&self) -> Box<dyn FnMut(SampleOptions) -> Snapshot> {
        #[cfg(any(test, feature = "demo"))]
        if crate::DEMO {
            let mut data = self.data.write().unwrap_or_else(|e| e.into_inner());
            for t in -(HISTORY as i64)..0 {
                data.history.record(&crate::metrics::demo::at(t));
            }
            drop(data);
            let mut tick = 0;
            return Box::new(move |_| {
                tick += 1;
                crate::metrics::demo::at(tick - 1)
            });
        }
        let mut sampler = Sampler::new();
        // Prime the counters so the first published snapshot already has rates.
        sampler.sample(self.options());
        thread::sleep(Duration::from_millis(250));
        Box::new(move |options| {
            let mut snapshot = sampler.sample(options);
            snapshot.seq -= 1; // hide the priming sample
            snapshot
        })
    }

    fn options(&self) -> SampleOptions {
        let now = self.started.elapsed().as_millis() as u64;
        SampleOptions {
            processes: self.interactive.load(Ordering::Relaxed)
                || self.processes_until.load(Ordering::Relaxed) > now,
            threads: self.show_threads.load(Ordering::Relaxed),
        }
    }

    pub fn read(&self) -> RwLockReadGuard<'_, Data> {
        self.data.read().unwrap_or_else(|e| e.into_inner())
    }

    pub fn snapshot(&self) -> Arc<Snapshot> {
        self.read().snapshot.clone()
    }

    pub fn interval(&self) -> Duration {
        Duration::from_millis(self.interval_ms.load(Ordering::Relaxed))
    }

    pub fn set_interval(&self, ms: u64) {
        self.interval_ms.store(ms, Ordering::Relaxed);
        self.refresh();
    }

    pub fn refresh(&self) {
        if let Some(tx) = lock(&self.poke).as_ref() {
            let _ = tx.send(());
        }
    }

    /// Asks for processes to be collected for the next half minute.
    pub fn want_processes(&self) {
        let now = self.started.elapsed().as_millis() as u64;
        let before = self.processes_until.swap(now + 30_000, Ordering::Relaxed);
        if before <= now && !self.interactive.load(Ordering::Relaxed) {
            // CPU shares need two readings; a sample already in flight may have none.
            let mut readings = 0;
            for _ in 0..4 {
                let seq = *lock(&self.seq);
                self.refresh();
                self.wait_newer(seq, Duration::from_secs(2));
                readings += usize::from(!self.snapshot().processes.is_empty());
                if readings == 2 {
                    break;
                }
            }
        }
    }

    /// Blocks until a sample newer than `seq` exists; returns false on timeout.
    pub fn wait_newer(&self, seq: u64, timeout: Duration) -> bool {
        let guard = lock(&self.seq);
        let (guard, _) = self
            .changed
            .wait_timeout_while(guard, timeout, |s| *s <= seq)
            .unwrap_or_else(|e| e.into_inner());
        *guard > seq
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
