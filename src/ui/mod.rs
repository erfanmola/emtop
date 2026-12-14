//! Terminal UI: state, input handling and the frame around the pages.

mod modal;
mod pages;
mod panels;
mod processes;
mod theme;
mod widgets;

use std::io::{self, Write};
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use crossterm::event::{
    self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent,
    MouseEventKind,
};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::Style;

use crate::config::Config;
use crate::hub::{History, Hub};
use crate::metrics::Snapshot;
use crate::server;
use modal::Modal;
use processes::{ProcView, Sort};
use theme::Theme;
use widgets::{GraphStyle, bold, fg, fill, spans, text, text_right};

pub const TABS: [(Tab, &str); 8] = [
    (Tab::Overview, "Overview"),
    (Tab::Cpu, "CPU"),
    (Tab::Gpu, "GPU"),
    (Tab::Memory, "Memory"),
    (Tab::Disks, "Disks"),
    (Tab::Network, "Network"),
    (Tab::Sensors, "Sensors"),
    (Tab::Processes, "Processes"),
];

#[derive(Clone, Copy, PartialEq)]
pub enum Tab {
    Overview,
    Cpu,
    Gpu,
    Memory,
    Disks,
    Network,
    Sensors,
    Processes,
}

/// What a click on some region does.
#[derive(Clone)]
pub enum Action {
    Tab(Tab),
    Key(KeyCode),
    Sort(Sort),
    Select(u32),
    /// Jump to the Processes page with this PID selected.
    Inspect(u32),
    Collapse(u32),
    Core(usize),
    Gpu(usize),
    Net(String),
    Disk(String),
    ModalItem(usize),
    ModalAdjust(usize, i32),
    CloseModal,
    /// Swallows clicks, e.g. on a dialog's background.
    Nothing,
}

/// Everything a page needs to draw one frame.
pub struct Ctx<'a> {
    pub t: Theme,
    pub graph: GraphStyle,
    pub s: &'a Snapshot,
    pub h: &'a History,
    pub hits: &'a mut Vec<(Rect, Action)>,
}

impl Ctx<'_> {
    pub fn hit(&mut self, area: Rect, action: Action) {
        self.hits.push((area, action));
    }
}

/// Selections that survive page switches.
#[derive(Default)]
pub struct View {
    pub core: Option<usize>,
    pub gpu: usize,
    pub net: Option<String>,
    pub disk: Option<String>,
    pub procs: ProcView,
}

const NO_SELECTION: &str = "Select a process first (click a row or use ↑↓)";

struct App {
    /// Settings in effect, including command-line overrides.
    cfg: Config,
    /// What the config file holds: only changes made in the UI reach it.
    saved: Config,
    hub: Arc<Hub>,
    theme: Theme,
    truecolor: bool,
    tab: Tab,
    view: View,
    modal: Option<Modal>,
    hits: Vec<(Rect, Action)>,
    api: Option<SocketAddr>,
    toast: Option<(String, Instant, bool)>,
    last_click: Option<(u32, Instant)>,
    quit: bool,
}

enum Msg {
    Input(Event),
    Sample,
    Quit,
}

pub fn run(
    cfg: Config,
    saved: Config,
    listen: Option<String>,
    token: Option<String>,
) -> io::Result<()> {
    let (tx, rx) = mpsc::channel();
    let sample_tx = tx.clone();
    let hub = Hub::start(cfg.interval_ms, true, move || {
        let _ = sample_tx.send(Msg::Sample);
    });
    hub.show_threads.store(cfg.threads, Ordering::Relaxed);

    let mut toast = None;
    let api = listen.and_then(|l| match server::start(hub.clone(), &l, token) {
        Ok(s) => Some(s.addr),
        Err(e) => {
            toast = Some((format!("API not started on {l}: {e}"), Instant::now(), true));
            None
        }
    });

    let mut app = App::new(cfg, saved, hub);
    app.api = api;
    app.toast = toast;

    // Restores the mouse on panic; ratatui's own hook restores the rest and calls this one.
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = mouse(false);
        previous(info);
    }));
    let mut terminal = ratatui::try_init()?;
    mouse(true)?;

    thread::Builder::new().name("input".into()).spawn(move || {
        loop {
            match event::read() {
                Ok(e) => {
                    if tx.send(Msg::Input(e)).is_err() {
                        break;
                    }
                }
                Err(_) => {
                    let _ = tx.send(Msg::Quit);
                    break;
                }
            }
        }
    })?;

    let result = loop {
        if let Err(e) = terminal.draw(|frame| {
            let area = frame.area();
            app.render(frame.buffer_mut(), area);
        }) {
            break Err(e);
        }
        // Sleep until something happens, then handle everything that queued up.
        let first = match &app.toast {
            Some((_, at, _)) => {
                match rx.recv_timeout(Duration::from_secs(4).saturating_sub(at.elapsed())) {
                    Ok(m) => Some(m),
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        app.toast = None;
                        None
                    }
                    Err(_) => break Ok(()),
                }
            }
            None => match rx.recv() {
                Ok(m) => Some(m),
                Err(_) => break Ok(()),
            },
        };
        let mut queue = first;
        while let Some(msg) = queue {
            match msg {
                Msg::Sample => {}
                Msg::Quit => app.quit = true,
                Msg::Input(Event::Key(k)) if k.kind != KeyEventKind::Release => app.key(k),
                Msg::Input(Event::Mouse(m)) => app.mouse(m),
                Msg::Input(_) => {}
            }
            queue = rx.try_recv().ok();
        }
        if app.quit {
            break Ok(());
        }
    };

    let _ = mouse(false);
    ratatui::restore();
    result
}

/// Click, drag and SGR coordinates. Deliberately no "any motion" reporting, which
/// would send traffic over SSH every time the pointer moves.
fn mouse(on: bool) -> io::Result<()> {
    let mut out = io::stdout();
    out.write_all(if on {
        b"\x1b[?1000h\x1b[?1002h\x1b[?1006h"
    } else {
        b"\x1b[?1006l\x1b[?1002l\x1b[?1000l"
    })?;
    out.flush()
}

fn truecolor(mode: &str) -> bool {
    match mode {
        "truecolor" => true,
        "256" => false,
        _ => {
            // tmux accepts RGB and converts it for clients that cannot show it.
            std::env::var_os("TMUX").is_some()
                || std::env::var("COLORTERM").is_ok_and(|v| v == "truecolor" || v == "24bit")
        }
    }
}

impl App {
    fn new(cfg: Config, saved: Config, hub: Arc<Hub>) -> App {
        App {
            theme: Theme::named(&cfg.theme),
            truecolor: truecolor(&cfg.color),
            view: View {
                procs: ProcView::new(&cfg),
                ..View::default()
            },
            cfg,
            saved,
            hub,
            tab: Tab::Overview,
            modal: None,
            hits: Vec::new(),
            api: None,
            toast: None,
            last_click: None,
            quit: false,
        }
    }

    fn render(&mut self, buf: &mut Buffer, area: Rect) {
        self.hits.clear();
        let t = self.theme;
        fill(buf, area, Style::new().fg(t.text).bg(t.bg));
        if area.width < 40 || area.height < 10 {
            text(
                buf,
                area.x,
                area.y,
                area.width,
                "emtop: terminal too small",
                fg(t.warn),
            );
            return;
        }
        let hub = self.hub.clone();
        let data = hub.read();
        let snapshot = data.snapshot.clone();
        // htop's "Z": the process list can be frozen while graphs keep moving.
        let shown = self
            .view
            .procs
            .frozen
            .clone()
            .unwrap_or_else(|| snapshot.clone());

        self.header(buf, &snapshot, area);
        let body = Rect::new(area.x, area.y + 2, area.width, area.height - 3);
        if snapshot.seq == 0 {
            text(
                buf,
                body.x + 2,
                body.y + 1,
                body.width,
                "Collecting first sample…",
                fg(t.dim),
            );
        } else {
            let mut ctx = Ctx {
                t,
                graph: if self.cfg.graph == "block" {
                    GraphStyle::Block
                } else {
                    GraphStyle::Braille
                },
                s: &snapshot,
                h: &data.history,
                hits: &mut self.hits,
            };
            let view = &mut self.view;
            match self.tab {
                Tab::Overview => pages::overview(buf, &mut ctx, view, &shown, body),
                Tab::Cpu => pages::cpu(buf, &mut ctx, view, body),
                Tab::Gpu => pages::gpu(buf, &mut ctx, view, body),
                Tab::Memory => pages::memory(buf, &mut ctx, &shown, body),
                Tab::Disks => pages::disks(buf, &mut ctx, view, body),
                Tab::Network => pages::network(buf, &mut ctx, view, body),
                Tab::Sensors => pages::sensors(buf, &mut ctx, body),
                Tab::Processes => processes::table(buf, &mut ctx, &mut view.procs, &shown, body),
            }
            if let Some(m) = &mut self.modal {
                modal::render(buf, &mut ctx, m, &self.cfg, &self.view.procs, &shown, area);
            }
        }
        drop(data);
        self.footer(buf, area);
        if !self.truecolor {
            theme::downsample(buf);
        }
    }

    fn header(&mut self, buf: &mut Buffer, s: &Snapshot, area: Rect) {
        let t = self.theme;
        let badge = Style::new()
            .fg(t.bg)
            .bg(t.accent)
            .add_modifier(ratatui::style::Modifier::BOLD);
        let badge = if matches!(t.bg, ratatui::style::Color::Reset) {
            bold(t.accent)
        } else {
            badge
        };
        let w = area.width;
        let mut x = text(buf, area.x, area.y, w, " ◆ emtop ", badge);
        if s.seq > 0 {
            x += spans(
                buf,
                area.x + x + 1,
                area.y,
                w - x - 1,
                &[
                    (&s.host.hostname, bold(t.bright)),
                    (&format!("  {} · {}", s.host.os, s.host.kernel), fg(t.dim)),
                    (
                        &format!("  up {}", widgets::uptime(s.host.uptime_secs)),
                        fg(t.text),
                    ),
                ],
            );
        }
        let clock = local_time(s.timestamp_ms);
        let load = format!(
            "load {:.2} {:.2} {:.2}",
            s.cpu.load[0], s.cpu.load[1], s.cpu.load[2]
        );
        let api = self.api.map(|a| format!("● API :{}", a.port()));
        let mut right = area.right();
        for (value, style) in [
            (Some(clock), bold(t.bright)),
            (Some(load), fg(t.dim)),
            (api, fg(t.good)),
        ] {
            let Some(value) = value else { continue };
            let width = value.chars().count() as u16 + 1;
            if right.saturating_sub(width + 1) <= area.x + x + 1 {
                break;
            }
            right -= width + 1;
            text(buf, right + 1, area.y, width, &value, style);
        }

        // Tabs
        let y = area.y + 1;
        fill(buf, Rect::new(area.x, y, w, 1), Style::new().bg(t.surface));
        let full: u16 = TABS.iter().map(|(_, n)| n.len() as u16 + 4).sum::<u16>() + 1;
        let mut x = area.x + 1;
        for (i, (tab, name)) in TABS.iter().enumerate() {
            let active = *tab == self.tab;
            // Narrow terminals keep the number and only name the active tab.
            let label = if full <= w || active {
                format!(" {} {name} ", i + 1)
            } else {
                format!(" {} ", i + 1)
            };
            let style = if active {
                if matches!(t.bg, ratatui::style::Color::Reset) {
                    bold(t.accent).bg(t.select)
                } else {
                    Style::new()
                        .fg(t.bg)
                        .bg(t.accent)
                        .add_modifier(ratatui::style::Modifier::BOLD)
                }
            } else {
                Style::new().fg(t.text).bg(t.surface)
            };
            let used = text(buf, x, y, area.right().saturating_sub(x), &label, style);
            self.hits
                .push((Rect::new(x, y, used, 1), Action::Tab(*tab)));
            x += used + 1;
        }
    }

    fn footer(&mut self, buf: &mut Buffer, area: Rect) {
        let t = self.theme;
        let y = area.bottom() - 1;
        fill(
            buf,
            Rect::new(area.x, y, area.width, 1),
            Style::new().bg(t.surface),
        );
        if let Some(input) = self.view.procs.input {
            let (label, value) = self.view.procs.input_line(input);
            let used = spans(
                buf,
                area.x + 1,
                y,
                area.width - 1,
                &[
                    (label, bold(t.accent).bg(t.surface)),
                    (value, fg(t.bright).bg(t.surface)),
                    ("▏", fg(t.accent).bg(t.surface)),
                ],
            );
            text(
                buf,
                area.x + used + 4,
                y,
                area.width.saturating_sub(used + 4),
                "Enter keep · Esc clear",
                fg(t.dim).bg(t.surface),
            );
            return;
        }
        if let Some((message, _, bad)) = &self.toast {
            let color = if *bad { t.bad } else { t.good };
            text(
                buf,
                area.x + 1,
                y,
                area.width - 2,
                message,
                bold(color).bg(t.surface),
            );
            return;
        }
        let table = matches!(self.tab, Tab::Overview | Tab::Processes);
        let mut buttons: Vec<(&str, &str, KeyCode)> = vec![
            ("F1", "Help", KeyCode::F(1)),
            ("F2", "Setup", KeyCode::F(2)),
        ];
        if table {
            buttons.extend([
                ("F3", "Search", KeyCode::F(3)),
                ("F4", "Filter", KeyCode::F(4)),
                (
                    "F5",
                    if self.view.procs.tree { "List" } else { "Tree" },
                    KeyCode::F(5),
                ),
                ("F6", "Sort", KeyCode::F(6)),
                ("F7", "Nice−", KeyCode::F(7)),
                ("F8", "Nice+", KeyCode::F(8)),
                ("F9", "Kill", KeyCode::F(9)),
            ]);
        }
        buttons.push(("F10", "Quit", KeyCode::F(10)));
        // Drop the gap, then shorten, when space runs out.
        let need: usize = buttons
            .iter()
            .map(|(k, l, _)| k.len() + l.chars().count() + 3)
            .sum();
        let compact = need > area.width as usize;
        let mut x = area.x;
        for (key, label, code) in buttons {
            let start = x;
            x += text(
                buf,
                x,
                y,
                area.right().saturating_sub(x),
                key,
                bold(t.bright).bg(t.surface),
            );
            let style = Style::new().fg(t.accent).bg(t.select);
            let label = if compact {
                format!("{label} ")
            } else {
                format!(" {label} ")
            };
            x += text(buf, x, y, area.right().saturating_sub(x), &label, style);
            if x > start {
                self.hits
                    .push((Rect::new(start, y, x - start, 1), Action::Key(code)));
            }
            if !compact {
                x += 1;
            }
        }
        if self.view.procs.frozen.is_some() {
            text_right(
                buf,
                x,
                area.right(),
                y,
                " PAUSED (z) ",
                bold(t.warn).bg(t.surface),
            );
        } else if !self.view.procs.filter.is_empty() {
            let note = format!(" filter: {} ", self.view.procs.filter);
            text_right(buf, x, area.right(), y, &note, bold(t.warn).bg(t.surface));
        }
    }

    fn say(&mut self, message: impl Into<String>, bad: bool) {
        self.toast = Some((message.into(), Instant::now(), bad));
    }

    fn shown(&self) -> Arc<Snapshot> {
        self.view
            .procs
            .frozen
            .clone()
            .unwrap_or_else(|| self.hub.snapshot())
    }

    fn switch(&mut self, tab: Tab) {
        self.tab = tab;
        self.view.procs.input = None;
    }

    fn key(&mut self, k: KeyEvent) {
        if k.modifiers.contains(KeyModifiers::CONTROL) && k.code == KeyCode::Char('c') {
            self.quit = true;
            return;
        }
        self.toast = None;
        if self.modal.is_some() {
            self.modal_key(k.code);
            return;
        }
        if self.view.procs.input.is_some() {
            let s = self.shown();
            self.view.procs.input_key(k.code, &s);
            return;
        }
        let table = matches!(self.tab, Tab::Overview | Tab::Processes);
        let index = TABS.iter().position(|(t, _)| *t == self.tab).unwrap_or(0);
        match k.code {
            KeyCode::Char('q') | KeyCode::F(10) => self.quit = true,
            KeyCode::F(1) | KeyCode::Char('?') | KeyCode::Char('h') => {
                self.modal = Some(Modal::Help)
            }
            KeyCode::F(2) | KeyCode::Char('S') => self.modal = Some(Modal::Setup { cursor: 0 }),
            KeyCode::Char(c @ '1'..='8') => self.switch(TABS[c as usize - '1' as usize].0),
            KeyCode::Tab => self.switch(TABS[(index + 1) % TABS.len()].0),
            KeyCode::BackTab => self.switch(TABS[(index + TABS.len() - 1) % TABS.len()].0),
            KeyCode::Esc => {
                if !self.view.procs.filter.is_empty() {
                    self.view.procs.filter.clear();
                } else {
                    self.view.procs.selected = None;
                    self.view.core = None;
                }
            }
            code if table => self.table_key(code),
            KeyCode::Left | KeyCode::Right => {
                let step = if k.code == KeyCode::Left {
                    TABS.len() - 1
                } else {
                    1
                };
                self.switch(TABS[(index + step) % TABS.len()].0);
            }
            _ => {}
        }
    }

    fn table_key(&mut self, code: KeyCode) {
        let s = self.shown();
        match code {
            KeyCode::Up | KeyCode::Char('k') => self.view.procs.step(-1, &s),
            KeyCode::Down | KeyCode::Char('j') => self.view.procs.step(1, &s),
            KeyCode::PageUp => self.view.procs.step(-(self.view.procs.page as isize), &s),
            KeyCode::PageDown => self.view.procs.step(self.view.procs.page as isize, &s),
            KeyCode::Home => self.view.procs.step(isize::MIN / 2, &s),
            KeyCode::End => self.view.procs.step(isize::MAX / 2, &s),
            KeyCode::F(3) | KeyCode::Char('/') => {
                self.view.procs.input = Some(processes::Input::Search)
            }
            KeyCode::F(4) | KeyCode::Char('\\') | KeyCode::Char('f') => {
                self.view.procs.input = Some(processes::Input::Filter)
            }
            KeyCode::F(5) | KeyCode::Char('t') => {
                self.view.procs.tree = !self.view.procs.tree;
                self.view.procs.follow = true;
                self.save();
            }
            KeyCode::F(6) | KeyCode::Char('>') => self.cycle_sort(1),
            KeyCode::Char('<') => self.cycle_sort(-1),
            KeyCode::Char('I') => self.view.procs.ascending = !self.view.procs.ascending,
            KeyCode::Char('P') => self.sort_by(Sort::Cpu),
            KeyCode::Char('M') => self.sort_by(Sort::Mem),
            KeyCode::Char('T') => self.sort_by(Sort::Time),
            KeyCode::Char('G') => self.sort_by(Sort::GpuMem),
            KeyCode::Char('K') => {
                self.view.procs.kernel = !self.view.procs.kernel;
                self.save();
                let state = if self.view.procs.kernel {
                    "shown"
                } else {
                    "hidden"
                };
                self.say(format!("Kernel threads {state}"), false);
            }
            KeyCode::Char('H') => {
                self.cfg.threads = !self.cfg.threads;
                self.hub
                    .show_threads
                    .store(self.cfg.threads, Ordering::Relaxed);
                self.hub.refresh();
                self.save();
                let state = if self.cfg.threads { "shown" } else { "hidden" };
                self.say(format!("Userland threads {state}"), false);
            }
            KeyCode::Char('z') => {
                self.view.procs.frozen = match self.view.procs.frozen {
                    Some(_) => None,
                    None => Some(self.hub.snapshot()),
                };
            }
            KeyCode::Char(' ') | KeyCode::Char('+') | KeyCode::Char('-') => {
                if let Some(pid) = self.view.procs.selected.filter(|_| self.view.procs.tree) {
                    self.view.procs.toggle(pid);
                }
            }
            KeyCode::Enter => {
                if let Some(p) = self.view.procs.current(&s) {
                    self.modal = Some(Modal::Details { pid: p.pid });
                }
            }
            KeyCode::F(9) | KeyCode::Delete => self.open_kill(),
            KeyCode::F(7) | KeyCode::Char(']') => self.renice(-1),
            KeyCode::F(8) | KeyCode::Char('[') => self.renice(1),
            _ => {}
        }
    }

    fn sort_by(&mut self, sort: Sort) {
        let v = &mut self.view.procs;
        if v.sort == sort {
            v.ascending = !v.ascending;
        } else {
            v.sort = sort;
            v.ascending = sort.ascending_by_default();
        }
        v.offset = 0;
        self.save();
    }

    fn cycle_sort(&mut self, step: isize) {
        let all = Sort::ALL;
        let i = all
            .iter()
            .position(|s| *s == self.view.procs.sort)
            .unwrap_or(0) as isize;
        let next = all[(i + step).rem_euclid(all.len() as isize) as usize];
        self.sort_by(next);
        self.say(format!("Sorting by {}", next.title()), false);
    }

    fn open_kill(&mut self) {
        let s = self.shown();
        match self.view.procs.current(&s) {
            Some(p) => {
                self.modal = Some(Modal::Kill {
                    pid: p.pid,
                    start: p.start_ticks,
                    thread: p.is_thread,
                    name: p.name.to_string(),
                    cursor: 0,
                });
            }
            None => self.say(NO_SELECTION, true),
        }
    }

    fn renice(&mut self, delta: i32) {
        let s = self.shown();
        let Some(p) = self.view.procs.current(&s) else {
            return self.say(NO_SELECTION, true);
        };
        let value = (p.nice + delta).clamp(-20, 19);
        if crate::DEMO {
            return self.say(format!("Demo data: {} left alone", p.name), false);
        }
        // SAFETY: plain syscall with integer arguments.
        let result = unsafe { libc::setpriority(libc::PRIO_PROCESS, p.pid, value) };
        if result == 0 {
            self.say(format!("{} ({}) niceness → {value}", p.name, p.pid), false);
            self.hub.refresh();
        } else {
            self.say(
                format!("renice {}: {}", p.pid, io::Error::last_os_error()),
                true,
            );
        }
    }

    fn modal_key(&mut self, code: KeyCode) {
        if matches!(code, KeyCode::Esc | KeyCode::Char('q') | KeyCode::F(10)) {
            self.modal = None;
            return;
        }
        match self.modal {
            Some(Modal::Help) => self.modal = None,
            Some(Modal::Details { .. }) => match code {
                KeyCode::F(9) => {
                    self.modal = None;
                    self.open_kill();
                }
                KeyCode::Enter => self.modal = None,
                _ => {}
            },
            Some(Modal::Setup { ref mut cursor }) => {
                let at = *cursor;
                match code {
                    KeyCode::Up | KeyCode::Char('k') => {
                        *cursor = (at + modal::SETTINGS - 1) % modal::SETTINGS
                    }
                    KeyCode::Down | KeyCode::Char('j') => *cursor = (at + 1) % modal::SETTINGS,
                    KeyCode::Left => self.adjust(at, -1),
                    KeyCode::Right | KeyCode::Enter | KeyCode::Char(' ') => self.adjust(at, 1),
                    KeyCode::F(2) => self.modal = None,
                    _ => {}
                }
            }
            Some(Modal::Kill { ref mut cursor, .. }) => {
                let n = modal::SIGNALS.len();
                match code {
                    KeyCode::Up | KeyCode::Char('k') => *cursor = (*cursor + n - 1) % n,
                    KeyCode::Down | KeyCode::Char('j') => *cursor = (*cursor + 1) % n,
                    KeyCode::Enter => self.send_signal(),
                    _ => {}
                }
            }
            None => {}
        }
    }

    fn send_signal(&mut self) {
        let Some(Modal::Kill {
            pid,
            start,
            thread,
            ref name,
            cursor,
        }) = self.modal
        else {
            return;
        };
        let name = name.clone();
        let (signal, number) = modal::SIGNALS[cursor];
        self.modal = None;
        if crate::DEMO {
            return self.say(format!("Demo data: {signal} not sent to {name}"), false);
        }
        match processes::signal(pid, start, thread, number) {
            Ok(()) => self.say(format!("Sent {signal} to {name} ({pid})"), false),
            Err(e) => self.say(format!("{signal} to {name} ({pid}) failed: {e}"), true),
        }
        self.hub.refresh();
    }

    fn adjust(&mut self, item: usize, step: i32) {
        fn cycle<T: PartialEq + Clone>(options: &[T], current: &T, step: i32) -> T {
            let i = options.iter().position(|o| o == current).unwrap_or(0) as i32;
            options[(i + step).rem_euclid(options.len() as i32) as usize].clone()
        }
        match item {
            0 => {
                self.cfg.interval_ms = cycle(&modal::INTERVALS, &self.cfg.interval_ms, step);
                self.hub.set_interval(self.cfg.interval_ms);
            }
            1 => {
                let names: Vec<String> = theme::NAMES.iter().map(|s| s.to_string()).collect();
                self.cfg.theme = cycle(&names, &self.cfg.theme, step);
                self.theme = Theme::named(&self.cfg.theme);
            }
            2 => {
                self.cfg.graph = if self.cfg.graph == "block" {
                    "braille"
                } else {
                    "block"
                }
                .into()
            }
            3 => {
                let modes = ["auto", "truecolor", "256"].map(String::from);
                self.cfg.color = cycle(&modes, &self.cfg.color, step);
                self.truecolor = truecolor(&self.cfg.color);
            }
            4 => self.view.procs.tree = !self.view.procs.tree,
            5 => self.view.procs.kernel = !self.view.procs.kernel,
            6 => {
                self.cfg.threads = !self.cfg.threads;
                self.hub
                    .show_threads
                    .store(self.cfg.threads, Ordering::Relaxed);
                self.hub.refresh();
            }
            _ => {}
        }
        match item {
            0 => self.saved.interval_ms = self.cfg.interval_ms,
            1 => self.saved.theme = self.cfg.theme.clone(),
            2 => self.saved.graph = self.cfg.graph.clone(),
            3 => self.saved.color = self.cfg.color.clone(),
            _ => {}
        }
        self.save();
    }

    /// Persists what was changed from the UI.
    fn save(&mut self) {
        self.saved.tree = self.view.procs.tree;
        self.saved.kernel_threads = self.view.procs.kernel;
        self.saved.threads = self.cfg.threads;
        self.saved.sort = self.view.procs.sort.title().into();
        if crate::DEMO {
            return;
        }
        if let Err(e) = self.saved.save() {
            self.say(format!("Could not save settings: {e}"), true);
        }
    }

    fn at(&self, x: u16, y: u16) -> Option<Action> {
        // Later regions were drawn on top.
        self.hits
            .iter()
            .rev()
            .find(|(r, _)| r.contains(Position::new(x, y)))
            .map(|(_, a)| a.clone())
    }

    fn mouse(&mut self, m: MouseEvent) {
        let (x, y) = (m.column, m.row);
        match m.kind {
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let step = if m.kind == MouseEventKind::ScrollUp {
                    -1
                } else {
                    1
                };
                match &mut self.modal {
                    Some(Modal::Kill { cursor, .. }) => {
                        *cursor = cursor
                            .saturating_add_signed(step)
                            .min(modal::SIGNALS.len() - 1)
                    }
                    Some(Modal::Setup { cursor }) => {
                        *cursor = cursor.saturating_add_signed(step).min(modal::SETTINGS - 1)
                    }
                    Some(_) => {}
                    None => self.view.procs.scroll(step * 3),
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                self.toast = None;
                if self.view.procs.grab(x, y) {
                    return;
                }
                if let Some(a) = self.at(x, y) {
                    self.click(a);
                }
            }
            MouseEventKind::Down(MouseButton::Right) if self.modal.is_none() => {
                if let Some(Action::Select(pid) | Action::Collapse(pid)) = self.at(x, y) {
                    self.view.procs.selected = Some(pid);
                    self.open_kill();
                }
            }
            MouseEventKind::Drag(MouseButton::Left) => self.view.procs.drag(y),
            MouseEventKind::Up(_) => self.view.procs.release(),
            _ => {}
        }
    }

    fn click(&mut self, action: Action) {
        match action {
            Action::Tab(t) => self.switch(t),
            Action::Key(code) => self.key(KeyEvent::new(code, KeyModifiers::NONE)),
            Action::Sort(s) => self.sort_by(s),
            Action::Select(pid) => {
                let again = self
                    .last_click
                    .is_some_and(|(p, at)| p == pid && at.elapsed() < Duration::from_millis(400));
                self.view.procs.selected = Some(pid);
                if again {
                    self.modal = Some(Modal::Details { pid });
                    self.last_click = None;
                } else {
                    self.last_click = Some((pid, Instant::now()));
                }
            }
            Action::Inspect(pid) => {
                self.view.procs.selected = Some(pid);
                self.view.procs.follow = true;
                self.switch(Tab::Processes);
            }
            Action::Collapse(pid) => {
                self.view.procs.selected = Some(pid);
                self.view.procs.toggle(pid);
            }
            Action::Core(i) => {
                self.view.core = if self.tab == Tab::Cpu && self.view.core == Some(i) {
                    None
                } else {
                    Some(i)
                };
                self.switch(Tab::Cpu);
            }
            Action::Gpu(i) => self.view.gpu = i,
            Action::Net(n) => {
                self.view.net = Some(n);
                self.switch(Tab::Network);
            }
            Action::Disk(d) => {
                self.view.disk = Some(d);
                self.switch(Tab::Disks);
            }
            Action::ModalItem(i) => match &mut self.modal {
                Some(Modal::Kill { cursor, .. }) => {
                    *cursor = i;
                    self.send_signal();
                }
                Some(Modal::Setup { cursor }) => {
                    *cursor = i;
                    self.adjust(i, 1);
                }
                _ => {}
            },
            Action::ModalAdjust(i, step) => {
                if let Some(Modal::Setup { cursor }) = &mut self.modal {
                    *cursor = i;
                    self.adjust(i, step);
                }
            }
            Action::CloseModal => self.modal = None,
            Action::Nothing => {}
        }
    }
}

fn local_time(ms: u64) -> String {
    let secs = (ms / 1000) as libc::time_t;
    // SAFETY: localtime_r only writes into the struct we pass.
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&secs, &mut tm);
        tm
    };
    format!("{:02}:{:02}:{:02}", tm.tm_hour, tm.tm_min, tm.tm_sec)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> App {
        let hub = Hub::start(250, true, || {});
        assert!(hub.wait_newer(0, Duration::from_secs(5)));
        App::new(Config::default(), Config::default(), hub)
    }

    fn draw(app: &mut App, width: u16, height: u16) -> String {
        let area = Rect::new(0, 0, width, height);
        let mut buf = Buffer::empty(area);
        app.render(&mut buf, area);
        buf.content.iter().map(|c| c.symbol()).collect()
    }

    /// A layout panic would abort the whole program, so try every page and dialog
    /// from absurdly small to very large.
    #[test]
    fn every_page_draws_at_every_size() {
        let mut app = app();
        let pid = app.hub.snapshot().processes[5].pid;
        let dialogs = || {
            [
                Modal::Help,
                Modal::Setup { cursor: 0 },
                Modal::Kill {
                    pid,
                    start: 0,
                    thread: false,
                    name: "demo".into(),
                    cursor: 8,
                },
                Modal::Details { pid },
            ]
        };
        let widths = [
            1, 20, 39, 40, 41, 50, 60, 72, 80, 89, 90, 100, 110, 130, 169, 170, 200, 320,
        ];
        let heights = [1, 9, 10, 11, 13, 16, 20, 24, 29, 30, 34, 40, 50, 64, 90];
        for (tab, _) in TABS {
            app.tab = tab;
            for w in widths {
                for h in heights {
                    app.modal = None;
                    draw(&mut app, w, h);
                }
            }
            for modal in dialogs() {
                app.modal = Some(modal);
                for (w, h) in [(40, 10), (60, 16), (110, 40)] {
                    draw(&mut app, w, h);
                }
            }
        }
    }

    #[test]
    fn tabs_and_column_headers_are_clickable() {
        let mut app = app();
        draw(&mut app, 120, 40);
        let tab = app
            .hits
            .iter()
            .find(|(_, a)| matches!(a, Action::Tab(Tab::Gpu)))
            .map(|(r, _)| *r)
            .expect("GPU tab");
        app.click(app.at(tab.x, tab.y).unwrap());
        assert!(app.tab == Tab::Gpu);
        assert!(draw(&mut app, 120, 40).contains("CUDA cores"));

        app.click(Action::Tab(Tab::Processes));
        draw(&mut app, 120, 40);
        let header = app
            .hits
            .iter()
            .find(|(_, a)| matches!(a, Action::Sort(Sort::Mem)))
            .map(|(r, _)| *r)
            .expect("MEM% header");
        app.click(app.at(header.x, header.y).unwrap());
        assert!(app.view.procs.sort == Sort::Mem);
    }

    #[test]
    fn overview_without_a_gpu_has_no_gpu_box() {
        let app = app();
        let mut snapshot = crate::metrics::demo::at(0);
        snapshot.gpus.clear();
        let area = Rect::new(0, 0, 120, 50);
        let mut buf = Buffer::empty(area);
        let data = app.hub.read();
        let mut hits = Vec::new();
        let mut ctx = Ctx {
            t: app.theme,
            graph: GraphStyle::Braille,
            s: &snapshot,
            h: &data.history,
            hits: &mut hits,
        };
        pages::overview(&mut buf, &mut ctx, &mut View::default(), &snapshot, area);
        let text: String = buf.content.iter().map(|c| c.symbol()).collect();
        assert!(!text.contains(" GPU "), "no GPU panel");
        assert!(text.contains(" Memory "));
    }
}
