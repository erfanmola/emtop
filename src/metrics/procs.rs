use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::sync::Arc;
use std::time::Instant;

use serde::Serialize;

use super::{Gpu, rate};

const PF_KTHREAD: u64 = 0x0020_0000;

#[derive(Clone, Serialize)]
pub struct Process {
    pub pid: u32,
    pub ppid: u32,
    pub uid: u32,
    pub user: Arc<str>,
    pub name: Arc<str>,
    /// Full command line. Never serialized: arguments often carry secrets.
    #[serde(skip)]
    pub command: Arc<str>,
    pub state: char,
    pub priority: i32,
    pub nice: i32,
    pub threads: u32,
    pub virt: u64,
    pub rss: u64,
    pub shared: u64,
    /// Percent of one logical CPU, like htop.
    pub cpu_pct: f32,
    pub mem_pct: f32,
    pub cpu_secs: f64,
    /// Only readable for our own processes (or as root).
    pub read_bps: Option<f64>,
    pub write_bps: Option<f64>,
    pub gpu_mem: u64,
    pub gpu_pct: u32,
    #[serde(skip)]
    pub start_ticks: u64,
    pub kernel: bool,
    pub is_thread: bool,
}

#[derive(Clone, Copy, Default)]
struct Previous {
    start: u64,
    ticks: u64,
    read: Option<u64>,
    write: Option<u64>,
}

struct Identity {
    start: u64,
    comm: Arc<str>,
    command: Arc<str>,
}

pub struct ProcCollector {
    prev: HashMap<u32, Previous>,
    identity: HashMap<u32, Identity>,
    users: HashMap<u32, Arc<str>>,
    /// Processes are not collected on every sample, so they keep their own clock.
    last: Option<Instant>,
    hertz: f64,
    page: u64,
    me: u32,
    buf: String,
    path: String,
}

impl ProcCollector {
    pub fn new() -> Self {
        let mut users = HashMap::new();
        for line in fs::read_to_string("/etc/passwd")
            .unwrap_or_default()
            .lines()
        {
            let mut f = line.split(':');
            if let (Some(name), _, Some(Ok(uid))) =
                (f.next(), f.next(), f.next().map(str::parse::<u32>))
            {
                users.insert(uid, Arc::from(name));
            }
        }
        ProcCollector {
            prev: HashMap::new(),
            identity: HashMap::new(),
            users,
            last: None,
            hertz: unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as f64,
            page: unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(1) as u64,
            me: unsafe { libc::geteuid() },
            buf: String::with_capacity(4096),
            path: String::with_capacity(64),
        }
    }

    pub fn sample(&mut self, mem_total: u64, threads: bool) -> Vec<Process> {
        let now = Instant::now();
        let dt = self
            .last
            .map_or(0.0, |l| now.duration_since(l).as_secs_f64());
        self.last = Some(now);
        let mut out = Vec::with_capacity(self.prev.len() + 16);
        let mut next = HashMap::with_capacity(self.prev.len() + 16);
        let Ok(dir) = fs::read_dir("/proc") else {
            return out;
        };
        for entry in dir.flatten() {
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|n| n.parse::<u32>().ok())
            else {
                continue;
            };
            let Ok(meta) = entry.metadata() else { continue };
            let uid = meta.uid();
            let Some(main) = self.read_one(pid, None, uid, dt, mem_total, &mut next) else {
                continue;
            };
            let expand = threads && main.threads > 1;
            out.push(main);
            if expand {
                let Ok(tasks) = fs::read_dir(format!("/proc/{pid}/task")) else {
                    continue;
                };
                for t in tasks.flatten() {
                    let Some(tid) = t.file_name().to_str().and_then(|n| n.parse::<u32>().ok())
                    else {
                        continue;
                    };
                    if tid != pid
                        && let Some(p) =
                            self.read_one(tid, Some(pid), uid, dt, mem_total, &mut next)
                    {
                        out.push(p);
                    }
                }
            }
        }
        self.identity.retain(|pid, _| next.contains_key(pid));
        self.prev = next;
        out
    }

    /// Reads `/proc/<path>` into the reused buffer.
    fn load(&mut self, args: std::fmt::Arguments) -> bool {
        self.path.clear();
        self.buf.clear();
        let _ = self.path.write_fmt(args);
        File::open(&self.path).is_ok_and(|mut f| f.read_to_string(&mut self.buf).is_ok())
    }

    fn read_one(
        &mut self,
        id: u32,
        parent: Option<u32>,
        uid: u32,
        dt: f64,
        mem_total: u64,
        next: &mut HashMap<u32, Previous>,
    ) -> Option<Process> {
        let ok = match parent {
            Some(p) => self.load(format_args!("/proc/{p}/task/{id}/stat")),
            None => self.load(format_args!("/proc/{id}/stat")),
        };
        if !ok {
            return None;
        }
        let open = self.buf.find('(')?;
        let close = self.buf.rfind(')')?;
        let comm = self.buf[open + 1..close].to_string();
        let mut f = [""; 22];
        for (slot, v) in f
            .iter_mut()
            .zip(self.buf[close + 1..].split_ascii_whitespace())
        {
            *slot = v;
        }
        let num = |i: usize| f[i].parse::<u64>().unwrap_or(0);
        let state = f[0].chars().next().unwrap_or('?');
        let ppid = num(1) as u32;
        let kernel = num(6) & PF_KTHREAD != 0;
        let ticks = num(11) + num(12);
        let priority = f[15].parse().unwrap_or(0);
        let nice = f[16].parse().unwrap_or(0);
        let thread_count = num(17) as u32;
        let start = num(19);
        let virt = num(20);
        let rss = num(21) * self.page;

        let (mut shared, mut read, mut write) = (0, None, None);
        if !kernel && parent.is_none() {
            if self.load(format_args!("/proc/{id}/statm")) {
                shared = self
                    .buf
                    .split_ascii_whitespace()
                    .nth(2)
                    .and_then(|v| v.parse::<u64>().ok())
                    .unwrap_or(0)
                    * self.page;
            }
            if (uid == self.me || self.me == 0) && self.load(format_args!("/proc/{id}/io")) {
                for line in self.buf.lines() {
                    if let Some(v) = line.strip_prefix("read_bytes: ") {
                        read = v.parse().ok();
                    } else if let Some(v) = line.strip_prefix("write_bytes: ") {
                        write = v.parse().ok();
                    }
                }
            }
        }

        let before = self.prev.get(&id).copied().filter(|p| p.start == start);
        next.insert(
            id,
            Previous {
                start,
                ticks,
                read,
                write,
            },
        );
        let cpu_pct = before.map_or(0.0, |p| {
            (rate(ticks, p.ticks, dt) / self.hertz * 100.0) as f32
        });
        let io =
            |now: Option<u64>, was: Option<u64>| now.map(|n| was.map_or(0.0, |w| rate(n, w, dt)));

        let cached = self
            .identity
            .get(&id)
            .is_some_and(|i| i.start == start && *i.comm == *comm);
        if !cached {
            let mut command = String::new();
            let has_cmdline = !kernel
                && match parent {
                    Some(_) => false,
                    None => self.load(format_args!("/proc/{id}/cmdline")),
                };
            if has_cmdline {
                command = self
                    .buf
                    .trim_end_matches('\0')
                    .chars()
                    .map(|c| if c.is_control() { ' ' } else { c })
                    .collect();
            }
            if command.is_empty() {
                command = comm.clone();
            }
            self.identity.insert(
                id,
                Identity {
                    start,
                    comm: comm.as_str().into(),
                    command: command.into(),
                },
            );
        }
        let identity = &self.identity[&id];
        let user = self
            .users
            .entry(uid)
            .or_insert_with(|| uid.to_string().into())
            .clone();

        Some(Process {
            pid: id,
            ppid: parent.unwrap_or(ppid),
            uid,
            user,
            name: identity.comm.clone(),
            command: identity.command.clone(),
            state,
            priority,
            nice,
            threads: thread_count,
            virt,
            rss,
            shared,
            cpu_pct,
            mem_pct: if mem_total == 0 {
                0.0
            } else {
                (rss as f64 * 100.0 / mem_total as f64) as f32
            },
            cpu_secs: ticks as f64 / self.hertz,
            read_bps: io(read, before.and_then(|p| p.read)),
            write_bps: io(write, before.and_then(|p| p.write)),
            gpu_mem: 0,
            gpu_pct: 0,
            start_ticks: start,
            kernel,
            is_thread: parent.is_some(),
        })
    }

    /// Fills GPU columns on processes, and names on GPU processes.
    pub fn join_gpu(&mut self, processes: &mut [Process], gpus: &mut [Gpu]) {
        if gpus.iter().all(|g| g.processes.is_empty()) {
            return;
        }
        let index: HashMap<u32, usize> = processes
            .iter()
            .enumerate()
            .map(|(i, p)| (p.pid, i))
            .collect();
        for g in gpus {
            for gp in &mut g.processes {
                if let Some(p) = index.get(&gp.pid).map(|&i| &mut processes[i]) {
                    p.gpu_mem += gp.memory;
                    p.gpu_pct = p.gpu_pct.max(gp.sm_pct);
                    gp.name = p.name.to_string();
                    gp.user = p.user.to_string();
                } else {
                    if self.load(format_args!("/proc/{}/comm", gp.pid)) {
                        gp.name = self.buf.trim_end().to_string();
                    }
                    if let Ok(m) = fs::metadata(format!("/proc/{}", gp.pid)) {
                        gp.user = self
                            .users
                            .get(&m.uid())
                            .map_or_else(|| m.uid().to_string(), |u| u.to_string());
                    }
                }
            }
        }
    }
}
