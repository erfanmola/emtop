//! The htop-like process table.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::io;
use std::sync::Arc;

use crossterm::event::KeyCode;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;

use super::widgets::{bold, cpu_time, fg, fill, panel, rate, short, text};
use super::{Action, Ctx};
use crate::config::Config;
use crate::metrics::{Process, Snapshot};

#[derive(Clone, Copy, PartialEq)]
pub enum Sort {
    Pid,
    User,
    Pri,
    Nice,
    Virt,
    Res,
    Shr,
    State,
    Cpu,
    Mem,
    Gpu,
    GpuMem,
    Read,
    Write,
    Threads,
    Time,
    Command,
}

impl Sort {
    pub const ALL: [Sort; 17] = [
        Sort::Pid,
        Sort::User,
        Sort::Pri,
        Sort::Nice,
        Sort::Virt,
        Sort::Res,
        Sort::Shr,
        Sort::State,
        Sort::Cpu,
        Sort::Mem,
        Sort::Gpu,
        Sort::GpuMem,
        Sort::Read,
        Sort::Write,
        Sort::Threads,
        Sort::Time,
        Sort::Command,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Sort::Pid => "PID",
            Sort::User => "USER",
            Sort::Pri => "PRI",
            Sort::Nice => "NI",
            Sort::Virt => "VIRT",
            Sort::Res => "RES",
            Sort::Shr => "SHR",
            Sort::State => "S",
            Sort::Cpu => "CPU%",
            Sort::Mem => "MEM%",
            Sort::Gpu => "GPU%",
            Sort::GpuMem => "GPUMEM",
            Sort::Read => "READ/s",
            Sort::Write => "WRITE/s",
            Sort::Threads => "THR",
            Sort::Time => "TIME+",
            Sort::Command => "Command",
        }
    }

    fn from_key(key: &str) -> Sort {
        Sort::ALL
            .into_iter()
            .find(|s| s.title().eq_ignore_ascii_case(key) || (key == "cpu" && *s == Sort::Cpu))
            .unwrap_or(Sort::Cpu)
    }

    /// Text and identifiers read naturally ascending, measurements descending.
    pub fn ascending_by_default(self) -> bool {
        matches!(
            self,
            Sort::Pid | Sort::User | Sort::Command | Sort::Nice | Sort::Pri
        )
    }

    /// Column width; zero takes the rest of the line.
    fn width(self) -> u16 {
        match self {
            Sort::Pid => 7,
            Sort::User => 8,
            Sort::Pri | Sort::Nice | Sort::Threads => 3,
            Sort::Virt | Sort::Res | Sort::Shr => 6,
            Sort::State => 1,
            Sort::Cpu => 6,
            Sort::Mem => 5,
            Sort::Gpu => 4,
            Sort::GpuMem => 6,
            Sort::Read | Sort::Write => 9,
            Sort::Time => 9,
            Sort::Command => 0,
        }
    }

    fn left_aligned(self) -> bool {
        matches!(self, Sort::User | Sort::State | Sort::Command)
    }

    fn compare(self, a: &Process, b: &Process) -> Ordering {
        match self {
            Sort::Pid => a.pid.cmp(&b.pid),
            Sort::User => a.user.cmp(&b.user),
            Sort::Pri => a.priority.cmp(&b.priority),
            Sort::Nice => a.nice.cmp(&b.nice),
            Sort::Virt => a.virt.cmp(&b.virt),
            Sort::Res => a.rss.cmp(&b.rss),
            Sort::Shr => a.shared.cmp(&b.shared),
            Sort::State => a.state.cmp(&b.state),
            Sort::Cpu => a.cpu_pct.total_cmp(&b.cpu_pct),
            Sort::Mem => a.rss.cmp(&b.rss),
            Sort::Gpu => (a.gpu_pct, a.gpu_mem).cmp(&(b.gpu_pct, b.gpu_mem)),
            Sort::GpuMem => a.gpu_mem.cmp(&b.gpu_mem),
            Sort::Read => a
                .read_bps
                .unwrap_or(-1.0)
                .total_cmp(&b.read_bps.unwrap_or(-1.0)),
            Sort::Write => a
                .write_bps
                .unwrap_or(-1.0)
                .total_cmp(&b.write_bps.unwrap_or(-1.0)),
            Sort::Threads => a.threads.cmp(&b.threads),
            Sort::Time => a.cpu_secs.total_cmp(&b.cpu_secs),
            Sort::Command => a.command.cmp(&b.command),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Input {
    Filter,
    Search,
}

struct Row {
    index: usize,
    /// Tree branches drawn before the command.
    prefix: String,
    children: bool,
}

pub struct ProcView {
    pub sort: Sort,
    pub ascending: bool,
    pub tree: bool,
    pub kernel: bool,
    pub filter: String,
    search: String,
    pub input: Option<Input>,
    pub selected: Option<u32>,
    pub offset: usize,
    collapsed: HashSet<u32>,
    /// Rows that fit in the last drawn table.
    pub page: usize,
    /// Scroll the selection into view on the next frame.
    pub follow: bool,
    pub frozen: Option<Arc<Snapshot>>,
    total_rows: usize,
    scrollbar: Rect,
    dragging: bool,
}

impl Default for ProcView {
    fn default() -> Self {
        ProcView {
            sort: Sort::Cpu,
            ascending: false,
            tree: false,
            kernel: false,
            filter: String::new(),
            search: String::new(),
            input: None,
            selected: None,
            offset: 0,
            collapsed: HashSet::new(),
            page: 10,
            follow: false,
            frozen: None,
            total_rows: 0,
            scrollbar: Rect::default(),
            dragging: false,
        }
    }
}

impl ProcView {
    pub fn new(cfg: &Config) -> Self {
        let sort = Sort::from_key(&cfg.sort);
        ProcView {
            sort,
            ascending: sort.ascending_by_default(),
            tree: cfg.tree,
            kernel: cfg.kernel_threads,
            ..ProcView::default()
        }
    }

    pub fn input_line(&self, input: Input) -> (&'static str, &str) {
        match input {
            Input::Filter => ("Filter: ", &self.filter),
            Input::Search => ("Search: ", &self.search),
        }
    }

    pub fn input_key(&mut self, code: KeyCode, s: &Snapshot) {
        let Some(input) = self.input else { return };
        let value = match input {
            Input::Filter => &mut self.filter,
            Input::Search => &mut self.search,
        };
        match code {
            KeyCode::Enter => self.input = None,
            KeyCode::Esc => {
                value.clear();
                self.input = None;
            }
            KeyCode::Backspace => {
                value.pop();
                self.find(s, 0);
            }
            KeyCode::Char(c) => {
                value.push(c);
                self.offset = 0;
                self.find(s, 0);
            }
            // F3 again jumps to the next match.
            KeyCode::F(3) => self.find(s, 1),
            KeyCode::Up => self.step(-1, s),
            KeyCode::Down => self.step(1, s),
            _ => {}
        }
    }

    /// Selects the next row matching the search text, starting `skip` rows after the selection.
    fn find(&mut self, s: &Snapshot, skip: usize) {
        if self.input != Some(Input::Search) || self.search.is_empty() {
            return;
        }
        let rows = self.rows(s);
        let needle = self.search.to_lowercase();
        let from = self
            .selected
            .and_then(|pid| rows.iter().position(|r| s.processes[r.index].pid == pid))
            .unwrap_or(0);
        let hit = (0..rows.len())
            .map(|i| (from + skip + i) % rows.len())
            .find(|&i| matches(&s.processes[rows[i].index], &needle));
        if let Some(i) = hit {
            self.selected = Some(s.processes[rows[i].index].pid);
            self.follow = true;
        }
    }

    pub fn toggle(&mut self, pid: u32) {
        if !self.collapsed.remove(&pid) {
            self.collapsed.insert(pid);
        }
    }

    /// The selected process, only while it is still listed. Actions such as kill and
    /// renice must never reach a row hidden by the filter or a folded branch.
    pub fn current<'a>(&self, s: &'a Snapshot) -> Option<&'a Process> {
        let pid = self.selected?;
        self.rows(s)
            .iter()
            .map(|r| &s.processes[r.index])
            .find(|p| p.pid == pid)
    }

    pub fn step(&mut self, by: isize, s: &Snapshot) {
        let rows = self.rows(s);
        if rows.is_empty() {
            return;
        }
        let at = self
            .selected
            .and_then(|pid| rows.iter().position(|r| s.processes[r.index].pid == pid));
        let next = match at {
            Some(i) => (i as isize).saturating_add(by),
            None => {
                self.offset as isize
                    + if by.abs() > 1 {
                        by.clamp(-1_000_000, 1_000_000)
                    } else {
                        0
                    }
            }
        }
        .clamp(0, rows.len() as isize - 1) as usize;
        self.selected = Some(s.processes[rows[next].index].pid);
        self.follow = true;
    }

    pub fn scroll(&mut self, by: isize) {
        self.offset = self
            .offset
            .saturating_add_signed(by)
            .min(self.total_rows.saturating_sub(self.page));
    }

    /// Starts a scrollbar drag if the click is on it.
    pub fn grab(&mut self, x: u16, y: u16) -> bool {
        self.dragging = self.scrollbar.contains((x, y).into());
        if self.dragging {
            self.drag(y);
        }
        self.dragging
    }

    pub fn drag(&mut self, y: u16) {
        if !self.dragging || self.scrollbar.height < 2 {
            return;
        }
        let pos = y
            .saturating_sub(self.scrollbar.y)
            .min(self.scrollbar.height - 1) as f64;
        let max = self.total_rows.saturating_sub(self.page);
        self.offset = (pos / (self.scrollbar.height - 1) as f64 * max as f64).round() as usize;
    }

    pub fn release(&mut self) {
        self.dragging = false;
    }

    /// Filtered and ordered rows.
    fn rows(&self, s: &Snapshot) -> Vec<Row> {
        let all = &s.processes;
        let visible = |p: &Process| self.kernel || !p.kernel;
        let needle = self.filter.to_lowercase();
        let order = |a: &usize, b: &usize| {
            let (a, b) = (&all[*a], &all[*b]);
            let o = self.sort.compare(a, b);
            let o = if self.ascending { o } else { o.reverse() };
            o.then(a.pid.cmp(&b.pid))
        };
        if !self.tree {
            let mut list: Vec<usize> = (0..all.len())
                .filter(|&i| visible(&all[i]) && (needle.is_empty() || matches(&all[i], &needle)))
                .collect();
            list.sort_unstable_by(order);
            return list
                .into_iter()
                .map(|index| Row {
                    index,
                    prefix: String::new(),
                    children: false,
                })
                .collect();
        }

        let by_pid: HashMap<u32, usize> = all
            .iter()
            .enumerate()
            .filter(|(_, p)| visible(p))
            .map(|(i, p)| (p.pid, i))
            .collect();
        // With a filter, keep matches plus the chain of parents leading to them.
        let keep: Option<HashSet<u32>> = (!needle.is_empty()).then(|| {
            let mut keep = HashSet::new();
            for &i in by_pid.values() {
                if matches(&all[i], &needle) {
                    let mut pid = all[i].pid;
                    while let Some(&j) = by_pid.get(&pid) {
                        if !keep.insert(pid) {
                            break;
                        }
                        pid = all[j].ppid;
                    }
                }
            }
            keep
        });
        let mut children: HashMap<u32, Vec<usize>> = HashMap::new();
        let mut roots = Vec::new();
        for (&pid, &i) in &by_pid {
            if keep.as_ref().is_some_and(|k| !k.contains(&pid)) {
                continue;
            }
            let parent = all[i].ppid;
            if parent != pid && by_pid.contains_key(&parent) {
                children.entry(parent).or_default().push(i);
            } else {
                roots.push(i);
            }
        }
        roots.sort_unstable_by(order);
        for list in children.values_mut() {
            list.sort_unstable_by(order);
        }

        // Depth-first without recursion: (index, branches above, is last sibling, depth).
        let mut out = Vec::new();
        let mut stack: Vec<(usize, String, bool, usize)> = roots
            .into_iter()
            .rev()
            .map(|i| (i, String::new(), true, 0))
            .collect();
        while let Some((index, stem, last, depth)) = stack.pop() {
            let pid = all[index].pid;
            let kids = children.get(&pid);
            let prefix = if depth == 0 {
                String::new()
            } else {
                format!("{stem}{}", if last { "└─" } else { "├─" })
            };
            out.push(Row {
                index,
                prefix,
                children: kids.is_some(),
            });
            if self.collapsed.contains(&pid) {
                continue;
            }
            if let Some(kids) = kids {
                let next = if depth == 0 {
                    String::new()
                } else {
                    format!("{stem}{}", if last { "  " } else { "│ " })
                };
                for (n, &k) in kids.iter().enumerate().rev() {
                    stack.push((k, next.clone(), n + 1 == kids.len(), depth + 1));
                }
            }
        }
        out
    }
}

fn matches(p: &Process, needle: &str) -> bool {
    p.command.to_lowercase().contains(needle)
        || p.name.to_lowercase().contains(needle)
        || p.user.to_lowercase().contains(needle)
        || p.pid.to_string() == needle
}

/// Columns that fit, dropping the least useful ones first.
fn columns(width: u16) -> Vec<Sort> {
    let mut cols = vec![
        Sort::Pid,
        Sort::User,
        Sort::Pri,
        Sort::Nice,
        Sort::Virt,
        Sort::Res,
        Sort::Shr,
        Sort::State,
        Sort::Cpu,
        Sort::Mem,
        Sort::Gpu,
        Sort::GpuMem,
        Sort::Read,
        Sort::Write,
        Sort::Threads,
        Sort::Time,
        Sort::Command,
    ];
    let drop = [
        Sort::Shr,
        Sort::Pri,
        Sort::Write,
        Sort::Read,
        Sort::Nice,
        Sort::Virt,
        Sort::Threads,
        Sort::Gpu,
        Sort::State,
        Sort::User,
        Sort::Time,
        Sort::GpuMem,
    ];
    for victim in drop {
        let fixed: u16 = cols
            .iter()
            .filter(|c| c.width() > 0)
            .map(|c| c.width() + 1)
            .sum();
        if fixed + 30 <= width {
            break;
        }
        cols.retain(|c| *c != victim);
    }
    cols
}

pub fn table(buf: &mut Buffer, ctx: &mut Ctx, v: &mut ProcView, s: &Snapshot, area: Rect) {
    let t = ctx.t;
    let rows = v.rows(s);
    let users = s.processes.iter().filter(|p| !p.kernel && !p.is_thread);
    let (tasks, threads) = users.fold((0, 0), |a, p| (a.0 + 1, a.1 + p.threads.saturating_sub(1)));
    let kernel = s.processes.iter().filter(|p| p.kernel).count();
    let inner = panel(
        buf,
        &t,
        area,
        "Processes",
        t.accent,
        &[
            (&format!("{tasks} tasks"), bold(t.bright)),
            (&format!(" · {threads} thr · {kernel} kthr · "), fg(t.dim)),
            (&format!("{} running", s.cpu.procs_running), fg(t.good)),
        ],
    );
    if inner.height < 2 {
        return;
    }
    let cols = columns(inner.width);
    v.page = inner.height as usize - 1;
    v.total_rows = rows.len();
    if v.follow {
        v.follow = false;
        if let Some(i) = v
            .selected
            .and_then(|pid| rows.iter().position(|r| s.processes[r.index].pid == pid))
        {
            if i < v.offset {
                v.offset = i;
            } else if i >= v.offset + v.page {
                v.offset = i + 1 - v.page;
            }
        }
    }
    v.offset = v.offset.min(rows.len().saturating_sub(v.page));

    // Header
    let right = inner.right() - 1; // last column belongs to the scrollbar
    fill(
        buf,
        Rect::new(inner.x, inner.y, inner.width, 1),
        Style::new().bg(t.surface),
    );
    let mut x = inner.x;
    let mut spots = Vec::with_capacity(cols.len());
    for &c in &cols {
        let w = if c.width() == 0 {
            right.saturating_sub(x)
        } else {
            c.width()
        };
        let active = c == v.sort;
        let arrow = if v.ascending { "▲" } else { "▼" };
        let mut title = c.title().to_string();
        if active && title.chars().count() < w as usize {
            title = if c.left_aligned() {
                format!("{title}{arrow}")
            } else {
                format!("{arrow}{title}")
            };
        }
        let title = if c.left_aligned() {
            format!("{title:<w$}", w = w as usize)
        } else {
            format!("{title:>w$}", w = w as usize)
        };
        let style = if active {
            bold(t.accent).bg(t.select)
        } else {
            bold(t.text).bg(t.surface)
        };
        text(
            buf,
            x,
            inner.y,
            w.min(right.saturating_sub(x)),
            &title,
            style,
        );
        ctx.hit(Rect::new(x, inner.y, w, 1), Action::Sort(c));
        spots.push((c, x, w));
        x += w + 1;
    }

    for (line, row) in rows.iter().skip(v.offset).take(v.page).enumerate() {
        let p = &s.processes[row.index];
        let y = inner.y + 1 + line as u16;
        let selected = v.selected == Some(p.pid);
        let back = if selected { t.select } else { t.bg };
        if selected {
            fill(
                buf,
                Rect::new(inner.x, y, inner.width - 1, 1),
                Style::new().bg(back),
            );
            text(buf, inner.x - 1, y, 1, "▌", fg(t.accent));
        }
        ctx.hit(
            Rect::new(inner.x, y, inner.width - 1, 1),
            Action::Select(p.pid),
        );
        for &(c, x, w) in &spots {
            let (value, style) = cell(&t, p, c);
            let style = if selected { style.bg(back) } else { style };
            if c == Sort::Command {
                let mut cx = x;
                let end = right;
                if v.tree {
                    cx += text(
                        buf,
                        cx,
                        y,
                        end.saturating_sub(cx),
                        &row.prefix,
                        fg(t.dim).bg(back),
                    );
                    if row.children {
                        let mark = if v.collapsed.contains(&p.pid) {
                            "[+] "
                        } else {
                            "[−] "
                        };
                        let used = text(
                            buf,
                            cx,
                            y,
                            end.saturating_sub(cx),
                            mark,
                            fg(t.accent).bg(back),
                        );
                        ctx.hit(Rect::new(cx, y, used, 1), Action::Collapse(p.pid));
                        cx += used;
                    } else if !row.prefix.is_empty() {
                        cx += 1;
                    }
                }
                // Highlight the program name inside the command line.
                let start = value.find(&*p.name);
                match start {
                    Some(at) if !p.kernel => {
                        let (head, tail) = value.split_at(at);
                        let (name, rest) = tail.split_at(p.name.len());
                        for (part, color) in [(head, t.dim), (name, t.bright), (rest, t.text)] {
                            let mut st = fg(color);
                            if p.is_thread {
                                st = fg(t.good);
                            }
                            cx += text(buf, cx, y, end.saturating_sub(cx), part, st.bg(back));
                        }
                    }
                    _ => {
                        text(buf, cx, y, end.saturating_sub(cx), &value, style);
                    }
                }
            } else if c.left_aligned() {
                text(buf, x, y, w.min(right.saturating_sub(x)), &value, style);
            } else {
                let value = format!("{value:>w$}", w = w as usize);
                text(buf, x, y, w.min(right.saturating_sub(x)), &value, style);
            }
        }
    }

    // Scrollbar
    let track = Rect::new(inner.right() - 1, inner.y + 1, 1, v.page as u16);
    v.scrollbar = Rect::default();
    if rows.len() > v.page && track.height > 0 {
        v.scrollbar = track;
        let h = track.height as usize;
        let thumb = (h * v.page / rows.len()).clamp(1, h);
        let top = (h - thumb) * v.offset / (rows.len() - v.page);
        for i in 0..h {
            let (symbol, color) = if (top..top + thumb).contains(&i) {
                ("┃", t.accent)
            } else {
                ("│", t.border)
            };
            text(buf, track.x, track.y + i as u16, 1, symbol, fg(color));
        }
    }
    if rows.is_empty() {
        let why = if v.filter.is_empty() {
            "waiting for processes…"
        } else {
            "nothing matches the filter"
        };
        text(
            buf,
            inner.x + 2,
            inner.y + 1,
            inner.width - 2,
            why,
            fg(t.dim),
        );
    }
}

fn cell(t: &super::theme::Theme, p: &Process, c: Sort) -> (String, Style) {
    let size = |v: u64| {
        let color = if v >= 1 << 30 {
            t.bad
        } else if v >= 1 << 20 {
            t.down
        } else {
            t.dim
        };
        (short(v), fg(color))
    };
    let io = |v: Option<f64>| match v {
        None => ("-".to_string(), fg(t.dim)),
        Some(v) if v < 1.0 => ("0".to_string(), fg(t.dim)),
        Some(v) => (rate(v), fg(t.disk)),
    };
    let percent = |v: f32| {
        let color = if v < 0.05 {
            t.dim
        } else {
            t.heat(t.text, v / 100.0)
        };
        (format!("{v:.1}"), fg(color))
    };
    match c {
        Sort::Pid => (p.pid.to_string(), fg(t.text)),
        Sort::User => (
            p.user.to_string(),
            fg(if p.uid == 0 { t.dim } else { t.mem }),
        ),
        Sort::Pri if p.priority <= -100 => ("RT".into(), fg(t.bad)),
        Sort::Pri => (p.priority.to_string(), fg(t.text)),
        Sort::Nice => (
            p.nice.to_string(),
            fg(match p.nice {
                0 => t.dim,
                n if n < 0 => t.bad,
                _ => t.good,
            }),
        ),
        Sort::Virt => size(p.virt),
        Sort::Res => size(p.rss),
        Sort::Shr => size(p.shared),
        Sort::State => (
            p.state.to_string(),
            match p.state {
                'R' => bold(t.good),
                'D' | 'Z' => bold(t.bad),
                'T' | 't' => fg(t.warn),
                _ => fg(t.dim),
            },
        ),
        Sort::Cpu => percent(p.cpu_pct),
        Sort::Mem => percent(p.mem_pct),
        Sort::Gpu if p.gpu_mem == 0 => ("-".into(), fg(t.dim)),
        Sort::Gpu => (p.gpu_pct.to_string(), fg(t.gpu)),
        Sort::GpuMem if p.gpu_mem == 0 => ("-".into(), fg(t.dim)),
        Sort::GpuMem => (short(p.gpu_mem), fg(t.gpu)),
        Sort::Read => io(p.read_bps),
        Sort::Write => io(p.write_bps),
        Sort::Threads => (p.threads.to_string(), fg(t.text)),
        Sort::Time => (cpu_time(p.cpu_secs), fg(t.text)),
        Sort::Command => (
            p.command.to_string(),
            fg(if p.kernel { t.dim } else { t.text }),
        ),
    }
}

/// Signals a process only if it is still the one that was on screen.
pub fn signal(pid: u32, start_ticks: u64, thread: bool, number: i32) -> io::Result<()> {
    let same = || {
        let path = format!("/proc/{pid}/stat");
        std::fs::read_to_string(path).ok().and_then(|s| {
            s.rsplit_once(')')?
                .1
                .split_ascii_whitespace()
                .nth(19)?
                .parse::<u64>()
                .ok()
        }) == Some(start_ticks)
    };
    let gone = || io::Error::other("process already exited");
    if thread {
        if !same() {
            return Err(gone());
        }
        // SAFETY: plain syscall with integer arguments.
        let r = unsafe { libc::kill(pid as libc::pid_t, number) };
        return if r == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        };
    }
    // A pidfd pins the process, so the PID cannot be recycled between check and kill.
    // SAFETY: plain syscalls; the descriptor is closed below.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid as libc::pid_t, 0) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let result = if !same() {
        Err(gone())
    } else {
        let r = unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                fd,
                number,
                std::ptr::null::<libc::siginfo_t>(),
                0,
            )
        };
        if r == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    };
    unsafe { libc::close(fd as i32) };
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::demo;

    fn pid_of(s: &Snapshot, needle: &str) -> u32 {
        s.processes
            .iter()
            .find(|p| p.command.contains(needle))
            .unwrap()
            .pid
    }

    /// Kill and renice act on `current`, so it must never return an unlisted row.
    #[test]
    fn a_hidden_selection_is_not_actionable() {
        let s = demo::at(0);
        let mut v = ProcView {
            selected: Some(pid_of(&s, "postgres -D")),
            ..ProcView::default()
        };
        assert!(v.current(&s).is_some());
        v.filter = "ffmpeg".into();
        assert!(v.current(&s).is_none(), "filtered out");
        v.filter.clear();
        v.tree = true;
        v.collapsed.insert(pid_of(&s, "dockerd"));
        assert!(v.current(&s).is_none(), "inside a folded branch");
        v.selected = None;
        assert!(v.current(&s).is_none(), "nothing selected");
    }

    #[test]
    fn tree_lists_children_under_their_parent() {
        let s = demo::at(0);
        let v = ProcView {
            tree: true,
            sort: Sort::Pid,
            ascending: true,
            ..ProcView::default()
        };
        let rows = v.rows(&s);
        assert_eq!(rows.len(), s.processes.len());
        let at = |pid| {
            rows.iter()
                .position(|r| s.processes[r.index].pid == pid)
                .unwrap()
        };
        let (nginx, worker) = (pid_of(&s, "nginx: master"), pid_of(&s, "nginx: worker"));
        assert_eq!(at(worker), at(nginx) + 1);
        assert!(rows[at(worker)].prefix.ends_with("└─"));
    }

    #[test]
    fn filtered_tree_keeps_the_parents_of_a_match() {
        let s = demo::at(0);
        let v = ProcView {
            tree: true,
            filter: "nginx: worker".into(),
            ..ProcView::default()
        };
        let names: Vec<&str> = v
            .rows(&s)
            .iter()
            .map(|r| &*s.processes[r.index].name)
            .collect();
        assert_eq!(names, ["systemd", "nginx", "nginx"]);
    }
}
