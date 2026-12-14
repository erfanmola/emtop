//! One function per tab.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};

use super::panels::{self, percent_graph};
use super::processes;
use super::widgets::{
    bar, bold, bytes, fg, fill, graph, grid, meter, panel, rate, spans, text, text_right, uptime,
};
use super::{Action, Ctx, View};
use crate::metrics::{Process, Snapshot};

/// Takes the top `height` rows off `area`.
fn take(area: &mut Rect, height: u16) -> Rect {
    let h = height.min(area.height);
    let top = Rect::new(area.x, area.y, area.width, h);
    area.y += h;
    area.height -= h;
    top
}

/// Splits into `n` side-by-side parts of near equal width.
fn split(area: Rect, n: u16) -> impl Iterator<Item = Rect> {
    (0..n).map(move |i| {
        let a = area.width * i / n;
        let b = area.width * (i + 1) / n;
        Rect::new(area.x + a, area.y, b - a, area.height)
    })
}

pub fn overview(buf: &mut Buffer, ctx: &mut Ctx, view: &mut View, shown: &Snapshot, area: Rect) {
    let mut rest = area;
    let h = area.height;
    let cores = ctx.s.cpu.cores.len();
    // Machines without an NVIDIA card get the space back; the GPU tab says why.
    let has_gpu = !ctx.s.gpus.is_empty();
    if area.width >= 170 {
        let top_h = (h * 36 / 100).clamp(10, 22).min(h);
        let parts: Vec<Rect> = split(take(&mut rest, top_h), 1 + u16::from(has_gpu)).collect();
        panels::cpu(buf, ctx, parts[0]);
        if has_gpu {
            panels::gpu(buf, ctx, parts[1]);
        }
        if rest.height >= 9 {
            let mid_h = (h / 5).clamp(9, 12);
            let parts: Vec<Rect> = split(take(&mut rest, mid_h), 4).collect();
            panels::memory(buf, ctx, parts[0]);
            panels::disks(buf, ctx, parts[1]);
            panels::network(buf, ctx, parts[2]);
            panels::temperatures(buf, ctx, parts[3]);
        }
    } else if area.width >= 90 {
        // Tall enough for the cores to sit beside the graph without crowding it.
        let cpu_h = (h * 22 / 100)
            .clamp(9, 14)
            .max(panels::core_rows(cores, area.width * 45 / 100) + 2);
        panels::cpu(buf, ctx, take(&mut rest, cpu_h.min(h)));
        if has_gpu && rest.height >= 7 {
            panels::gpu(buf, ctx, take(&mut rest, (h * 18 / 100).clamp(7, 13)));
        }
        if rest.height >= 24 {
            let row = (h * 14 / 100).clamp(8, 10);
            let parts: Vec<Rect> = split(take(&mut rest, row), 2).collect();
            panels::memory(buf, ctx, parts[0]);
            panels::disks(buf, ctx, parts[1]);
            let parts: Vec<Rect> = split(take(&mut rest, row), 2).collect();
            panels::network(buf, ctx, parts[0]);
            panels::temperatures(buf, ctx, parts[1]);
        } else if rest.height >= 13 {
            let parts: Vec<Rect> = split(take(&mut rest, 7), 2).collect();
            panels::memory(buf, ctx, parts[0]);
            panels::disks(buf, ctx, parts[1]);
        }
    } else {
        // Short screens give up graph height so some processes stay visible.
        let short = h < 30;
        let cpu_h = (panels::core_rows(cores, area.width - 2) + if short { 3 } else { 6 }).min(h);
        panels::cpu(buf, ctx, take(&mut rest, cpu_h));
        if has_gpu && rest.height >= 6 {
            panels::gpu(buf, ctx, take(&mut rest, if short { 6 } else { 8 }));
        }
        if rest.height >= 11 {
            panels::memory(buf, ctx, take(&mut rest, 5));
        }
    }
    if rest.height >= 5 {
        processes::table(buf, ctx, &mut view.procs, shown, rest);
    }
}

pub fn cpu(buf: &mut Buffer, ctx: &mut Ctx, view: &mut View, area: Rect) {
    let t = ctx.t;
    let s = ctx.s;
    let c = &s.cpu;
    let selected = view.core.filter(|&i| i < c.cores.len());
    let mut rest = area;

    // Big graph: everything, or the clicked core.
    let graph_h = (area.height * 34 / 100).max(7);
    let top = take(&mut rest, graph_h);
    let title = match selected {
        Some(i) => format!("Core {}{}", c.cores[i].kind, c.cores[i].id),
        None => format!("CPU · {}", panels::short_model(&c.model)),
    };
    let note = panels::cpu_note(ctx);
    let note: Vec<(&str, Style)> = note.iter().map(|(s, st)| (s.as_str(), *st)).collect();
    let inner = panel(buf, &t, top, &title, t.cpu, &note);
    let data = match selected {
        Some(i) => ctx.h.cores.get(i),
        None => Some(&ctx.h.cpu),
    };
    percent_graph(buf, ctx, inner, data, t.cpu);
    if selected.is_some() {
        let label = " ✕ all cores ";
        let w = label.chars().count() as u16;
        if inner.width > w + 2 {
            let x = inner.right() - w;
            text(buf, x, inner.y, w, label, bold(t.accent).bg(t.select));
            ctx.hit(
                Rect::new(x, inner.y, w, 1),
                Action::Core(selected.unwrap_or(0)),
            );
        }
    }

    // One detailed line per core.
    let per_col = if area.width >= 120 { 2 } else { 1 };
    let rows = c.cores.len().div_ceil(per_col);
    let bottom_min = 7;
    let cores_h = (rows as u16 + 3).min(rest.height.saturating_sub(bottom_min).max(5));
    let list = take(&mut rest, cores_h);
    let hybrid = |k: &str| c.cores.iter().filter(|c| c.kind == k).count();
    let kinds = if hybrid("E") > 0 {
        format!("{} P-threads + {} E-cores", hybrid("P"), hybrid("E"))
    } else {
        format!("{} threads", c.cores.len())
    };
    let inner = panel(buf, &t, list, "Cores", t.cpu, &[(&kinds, fg(t.dim))]);
    if inner.height >= 2 {
        let mut y = inner.y;
        spans(
            buf,
            inner.x,
            y,
            inner.width,
            &[
                ("■ user  ", fg(t.cpu)),
                ("■ system  ", fg(t.bad)),
                ("■ irq  ", fg(t.warn)),
                ("■ io wait   ", fg(t.dim)),
                ("click a core to graph it", fg(t.dim)),
            ],
        );
        y += 1;
        let fit = (inner.bottom() - y) as usize;
        // If one line per core does not fit, use more columns rather than hiding cores.
        let cols = per_col
            .max(c.cores.len().div_ceil(fit.max(1)))
            .min((inner.width / 24).max(1) as usize);
        let lines = c.cores.len().div_ceil(cols);
        let cell = inner.width / cols as u16;
        for (i, core) in c.cores.iter().enumerate() {
            let (col, row) = (i / lines, i % lines);
            if row >= fit {
                continue;
            }
            let x = inner.x + col as u16 * cell;
            let cy = y + row as u16;
            let w = cell.saturating_sub(2);
            if selected == Some(i) {
                fill(buf, Rect::new(x, cy, w, 1), Style::new().bg(t.select));
            }
            let color = if core.kind == "E" { t.dim } else { t.accent };
            text(
                buf,
                x,
                cy,
                4,
                &format!("{}{}", core.kind, core.id),
                bold(color),
            );
            let tail = if w >= 46 {
                20
            } else if w >= 30 {
                10
            } else {
                5
            };
            let spark_w = if w >= 58 { (w - 46).min(30) } else { 0 };
            let bar_w = w.saturating_sub(4 + tail + spark_w + u16::from(spark_w > 0));
            bar(
                buf,
                &t,
                x + 4,
                cy,
                bar_w,
                &panels::cpu_segments(ctx, &core.usage),
            );
            let mut px = x + 4 + bar_w;
            if spark_w > 0 {
                let area = Rect::new(px + 1, cy, spark_w, 1);
                graph(buf, area, ctx.h.cores.get(i), 100.0, ctx.graph, |_| t.cpu);
                px += spark_w + 1;
            }
            text(
                buf,
                px,
                cy,
                5,
                &format!("{:>4.0}%", core.usage.total),
                fg(t.heat(t.text, core.usage.total / 100.0)),
            );
            if tail >= 10 {
                let temp = core.temp_c.map_or("  - ".into(), |v| format!("{v:>3.0}°"));
                text(
                    buf,
                    px + 6,
                    cy,
                    4,
                    &temp,
                    fg(core.temp_c.map_or(t.dim, |v| t.temp(v))),
                );
            }
            if tail >= 20 {
                let ghz = format!("{:.2} GHz", core.freq_mhz as f32 / 1000.0);
                text_right(buf, px + 11, px + 20, cy, &ghz, fg(t.dim));
            }
            ctx.hit(Rect::new(x, cy, w, 1), Action::Core(i));
        }
    }

    if rest.height < 4 {
        return;
    }
    let parts: Vec<Rect> = split(rest, if area.width >= 90 { 2 } else { 1 }).collect();
    let temp_note = c
        .temp_c
        .map(|v| format!("{v:.0}°C"))
        .unwrap_or_else(|| "n/a".into());
    let inner = panel(
        buf,
        &t,
        parts[0],
        "Package temperature",
        t.warn,
        &[(&temp_note, fg(c.temp_c.map_or(t.dim, |v| t.temp(v))))],
    );
    grid(buf, &t, inner, 100.0, "°");
    graph(buf, inner, Some(&ctx.h.cpu_temp_c), 100.0, ctx.graph, |l| {
        t.temp(l * 100.0)
    });

    if let Some(&area) = parts.get(1) {
        let inner = panel(buf, &t, area, "Time spent", t.cpu, &[]);
        let u = selected.map_or(c.usage, |i| c.cores[i].usage);
        let power = c.power_w.map_or_else(
            || c.power_note.unwrap_or("n/a").to_string(),
            |w| format!("{w:.1} W"),
        );
        let lines: [(&str, f32, Color); 5] = [
            ("user", u.user, t.cpu),
            ("system", u.system, t.bad),
            ("irq", u.irq, t.warn),
            ("io wait", u.iowait, t.dim),
            ("steal", u.steal, t.up),
        ];
        for (i, (label, v, color)) in lines.iter().take(inner.height as usize).enumerate() {
            let r = Rect::new(inner.x, inner.y + i as u16, inner.width, 1);
            meter(
                buf,
                &t,
                r,
                label,
                9,
                v / 100.0,
                *color,
                &format!("{v:.1}%"),
                7,
            );
        }
        let facts = [
            format!(
                "load      {:.2}  {:.2}  {:.2}",
                c.load[0], c.load[1], c.load[2]
            ),
            format!(
                "running   {}   blocked {}",
                c.procs_running, c.procs_blocked
            ),
            format!("power     {power}"),
            format!("uptime    {}", uptime(s.host.uptime_secs)),
        ];
        for (i, line) in facts.iter().enumerate() {
            let y = inner.y + 6 + i as u16;
            if y < inner.bottom() {
                text(buf, inner.x, y, inner.width, line, fg(t.text));
            }
        }
    }
}

pub fn gpu(buf: &mut Buffer, ctx: &mut Ctx, view: &mut View, area: Rect) {
    let t = ctx.t;
    let s = ctx.s;
    view.gpu = view.gpu.min(s.gpus.len().saturating_sub(1));
    let Some(g) = s.gpus.get(view.gpu) else {
        return panels::gpu_missing(buf, ctx, area);
    };
    let history = ctx.h.gpus.get(view.gpu);
    let mut rest = area;

    // Identity line, with a switcher when there are several cards.
    let line = take(&mut rest, 1);
    let mut x = line.x + 1;
    if s.gpus.len() > 1 {
        for i in 0..s.gpus.len() {
            let style = if i == view.gpu {
                bold(t.accent).bg(t.select)
            } else {
                fg(t.dim)
            };
            let w = text(
                buf,
                x,
                line.y,
                line.right().saturating_sub(x),
                &format!(" GPU {i} "),
                style,
            );
            ctx.hit(Rect::new(x, line.y, w, 1), Action::Gpu(i));
            x += w + 1;
        }
    }
    let cores = g
        .cores
        .map_or(String::new(), |c| format!("  {c} CUDA cores"));
    spans(
        buf,
        x,
        line.y,
        line.right().saturating_sub(x),
        &[
            (&g.name, bold(t.gpu)),
            (&cores, fg(t.text)),
            (
                &format!("  driver {}  CUDA {}  {}", g.driver, g.cuda, g.pstate),
                fg(t.dim),
            ),
        ],
    );

    let graph_h = (area.height * 23 / 100).clamp(5, 14);
    let columns = if area.width >= 80 { 2 } else { 1 };
    let charts = [
        (
            "Core utilization",
            format!("{}%", g.util_pct),
            history.map(|h| &h.util),
            100.0,
            t.gpu,
            "%",
        ),
        (
            "VRAM",
            format!("{} / {}", bytes(g.mem_used), bytes(g.mem_total)),
            history.map(|h| &h.vram_pct),
            100.0,
            t.mem,
            "%",
        ),
        (
            "Temperature",
            format!("{}°C", g.temp_c),
            history.map(|h| &h.temp_c),
            100.0,
            t.warn,
            "°",
        ),
        (
            "Power",
            format!("{:.0} / {:.0} W", g.power_w, g.power_limit_w),
            history.map(|h| &h.power_w),
            g.power_limit_w.max(1.0),
            t.disk,
            "W",
        ),
    ];
    for row in charts.chunks(columns) {
        if rest.height < graph_h + 6 {
            break;
        }
        for ((title, value, data, max, color, unit), r) in row
            .iter()
            .zip(split(take(&mut rest, graph_h), columns as u16))
        {
            let inner = panel(buf, &t, r, title, *color, &[(value, bold(*color))]);
            grid(buf, &t, inner, *max, unit);
            graph(buf, inner, *data, *max, ctx.graph, |l| t.heat(*color, l));
        }
    }

    let detail_h = 13.min(rest.height);
    let details = take(&mut rest, detail_h);
    let parts: Vec<Rect> = split(details, columns as u16).collect();
    let inner = panel(
        buf,
        &t,
        parts[0],
        "Engines",
        t.gpu,
        &[("by type of work", fg(t.dim))],
    );
    panels::engine_meters(buf, ctx, g, inner);
    if let Some(&area) = parts.get(1) {
        let inner = panel(buf, &t, area, "Clocks & bus", t.accent, &[]);
        let mut y = inner.y;
        let value_w = 17.min(inner.width / 2);
        for (label, now, max) in [
            ("Graphics", g.clock_graphics_mhz, g.clock_graphics_max_mhz),
            ("Memory", g.clock_memory_mhz, g.clock_memory_max_mhz),
            ("Video", g.clock_video_mhz, g.clock_video_max_mhz),
        ] {
            if y < inner.bottom() {
                let r = Rect::new(inner.x, y, inner.width, 1);
                let f = now as f32 / max.max(1) as f32;
                meter(
                    buf,
                    &t,
                    r,
                    label,
                    10,
                    f,
                    t.accent,
                    &format!("{now}/{max} MHz"),
                    value_w,
                );
                y += 1;
            }
        }
        let limits = if g.throttle.is_empty() {
            "none".to_string()
        } else {
            g.throttle.join(", ")
        };
        let facts = [
            (
                "Fan",
                g.fan_pct.map_or("-".into(), |v| format!("{v}%")),
                t.text,
            ),
            (
                "PCIe",
                format!(
                    "gen {} ×{}  (max gen {} ×{})",
                    g.pcie_gen, g.pcie_width, g.pcie_max_gen, g.pcie_max_width
                ),
                t.text,
            ),
            (
                "Transfer",
                format!("▼ {}  ▲ {}", rate(g.pcie_rx_bps), rate(g.pcie_tx_bps)),
                t.down,
            ),
            (
                "Throttle",
                limits,
                if g.throttle.iter().any(|r| *r != "idle") {
                    t.warn
                } else {
                    t.dim
                },
            ),
            (
                "Mem temp",
                g.temp_mem_c
                    .map_or("not exposed by this card".into(), |v| format!("{v}°C")),
                t.text,
            ),
            (
                "Slowdown",
                g.temp_slowdown_c
                    .map_or("-".into(), |v| format!("at {v}°C")),
                t.text,
            ),
            (
                "Per core",
                "NVIDIA exposes no per-core counters".into(),
                t.dim,
            ),
        ];
        for (label, value, color) in facts {
            if y < inner.bottom() {
                spans(
                    buf,
                    inner.x,
                    y,
                    inner.width,
                    &[(&format!("{label:<10}"), fg(t.dim)), (&value, fg(color))],
                );
                y += 1;
            }
        }
    }

    if rest.height < 4 {
        return;
    }
    let count = format!("{}", g.processes.len());
    let inner = panel(
        buf,
        &t,
        rest,
        "GPU processes",
        t.gpu,
        &[(&count, fg(t.dim))],
    );
    if inner.is_empty() {
        return;
    }
    let header = format!(
        "{:>7} {:<9}{:<5}{:>5} {:>4} {:>4} {:>4} {:>8}  Command",
        "PID", "USER", "TYPE", "SM%", "MEM%", "ENC", "DEC", "VRAM"
    );
    fill(
        buf,
        Rect::new(inner.x, inner.y, inner.width, 1),
        Style::new().bg(t.surface),
    );
    text(
        buf,
        inner.x,
        inner.y,
        inner.width,
        &header,
        bold(t.text).bg(t.surface),
    );
    for (i, p) in g
        .processes
        .iter()
        .take(inner.height as usize - 1)
        .enumerate()
    {
        let y = inner.y + 1 + i as u16;
        let line = format!(
            "{:>7} {:<9.9}{:<5}{:>5} {:>4} {:>4} {:>4} {:>8}  {}",
            p.pid,
            p.user,
            p.kind,
            p.sm_pct,
            p.mem_pct,
            p.enc_pct,
            p.dec_pct,
            bytes(p.memory),
            p.name
        );
        text(buf, inner.x, y, inner.width, &line, fg(t.text));
        ctx.hit(
            Rect::new(inner.x, y, inner.width, 1),
            Action::Inspect(p.pid),
        );
    }
    if g.processes.is_empty() && inner.height > 1 {
        text(
            buf,
            inner.x + 1,
            inner.y + 1,
            inner.width,
            "Nothing is using the GPU.",
            fg(t.dim),
        );
    }
}

pub fn memory(buf: &mut Buffer, ctx: &mut Ctx, shown: &Snapshot, area: Rect) {
    let t = ctx.t;
    let s = ctx.s;
    let m = &s.memory;
    let mut rest = area;

    let top = take(&mut rest, 10);
    let inner = panel(
        buf,
        &t,
        top,
        "Physical memory",
        t.mem,
        &[(&format!("{} total", bytes(m.total)), fg(t.dim))],
    );
    let rows = [
        ("Used", m.used, t.mem),
        ("Available", m.available, t.good),
        ("Cache", m.cached, t.cpu),
        ("Buffers", m.buffers, t.accent),
        ("Shared", m.shared, t.up),
        ("Free", m.free, t.dim),
        ("Dirty", m.dirty, t.warn),
    ];
    for (i, (label, v, color)) in rows.iter().take(inner.height as usize).enumerate() {
        let r = Rect::new(inner.x, inner.y + i as u16, inner.width, 1);
        let f = *v as f32 / m.total.max(1) as f32;
        meter(
            buf,
            &t,
            r,
            label,
            11,
            f,
            *color,
            &format!("{:>9} {:>5.1}%", bytes(*v), f * 100.0),
            17,
        );
    }
    if inner.height > 7 {
        let f = m.swap_used as f32 / m.swap_total.max(1) as f32;
        let r = Rect::new(inner.x, inner.y + 7, inner.width, 1);
        let value = format!("{:>9} {:>5.1}%", bytes(m.swap_used), f * 100.0);
        meter(buf, &t, r, "Swap used", 11, f, t.disk, &value, 17);
    }

    let graphs = take(&mut rest, (area.height * 35 / 100).max(6));
    let parts: Vec<Rect> = split(graphs, 2).collect();
    let used = bytes(m.used);
    let inner = panel(buf, &t, parts[0], "Memory", t.mem, &[(&used, bold(t.mem))]);
    percent_graph(buf, ctx, inner, Some(&ctx.h.memory_pct), t.mem);
    let swap = format!("{} / {}", bytes(m.swap_used), bytes(m.swap_total));
    let inner = panel(buf, &t, parts[1], "Swap", t.disk, &[(&swap, bold(t.disk))]);
    percent_graph(buf, ctx, inner, Some(&ctx.h.swap_pct), t.disk);

    if rest.height < 4 {
        return;
    }
    let inner = panel(buf, &t, rest, "Largest processes", t.mem, &[]);
    if inner.is_empty() {
        return;
    }
    let mut list: Vec<&Process> = shown
        .processes
        .iter()
        .filter(|p| !p.is_thread && p.rss > 0)
        .collect();
    list.sort_by_key(|p| std::cmp::Reverse(p.rss));
    for (i, p) in list.iter().take(inner.height as usize).enumerate() {
        let y = inner.y + i as u16;
        let label: String = p.name.chars().take(19).collect();
        let r = Rect::new(inner.x, y, inner.width.min(70), 1);
        meter(
            buf,
            &t,
            r,
            &label,
            20,
            p.mem_pct / 100.0,
            t.mem,
            &format!("{:>9} {:>5.1}%", bytes(p.rss), p.mem_pct),
            17,
        );
        if inner.width > 74 {
            text(
                buf,
                r.right() + 2,
                y,
                inner.right().saturating_sub(r.right() + 2),
                &p.command,
                fg(t.dim),
            );
        }
        ctx.hit(
            Rect::new(inner.x, y, inner.width, 1),
            Action::Inspect(p.pid),
        );
    }
}

pub fn disks(buf: &mut Buffer, ctx: &mut Ctx, view: &mut View, area: Rect) {
    let t = ctx.t;
    let s = ctx.s;
    let mut rest = area;

    let fs_h = (s.filesystems.len() as u16 + 2).min(area.height / 3).max(3);
    let inner = panel(buf, &t, take(&mut rest, fs_h), "Filesystems", t.disk, &[]);
    for (i, f) in s.filesystems.iter().take(inner.height as usize).enumerate() {
        let r = Rect::new(inner.x, inner.y + i as u16, inner.width, 1);
        let label = format!("{:<14.14} {:<6.6} ", f.mount, f.fstype);
        let frac = f.used_fraction() as f32;
        let value = format!(
            "{} used · {} free · {:.0}%",
            bytes(f.used),
            bytes(f.available),
            frac * 100.0
        );
        meter(
            buf,
            &t,
            r,
            &label,
            23,
            frac,
            t.heat(t.disk, frac),
            &value,
            34,
        );
    }

    // Selected device: the clicked one, else the busiest so far.
    let selected = view
        .disk
        .clone()
        .filter(|n| s.disks.iter().any(|d| &d.name == n))
        .or_else(|| {
            s.disks
                .iter()
                .max_by(|a, b| (a.read_bps + a.write_bps).total_cmp(&(b.read_bps + b.write_bps)))
                .map(|d| d.name.clone())
        });

    let dev_h = (s.disks.len() as u16 + 3).min(rest.height);
    let inner = panel(
        buf,
        &t,
        take(&mut rest, dev_h),
        "Drives",
        t.disk,
        &[("click to graph", fg(t.dim))],
    );
    if inner.height > 0 {
        let header = format!(
            "{:<10}{:>9} {:>11} {:>11} {:>7} {:>7} {:>5} {:>5}  Model",
            "DEVICE", "SIZE", "READ", "WRITE", "R IOPS", "W IOPS", "BUSY", "TEMP"
        );
        fill(
            buf,
            Rect::new(inner.x, inner.y, inner.width, 1),
            Style::new().bg(t.surface),
        );
        text(
            buf,
            inner.x,
            inner.y,
            inner.width,
            &header,
            bold(t.text).bg(t.surface),
        );
    }
    for (i, d) in s.disks.iter().enumerate() {
        let y = inner.y + 1 + i as u16;
        if y >= inner.bottom() {
            break;
        }
        let temp = d.temp_c.map_or("-".into(), |v| format!("{v:.0}°C"));
        let line = format!(
            "{:<10}{:>9} {:>11} {:>11} {:>7.0} {:>7.0} {:>4.0}% {:>5}  {}",
            d.name,
            bytes(d.size),
            rate(d.read_bps),
            rate(d.write_bps),
            d.read_iops,
            d.write_iops,
            d.busy_pct,
            temp,
            d.model
        );
        let style = if selected.as_ref() == Some(&d.name) {
            fill(
                buf,
                Rect::new(inner.x, y, inner.width, 1),
                Style::new().bg(t.select),
            );
            bold(t.bright).bg(t.select)
        } else {
            fg(t.text)
        };
        text(buf, inner.x, y, inner.width, &line, style);
        ctx.hit(
            Rect::new(inner.x, y, inner.width, 1),
            Action::Disk(d.name.clone()),
        );
    }

    let extra = if s.unmounted.is_empty() {
        0
    } else {
        s.unmounted.len() as u16 + 2
    };
    let graph_h = rest.height.saturating_sub(extra).max(5).min(rest.height);
    if let Some(name) = &selected {
        let history = ctx.h.disks.get(name);
        let d = s.disks.iter().find(|d| &d.name == name);
        let parts: Vec<Rect> = split(take(&mut rest, graph_h), 2).collect();
        let read = d.map_or(String::new(), |d| rate(d.read_bps));
        let inner = panel(
            buf,
            &t,
            parts[0],
            &format!("{name} read"),
            t.down,
            &[(&read, bold(t.down))],
        );
        panels::rate_graph(buf, ctx, inner, history.map(|h| &h.down), t.down);
        let write = d.map_or(String::new(), |d| rate(d.write_bps));
        let inner = panel(
            buf,
            &t,
            parts[1],
            &format!("{name} write"),
            t.up,
            &[(&write, bold(t.up))],
        );
        panels::rate_graph(buf, ctx, inner, history.map(|h| &h.up), t.up);
    }

    if extra > 0 && rest.height >= 3 {
        let inner = panel(buf, &t, rest, "Not mounted", t.dim, &[]);
        for (i, p) in s.unmounted.iter().take(inner.height as usize).enumerate() {
            let line = format!(
                "{:<12} {:<8} {:>9}  {}",
                p.name,
                p.fstype,
                bytes(p.size),
                p.label
            );
            text(
                buf,
                inner.x,
                inner.y + i as u16,
                inner.width,
                &line,
                fg(t.dim),
            );
        }
    }
}

pub fn network(buf: &mut Buffer, ctx: &mut Ctx, view: &mut View, area: Rect) {
    let t = ctx.t;
    let s = ctx.s;
    let mut rest = area;
    let selected = view
        .net
        .clone()
        .filter(|n| s.networks.iter().any(|i| &i.name == n))
        .or_else(|| s.networks.iter().find(|n| n.up).map(|n| n.name.clone()));

    let list_h = (s.networks.len() as u16 + 3).min(area.height / 2).max(4);
    let inner = panel(
        buf,
        &t,
        take(&mut rest, list_h),
        "Interfaces",
        t.down,
        &[("click to graph", fg(t.dim))],
    );
    if inner.height > 0 {
        let header = format!(
            "{:<13}{:<6}{:>8} {:>11} {:>11} {:>10} {:>10}  Address",
            "NAME", "STATE", "LINK", "DOWN", "UP", "RX TOTAL", "TX TOTAL"
        );
        fill(
            buf,
            Rect::new(inner.x, inner.y, inner.width, 1),
            Style::new().bg(t.surface),
        );
        text(
            buf,
            inner.x,
            inner.y,
            inner.width,
            &header,
            bold(t.text).bg(t.surface),
        );
    }
    for (i, n) in s.networks.iter().enumerate() {
        let y = inner.y + 1 + i as u16;
        if y >= inner.bottom() {
            break;
        }
        let link = n.speed_mbps.map_or("-".into(), |v| {
            if v >= 1000 {
                format!("{}G", v as f32 / 1000.0)
            } else {
                format!("{v}M")
            }
        });
        let line = format!(
            "{:<13.13}{:<6}{:>8} {:>11} {:>11} {:>10} {:>10}  {}",
            n.name,
            if n.up { "up" } else { "down" },
            link,
            rate(n.rx_bps),
            rate(n.tx_bps),
            bytes(n.rx_total),
            bytes(n.tx_total),
            n.addresses.join(" ")
        );
        let style = if selected.as_ref() == Some(&n.name) {
            fill(
                buf,
                Rect::new(inner.x, y, inner.width, 1),
                Style::new().bg(t.select),
            );
            bold(t.bright).bg(t.select)
        } else {
            fg(if n.up { t.text } else { t.dim })
        };
        text(buf, inner.x, y, inner.width, &line, style);
        ctx.hit(
            Rect::new(inner.x, y, inner.width, 1),
            Action::Net(n.name.clone()),
        );
    }

    let Some(name) = selected else { return };
    let history = ctx.h.networks.get(&name);
    let n = s.networks.iter().find(|n| n.name == name);
    let half = rest.height / 2;
    let now = n.map_or(String::new(), |n| rate(n.rx_bps));
    let inner = panel(
        buf,
        &t,
        take(&mut rest, half),
        &format!("{name} download"),
        t.down,
        &[(&now, bold(t.down))],
    );
    panels::rate_graph(buf, ctx, inner, history.map(|h| &h.down), t.down);
    let now = n.map_or(String::new(), |n| rate(n.tx_bps));
    let inner = panel(
        buf,
        &t,
        rest,
        &format!("{name} upload"),
        t.up,
        &[(&now, bold(t.up))],
    );
    panels::rate_graph(buf, ctx, inner, history.map(|h| &h.up), t.up);
}

pub fn sensors(buf: &mut Buffer, ctx: &mut Ctx, area: Rect) {
    let t = ctx.t;
    let s = ctx.s;
    let mut rest = area;
    let gpu_lines = s.gpus.len() as u16;
    let fan_lines = s.fans.len() as u16 + gpu_lines;
    let fans_h = if fan_lines == 0 {
        0
    } else {
        (fan_lines + 2).min(area.height / 4).max(3)
    };
    let temps_h = rest.height - fans_h;

    let columns = if area.width >= 130 && s.sensors.len() + s.gpus.len() > temps_h as usize {
        2
    } else {
        1
    };
    let inner = panel(
        buf,
        &t,
        take(&mut rest, temps_h),
        "Temperatures",
        t.warn,
        &[("history on the right", fg(t.dim))],
    );
    let mut list: Vec<(String, f32, Option<f32>, Option<&crate::hub::Series>)> = s
        .gpus
        .iter()
        .enumerate()
        .map(|(i, g)| {
            (
                format!("GPU {}", panels::short_model(&g.name)),
                g.temp_c as f32,
                g.temp_slowdown_c.map(|v| v as f32),
                ctx.h.gpus.get(i).map(|h| &h.temp_c),
            )
        })
        .collect();
    list.extend(s.sensors.iter().map(|x| {
        (
            panels::sensor_name(x),
            x.temp_c,
            x.crit_c,
            panels::temp_history(ctx, x),
        )
    }));
    if !inner.is_empty() {
        let per_col = list.len().div_ceil(columns).max(1);
        let cell = inner.width / columns as u16;
        for (i, (name, v, crit, history)) in list.iter().enumerate() {
            let (col, row) = (i / per_col, i % per_col);
            if row >= inner.height as usize {
                continue;
            }
            let x = inner.x + col as u16 * cell;
            let y = inner.y + row as u16;
            let w = cell.saturating_sub(2);
            let spark_w = if w >= 56 { w / 3 } else { 0 };
            let r = Rect::new(x, y, w - spark_w, 1);
            let limit = crit.unwrap_or(100.0);
            let name: String = name.chars().take(23).collect();
            meter(
                buf,
                &t,
                r,
                &name,
                24.min(w / 2),
                v / limit,
                t.temp(*v),
                &format!("{v:.0}°C"),
                6,
            );
            if spark_w > 1 {
                let area = Rect::new(r.right() + 1, y, spark_w - 1, 1);
                graph(buf, area, *history, 100.0, ctx.graph, |_| t.temp(*v));
            }
        }
    }

    if fans_h > 0 {
        let inner = panel(buf, &t, rest, "Fans", t.down, &[]);
        let gpus = s.gpus.iter().filter_map(|g| {
            g.fan_pct
                .map(|f| (format!("GPU {}", g.index), format!("{f}%")))
        });
        let fans = s
            .fans
            .iter()
            .map(|f| (format!("{} {}", f.chip, f.label), format!("{} RPM", f.rpm)));
        for (i, (name, value)) in gpus.chain(fans).take(inner.height as usize).enumerate() {
            let y = inner.y + i as u16;
            text(buf, inner.x, y, 24.min(inner.width), &name, fg(t.dim));
            text(
                buf,
                inner.x + 24,
                y,
                inner.width.saturating_sub(24),
                &value,
                fg(t.text),
            );
        }
    }
}
