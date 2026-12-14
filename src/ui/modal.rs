//! Dialogs drawn over the current page.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;

use super::processes::ProcView;
use super::widgets::{bold, bytes, cpu_time, fg, fill, panel, spans, text};
use super::{Action, Ctx};
use crate::config::Config;
use crate::metrics::Snapshot;

pub enum Modal {
    Help,
    Setup {
        cursor: usize,
    },
    Kill {
        pid: u32,
        start: u64,
        thread: bool,
        name: String,
        cursor: usize,
    },
    Details {
        pid: u32,
    },
}

pub const SIGNALS: [(&str, i32); 9] = [
    ("SIGTERM", libc::SIGTERM),
    ("SIGKILL", libc::SIGKILL),
    ("SIGINT", libc::SIGINT),
    ("SIGHUP", libc::SIGHUP),
    ("SIGQUIT", libc::SIGQUIT),
    ("SIGSTOP", libc::SIGSTOP),
    ("SIGCONT", libc::SIGCONT),
    ("SIGUSR1", libc::SIGUSR1),
    ("SIGUSR2", libc::SIGUSR2),
];

pub const INTERVALS: [u64; 6] = [250, 500, 1000, 2000, 5000, 10000];
pub const SETTINGS: usize = 7;

const HELP: &[(&str, &str)] = &[
    ("1-8, Tab", "switch page"),
    (
        "click",
        "tabs, buttons, column headers, rows, cores, drives, interfaces",
    ),
    ("wheel / drag", "scroll the process list / its scrollbar"),
    ("double-click", "process details (also Enter)"),
    ("right-click", "signal that process"),
    ("↑↓ PgUp PgDn", "move the selection (j / k too)"),
    ("F3 or /", "search, F3 again for the next match"),
    ("F4 or \\", "filter by command, user or PID; Esc clears"),
    ("F5 or t", "tree view; space folds a branch"),
    ("P M T G", "sort by CPU, memory, time, GPU memory"),
    ("< > I", "change sort column, invert order"),
    ("F7 F8", "lower / raise niceness"),
    ("F9 or Del", "send a signal"),
    ("K  H", "show kernel threads / userland threads"),
    ("z", "pause the process list"),
    ("F2 or S", "settings"),
    ("q or F10", "quit"),
];

/// Draws a centred box that blocks clicks to the page underneath.
fn frame(buf: &mut Buffer, ctx: &mut Ctx, screen: Rect, w: u16, h: u16, title: &str) -> Rect {
    let t = ctx.t;
    let w = w.min(screen.width.saturating_sub(2));
    let h = h.min(screen.height.saturating_sub(2));
    let area = Rect::new(
        screen.x + (screen.width - w) / 2,
        screen.y + (screen.height - h) / 2,
        w,
        h,
    );
    // Clicking outside closes.
    ctx.hit(screen, Action::CloseModal);
    ctx.hit(area, Action::Nothing);
    fill(buf, area, Style::new().fg(t.text).bg(t.bg));
    let inner = panel(buf, &t, area, title, t.accent, &[("esc ✕", fg(t.dim))]);
    ctx.hit(
        Rect::new(area.right().saturating_sub(10), area.y, 9, 1),
        Action::CloseModal,
    );
    inner
}

pub fn render(
    buf: &mut Buffer,
    ctx: &mut Ctx,
    modal: &mut Modal,
    cfg: &Config,
    view: &ProcView,
    s: &Snapshot,
    screen: Rect,
) {
    let t = ctx.t;
    match modal {
        Modal::Help => {
            let inner = frame(buf, ctx, screen, 84, HELP.len() as u16 + 4, "Help");
            for (i, (keys, what)) in HELP.iter().enumerate() {
                let y = inner.y + 1 + i as u16;
                if y >= inner.bottom() {
                    break;
                }
                text(buf, inner.x + 2, y, 15, keys, bold(t.accent));
                text(
                    buf,
                    inner.x + 18,
                    y,
                    inner.width.saturating_sub(19),
                    what,
                    fg(t.text),
                );
            }
        }
        Modal::Setup { cursor } => {
            let on = |v: bool| if v { "on" } else { "off" }.to_string();
            let values: [(&str, String); SETTINGS] = [
                ("Refresh interval", format!("{} ms", cfg.interval_ms)),
                ("Theme", cfg.theme.clone()),
                ("Graph style", cfg.graph.clone()),
                ("Colors", cfg.color.clone()),
                ("Tree view", on(view.tree)),
                ("Kernel threads", on(view.kernel)),
                ("Userland threads", on(cfg.threads)),
            ];
            let inner = frame(buf, ctx, screen, 50, SETTINGS as u16 + 6, "Setup");
            for (i, (label, value)) in values.iter().enumerate() {
                let y = inner.y + 1 + i as u16;
                if y >= inner.bottom() {
                    break;
                }
                let row = Rect::new(inner.x + 1, y, inner.width.saturating_sub(2), 1);
                let back = if i == *cursor { t.select } else { t.bg };
                fill(buf, row, Style::new().bg(back));
                text(buf, row.x + 1, y, 20, label, fg(t.text).bg(back));
                let x = row.x + 24;
                text(buf, x, y, 2, "‹ ", bold(t.accent).bg(back));
                text(
                    buf,
                    x + 2,
                    y,
                    12,
                    &format!("{value:^12}"),
                    bold(t.bright).bg(back),
                );
                text(buf, x + 14, y, 2, " ›", bold(t.accent).bg(back));
                ctx.hit(row, Action::ModalItem(i));
                ctx.hit(Rect::new(x, y, 3, 1), Action::ModalAdjust(i, -1));
                ctx.hit(Rect::new(x + 13, y, 3, 1), Action::ModalAdjust(i, 1));
            }
            let y = inner.y + 2 + SETTINGS as u16;
            if y < inner.bottom() {
                text(
                    buf,
                    inner.x + 2,
                    y,
                    inner.width - 2,
                    "Saved to ~/.config/emtop/config.toml",
                    fg(t.dim),
                );
            }
        }
        Modal::Kill {
            pid, name, cursor, ..
        } => {
            let inner = frame(
                buf,
                ctx,
                screen,
                44,
                SIGNALS.len() as u16 + 5,
                "Send signal",
            );
            spans(
                buf,
                inner.x + 2,
                inner.y,
                inner.width.saturating_sub(2),
                &[
                    ("to ", fg(t.dim)),
                    (name, bold(t.bright)),
                    (&format!("  PID {pid}"), fg(t.dim)),
                ],
            );
            for (i, (signal, number)) in SIGNALS.iter().enumerate() {
                let y = inner.y + 2 + i as u16;
                if y >= inner.bottom() {
                    break;
                }
                let row = Rect::new(inner.x + 1, y, inner.width.saturating_sub(2), 1);
                let style = if i == *cursor {
                    fill(buf, row, Style::new().bg(t.select));
                    bold(if *number == libc::SIGKILL {
                        t.bad
                    } else {
                        t.bright
                    })
                    .bg(t.select)
                } else {
                    fg(t.text)
                };
                text(
                    buf,
                    row.x + 1,
                    y,
                    row.width,
                    &format!("{number:>3}  {signal}"),
                    style,
                );
                ctx.hit(row, Action::ModalItem(i));
            }
        }
        Modal::Details { pid } => {
            let w = 90.min(screen.width.saturating_sub(4));
            let p = s.processes.iter().find(|p| p.pid == *pid);
            let command_lines = p.map_or(0, |p| {
                p.command
                    .chars()
                    .count()
                    .div_ceil(w.saturating_sub(16).max(1) as usize)
            });
            let inner = frame(
                buf,
                ctx,
                screen,
                w,
                17 + command_lines.min(10) as u16,
                "Process",
            );
            let Some(p) = p else {
                text(
                    buf,
                    inner.x + 2,
                    inner.y + 1,
                    inner.width,
                    "The process has exited.",
                    fg(t.dim),
                );
                return;
            };
            let link = |name: &str| {
                // Demo PIDs may belong to real processes here; never look them up.
                if crate::DEMO {
                    return "(demo data)".to_string();
                }
                std::fs::read_link(format!("/proc/{pid}/{name}"))
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|_| "(not permitted)".into())
            };
            let io = |v: Option<f64>| v.map_or("(not permitted)".into(), super::widgets::rate);
            let rows = [
                ("Name", p.name.to_string()),
                ("PID / parent", format!("{} / {}", p.pid, p.ppid)),
                ("User", format!("{} (uid {})", p.user, p.uid)),
                (
                    "State",
                    format!("{}   nice {}   priority {}", p.state, p.nice, p.priority),
                ),
                (
                    "CPU",
                    format!("{:.1}%   total time {}", p.cpu_pct, cpu_time(p.cpu_secs)),
                ),
                (
                    "Memory",
                    format!(
                        "{} resident ({:.1}%), {} virtual",
                        bytes(p.rss),
                        p.mem_pct,
                        bytes(p.virt)
                    ),
                ),
                (
                    "GPU",
                    if p.gpu_mem == 0 {
                        "not in use".into()
                    } else {
                        format!("{}% · {}", p.gpu_pct, bytes(p.gpu_mem))
                    },
                ),
                (
                    "Disk",
                    format!("read {}   write {}", io(p.read_bps), io(p.write_bps)),
                ),
                ("Threads", p.threads.to_string()),
                ("Executable", link("exe")),
                ("Directory", link("cwd")),
            ];
            let mut y = inner.y + 1;
            let value_w = inner.width.saturating_sub(16);
            for (label, value) in rows {
                if y < inner.bottom() {
                    text(buf, inner.x + 1, y, 13, label, fg(t.dim));
                    text(buf, inner.x + 14, y, value_w, &value, fg(t.text));
                    y += 1;
                }
            }
            if y < inner.bottom() {
                text(buf, inner.x + 1, y, 13, "Command", fg(t.dim));
            }
            let chars: Vec<char> = p.command.chars().collect();
            for chunk in chars.chunks(value_w.max(1) as usize) {
                if y + 1 >= inner.bottom() {
                    break;
                }
                text(
                    buf,
                    inner.x + 14,
                    y,
                    value_w,
                    &chunk.iter().collect::<String>(),
                    fg(t.bright),
                );
                y += 1;
            }
            let y = inner.bottom().saturating_sub(1);
            let w = text(
                buf,
                inner.x + 1,
                y,
                inner.width,
                " F9 Send signal ",
                bold(t.accent).bg(t.select),
            );
            ctx.hit(
                Rect::new(inner.x + 1, y, w, 1),
                Action::Key(crossterm::event::KeyCode::F(9)),
            );
        }
    }
}
