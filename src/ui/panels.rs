//! Boxes shared by the overview and the detail pages.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;

use super::widgets::{
    bar, bold, bytes, fg, graph, grid, meter, panel, rate, spans, text, text_right,
};
use super::{Action, Ctx};
use crate::hub::{Series, temp_key};
use crate::metrics::{CpuUsage, Gpu, TempSensor};

/// htop-style segments: user, system, interrupts, waiting on I/O.
pub fn cpu_segments(ctx: &Ctx, u: &CpuUsage) -> [(f32, Color); 4] {
    let t = ctx.t;
    [
        (u.user / 100.0, t.heat(t.cpu, u.total / 100.0)),
        ((u.system + u.steal) / 100.0, t.bad),
        (u.irq / 100.0, t.warn),
        (u.iowait / 100.0, t.dim),
    ]
}

fn average_ghz(ctx: &Ctx) -> f32 {
    let c = &ctx.s.cpu.cores;
    c.iter().map(|c| c.freq_mhz as f32).sum::<f32>() / c.len().max(1) as f32 / 1000.0
}

pub fn cpu_note(ctx: &Ctx) -> Vec<(String, ratatui::style::Style)> {
    let t = ctx.t;
    let c = &ctx.s.cpu;
    let mut note = vec![(
        format!("{:.1}%", c.usage.total),
        bold(t.heat(t.cpu, c.usage.total / 100.0)),
    )];
    if let Some(temp) = c.temp_c {
        note.push((format!("  {temp:.0}°C"), fg(t.temp(temp))));
    }
    note.push((format!("  {:.2} GHz", average_ghz(ctx)), fg(t.text)));
    if let Some(w) = c.power_w {
        note.push((format!("  {w:.0} W"), fg(t.text)));
    }
    note
}

fn as_spans(v: &[(String, ratatui::style::Style)]) -> Vec<(&str, ratatui::style::Style)> {
    v.iter().map(|(s, st)| (s.as_str(), *st)).collect()
}

/// "i5-14600K" out of the marketing name.
pub fn short_model(model: &str) -> String {
    model
        .replace("(R)", "")
        .replace("(TM)", "")
        .replace("Intel Core ", "")
        .replace("AMD ", "")
        .replace("NVIDIA GeForce ", "")
        .replace(" CPU", "")
}

/// Number of grid rows and columns for `n` cores in the given space.
fn core_layout(n: usize, width: u16, height: u16, preferred: u16) -> (usize, usize) {
    if n == 0 || width == 0 || height == 0 {
        return (0, 0);
    }
    let mut cols = ((width / preferred).max(1) as usize).min(n);
    // Too tall: add columns while cells stay readable.
    while n.div_ceil(cols) > height as usize && width as usize / (cols + 1) >= 11 {
        cols += 1;
    }
    (n.div_ceil(cols), cols)
}

/// Height the compact core grid wants at this width.
pub fn core_rows(n: usize, width: u16) -> u16 {
    core_layout(n, width, u16::MAX, 20).0 as u16
}

pub fn core_grid(buf: &mut Buffer, ctx: &mut Ctx, area: Rect) {
    let t = ctx.t;
    let cores = &ctx.s.cpu.cores;
    let (rows, cols) = core_layout(cores.len(), area.width, area.height, 20);
    if rows == 0 {
        return;
    }
    let cell = area.width / cols as u16;
    let mut spots = Vec::new();
    for (i, c) in cores.iter().enumerate() {
        let (col, row) = (i / rows, i % rows);
        if row >= area.height as usize {
            continue;
        }
        let x = area.x + col as u16 * cell;
        let y = area.y + row as u16;
        let w = cell.saturating_sub(1);
        let label = format!("{}{}", c.kind, c.id);
        let color = if c.kind == "E" { t.dim } else { t.accent };
        text(buf, x, y, 3, &label, fg(color));
        let temp = c.temp_c.filter(|_| w >= 17);
        let temp_w = if temp.is_some() { 4 } else { 0 };
        let value_w = 4;
        let bar_w = w.saturating_sub(4 + value_w + temp_w);
        bar(buf, &t, x + 4, y, bar_w, &cpu_segments(ctx, &c.usage));
        text_right(
            buf,
            x + 4 + bar_w,
            x + 4 + bar_w + value_w,
            y,
            &format!("{:.0}%", c.usage.total),
            fg(t.heat(t.text, c.usage.total / 100.0)),
        );
        if let Some(v) = temp {
            text_right(
                buf,
                x + w - temp_w,
                x + w,
                y,
                &format!("{v:.0}°"),
                fg(t.temp(v)),
            );
        }
        spots.push((Rect::new(x, y, w, 1), c.id));
    }
    for (r, id) in spots {
        ctx.hit(r, Action::Core(id));
    }
}

/// A graph on a percentage scale with guides.
pub fn percent_graph(buf: &mut Buffer, ctx: &Ctx, area: Rect, data: Option<&Series>, base: Color) {
    let t = ctx.t;
    grid(buf, &t, area, 100.0, "%");
    graph(buf, area, data, 100.0, ctx.graph, |level| {
        t.heat(base, level)
    });
}

pub fn cpu(buf: &mut Buffer, ctx: &mut Ctx, area: Rect) {
    let t = ctx.t;
    let note = cpu_note(ctx);
    let title = format!("CPU · {}", short_model(&ctx.s.cpu.model));
    let inner = panel(buf, &t, area, &title, t.cpu, &as_spans(&note));
    if inner.is_empty() {
        return;
    }
    let n = ctx.s.cpu.cores.len();
    if inner.width >= 86 {
        // graph on the left, cores on the right
        let grid_w = (inner.width * 45 / 100).max(40);
        let graph_area = Rect::new(inner.x, inner.y, inner.width - grid_w - 1, inner.height);
        percent_graph(buf, ctx, graph_area, Some(&ctx.h.cpu), t.cpu);
        core_grid(
            buf,
            ctx,
            Rect::new(graph_area.right() + 1, inner.y, grid_w, inner.height),
        );
    } else {
        let wanted = core_rows(n, inner.width);
        let grid_h = wanted.min(inner.height.saturating_sub(2)).max(1);
        let graph_area = Rect::new(inner.x, inner.y, inner.width, inner.height - grid_h);
        percent_graph(buf, ctx, graph_area, Some(&ctx.h.cpu), t.cpu);
        core_grid(
            buf,
            ctx,
            Rect::new(inner.x, graph_area.bottom(), inner.width, grid_h),
        );
    }
}

pub fn gpu_note(ctx: &Ctx, g: &Gpu) -> Vec<(String, ratatui::style::Style)> {
    let t = ctx.t;
    vec![
        (
            format!("{}%", g.util_pct),
            bold(t.heat(t.gpu, g.util_pct as f32 / 100.0)),
        ),
        (format!("  {}°C", g.temp_c), fg(t.temp(g.temp_c as f32))),
        (format!("  {:.0} W", g.power_w), fg(t.text)),
        (format!("  {}", g.pstate), fg(t.dim)),
    ]
}

/// Text to show in place of GPU boxes.
pub fn gpu_missing(buf: &mut Buffer, ctx: &Ctx, area: Rect) {
    let t = ctx.t;
    let inner = panel(buf, &t, area, "GPU", t.gpu, &[]);
    let why = ctx.s.gpu_error.as_deref().unwrap_or("No NVIDIA GPU found");
    text(
        buf,
        inner.x + 1,
        inner.y,
        inner.width.saturating_sub(1),
        why,
        fg(t.dim),
    );
}

pub fn gpu(buf: &mut Buffer, ctx: &mut Ctx, area: Rect) {
    let t = ctx.t;
    let s = ctx.s;
    let Some(g) = s.gpus.first() else {
        return gpu_missing(buf, ctx, area);
    };
    let note = gpu_note(ctx, g);
    let title = format!("GPU · {}", short_model(&g.name));
    let inner = panel(buf, &t, area, &title, t.gpu, &as_spans(&note));
    if inner.is_empty() {
        return;
    }
    let meters_w = if inner.width >= 86 {
        (inner.width * 45 / 100).max(40)
    } else if inner.width >= 56 {
        34
    } else {
        inner.width
    };
    if meters_w < inner.width {
        let graph_area = Rect::new(inner.x, inner.y, inner.width - meters_w - 1, inner.height);
        percent_graph(
            buf,
            ctx,
            graph_area,
            ctx.h.gpus.first().map(|h| &h.util),
            t.gpu,
        );
    }
    let x = inner.right() - meters_w;
    gpu_meters(buf, ctx, g, Rect::new(x, inner.y, meters_w, inner.height));
}

/// One line each, most important first, as many as fit.
pub fn gpu_meters(buf: &mut Buffer, ctx: &Ctx, g: &Gpu, area: Rect) {
    let t = ctx.t;
    let frac = |a: f32, b: f32| if b > 0.0 { a / b } else { 0.0 };
    let mut lines: Vec<(&str, f32, Color, String)> = vec![
        (
            "Core",
            g.util_pct as f32 / 100.0,
            t.heat(t.gpu, g.util_pct as f32 / 100.0),
            format!("{}%", g.util_pct),
        ),
        (
            "VRAM",
            frac(g.mem_used as f32, g.mem_total as f32),
            t.mem,
            format!("{}/{}", bytes(g.mem_used), bytes(g.mem_total)),
        ),
        (
            "MemCtl",
            g.mem_ctrl_pct as f32 / 100.0,
            t.cpu,
            format!("{}%", g.mem_ctrl_pct),
        ),
        (
            "Power",
            frac(g.power_w, g.power_limit_w),
            t.disk,
            format!("{:.0}/{:.0} W", g.power_w, g.power_limit_w),
        ),
        (
            "Temp",
            g.temp_c as f32 / 100.0,
            t.temp(g.temp_c as f32),
            format!("{}°C", g.temp_c),
        ),
    ];
    if let Some(f) = g.fan_pct {
        lines.push(("Fan", f as f32 / 100.0, t.down, format!("{f}%")));
    }
    for (label, value) in [
        ("Encode", g.encoder_pct),
        ("Decode", g.decoder_pct),
        ("JPEG", g.jpeg_pct),
        ("OFA", g.ofa_pct),
    ] {
        if let Some(v) = value {
            lines.push((label, v as f32 / 100.0, t.up, format!("{v}%")));
        }
    }
    draw_meters(buf, ctx, area, &lines);
}

/// Only the engines, for the GPU page where memory, power and heat have their own graphs.
pub fn engine_meters(buf: &mut Buffer, ctx: &Ctx, g: &Gpu, area: Rect) {
    let t = ctx.t;
    let lines: Vec<(&str, f32, Color, String)> = [
        ("Compute", Some(g.util_pct), t.gpu),
        ("MemCtl", Some(g.mem_ctrl_pct), t.cpu),
        ("Encode", g.encoder_pct, t.up),
        ("Decode", g.decoder_pct, t.up),
        ("JPEG", g.jpeg_pct, t.up),
        ("OFA", g.ofa_pct, t.up),
    ]
    .into_iter()
    .filter_map(|(label, v, color)| v.map(|v| (label, v as f32 / 100.0, color, format!("{v}%"))))
    .collect();
    draw_meters(buf, ctx, area, &lines);
}

fn draw_meters(buf: &mut Buffer, ctx: &Ctx, area: Rect, lines: &[(&str, f32, Color, String)]) {
    let t = ctx.t;
    let value_w = 15.min(area.width / 2);
    for (i, (label, f, color, value)) in lines.iter().take(area.height as usize).enumerate() {
        let r = Rect::new(area.x, area.y + i as u16, area.width, 1);
        meter(buf, &t, r, label, 8, *f, *color, value, value_w);
    }
}

pub fn memory(buf: &mut Buffer, ctx: &mut Ctx, area: Rect) {
    let t = ctx.t;
    let m = &ctx.s.memory;
    let frac = |v: u64| v as f32 / m.total.max(1) as f32;
    let inner = panel(
        buf,
        &t,
        area,
        "Memory",
        t.mem,
        &[
            (&format!("{:.0}%", frac(m.used) * 100.0), bold(t.mem)),
            (&format!("  of {}", bytes(m.total)), fg(t.dim)),
        ],
    );
    if inner.is_empty() {
        return;
    }
    // "cached" overlaps with available memory, so it is drawn after what is in use.
    let cache = m.cached.min(m.total - m.used.min(m.total));
    let value_w = 17.min(inner.width / 2);
    let row = |i: u16| Rect::new(inner.x, inner.y + i, inner.width, 1);
    let bar_w = inner.width.saturating_sub(5 + value_w + 1);
    let mut y = 0;
    if inner.height > y {
        text(buf, inner.x, inner.y, 5, "RAM", fg(t.dim));
        bar(
            buf,
            &t,
            inner.x + 5,
            inner.y,
            bar_w,
            &[(frac(m.used), t.mem), (frac(cache), t.cpu)],
        );
        let value = format!("{}/{}", bytes(m.used), bytes(m.total));
        text_right(
            buf,
            inner.right() - value_w,
            inner.right(),
            inner.y,
            &value,
            fg(t.text),
        );
        y += 1;
    }
    if inner.height > y {
        let f = m.swap_used as f32 / m.swap_total.max(1) as f32;
        let value = format!("{}/{}", bytes(m.swap_used), bytes(m.swap_total));
        meter(buf, &t, row(y), "Swap", 5, f, t.disk, &value, value_w);
        y += 1;
    }
    if inner.height > y {
        spans(
            buf,
            inner.x,
            inner.y + y,
            inner.width,
            &[
                ("■ ", fg(t.mem)),
                (&format!("used {}  ", bytes(m.used)), fg(t.text)),
                ("■ ", fg(t.cpu)),
                (&format!("cache {}  ", bytes(cache)), fg(t.text)),
                ("■ ", fg(t.border)),
                (&format!("free {}", bytes(m.free)), fg(t.text)),
            ],
        );
        y += 1;
    }
    if inner.height > y + 1 {
        let g = Rect::new(inner.x, inner.y + y, inner.width, inner.height - y);
        percent_graph(buf, ctx, g, Some(&ctx.h.memory_pct), t.mem);
    }
}

pub fn disks(buf: &mut Buffer, ctx: &mut Ctx, area: Rect) {
    let t = ctx.t;
    let s = ctx.s;
    let (read, write) = s
        .disks
        .iter()
        .fold((0.0, 0.0), |a, d| (a.0 + d.read_bps, a.1 + d.write_bps));
    let inner = panel(
        buf,
        &t,
        area,
        "Disks",
        t.disk,
        &[
            (&format!("R {}", rate(read)), fg(t.down)),
            (&format!("  W {}", rate(write)), fg(t.up)),
        ],
    );
    if inner.is_empty() {
        return;
    }
    let mut y = inner.y;
    let device_lines = (s.disks.len() as u16).min(inner.height / 2);
    let value_w = 17.min(inner.width / 2);
    for f in s
        .filesystems
        .iter()
        .take((inner.height - device_lines) as usize)
    {
        let value = format!("{}/{}", bytes(f.used), bytes(f.total));
        let frac = f.used_fraction() as f32;
        let r = Rect::new(inner.x, y, inner.width, 1);
        let label: String = f.mount.chars().take(9).collect();
        meter(
            buf,
            &t,
            r,
            &label,
            10,
            frac,
            t.heat(t.disk, frac),
            &value,
            value_w,
        );
        y += 1;
    }
    for d in s
        .disks
        .iter()
        .take(inner.bottom().saturating_sub(y) as usize)
    {
        let temp = d.temp_c.map(|v| format!("{v:.0}°C")).unwrap_or_default();
        let busy = if inner.width >= 49 {
            format!(" {:>3.0}% busy", d.busy_pct)
        } else {
            String::new()
        };
        spans(
            buf,
            inner.x,
            y,
            inner.width.saturating_sub(5),
            &[
                (&format!("{:<10}", d.name), fg(t.dim)),
                (&format!("R {:<10}", rate(d.read_bps)), fg(t.down)),
                (&format!(" W {:<10}", rate(d.write_bps)), fg(t.up)),
                (&busy, fg(t.dim)),
            ],
        );
        if let Some(v) = d.temp_c {
            text_right(
                buf,
                inner.right() - 5,
                inner.right(),
                y,
                &temp,
                fg(t.temp(v)),
            );
        }
        ctx.hit(
            Rect::new(inner.x, y, inner.width, 1),
            Action::Disk(d.name.clone()),
        );
        y += 1;
    }
}

/// Upper bound for a byte-rate graph, never below 10 KB/s so noise stays flat.
pub fn rate_scale(data: Option<&Series>, columns: u16) -> f32 {
    data.map(|d| {
        d.iter()
            .rev()
            .take(columns as usize * 2)
            .copied()
            .fold(0.0, f32::max)
    })
    .unwrap_or(0.0)
    .max(10.0 * 1024.0)
}

pub fn rate_graph(buf: &mut Buffer, ctx: &Ctx, area: Rect, data: Option<&Series>, color: Color) {
    let t = ctx.t;
    let max = rate_scale(data, area.width);
    graph(buf, area, data, max, ctx.graph, |_| color);
    if area.height >= 3 {
        text(
            buf,
            area.x,
            area.y,
            area.width,
            &rate(max as f64),
            fg(t.dim),
        );
    }
}

pub fn network(buf: &mut Buffer, ctx: &mut Ctx, area: Rect) {
    let t = ctx.t;
    let s = ctx.s;
    // The busiest physical link leads; tunnels would double-count its traffic.
    let main = s
        .networks
        .iter()
        .filter(|n| n.up)
        .max_by(|a, b| (a.physical, a.rx_total).cmp(&(b.physical, b.rx_total)));
    let title = main.map_or("Network".to_string(), |n| format!("Network · {}", n.name));
    let note = main.map(|n| (rate(n.rx_bps), rate(n.tx_bps)));
    let inner = match &note {
        Some((rx, tx)) => panel(
            buf,
            &t,
            area,
            &title,
            t.down,
            &[
                (&format!("▼ {rx}"), fg(t.down)),
                (&format!("  ▲ {tx}"), fg(t.up)),
            ],
        ),
        None => panel(buf, &t, area, &title, t.down, &[]),
    };
    let Some(n) = main else { return };
    if inner.is_empty() {
        return;
    }
    let list = (s.networks.len() as u16).min(inner.height.saturating_sub(4).clamp(1, 3));
    let graphs = inner.height.saturating_sub(list);
    let history = ctx.h.networks.get(&n.name);
    let down_h = graphs.div_ceil(2);
    rate_graph(
        buf,
        ctx,
        Rect::new(inner.x, inner.y, inner.width, down_h),
        history.map(|h| &h.down),
        t.down,
    );
    rate_graph(
        buf,
        ctx,
        Rect::new(inner.x, inner.y + down_h, inner.width, graphs - down_h),
        history.map(|h| &h.up),
        t.up,
    );
    for (i, n) in s.networks.iter().take(list as usize).enumerate() {
        let y = inner.y + graphs + i as u16;
        let address = n.addresses.first().map(String::as_str).unwrap_or("-");
        spans(
            buf,
            inner.x,
            y,
            inner.width,
            &[
                (
                    if n.up { "● " } else { "○ " },
                    fg(if n.up { t.good } else { t.dim }),
                ),
                (&format!("{:<9}", n.name), fg(t.text)),
                (&format!("{address:<16}"), fg(t.dim)),
                (&format!(" ▼{}", rate(n.rx_bps)), fg(t.down)),
                (&format!(" ▲{}", rate(n.tx_bps)), fg(t.up)),
            ],
        );
        ctx.hit(
            Rect::new(inner.x, y, inner.width, 1),
            Action::Net(n.name.clone()),
        );
    }
}

/// Readable names for hwmon chips.
pub fn sensor_name(s: &TempSensor) -> String {
    match s.chip.as_str() {
        "coretemp" | "k10temp" => format!("CPU {}", s.label.replace("Package id 0", "package")),
        "nvme" => format!("{} {}", s.device, s.label),
        "spd5118" => format!("RAM {}", s.device),
        "acpitz" => "Mainboard (ACPI)".into(),
        chip if chip.starts_with("r8169") || chip.starts_with("iwlwifi") => "Network card".into(),
        chip => format!("{chip} {}", s.label),
    }
}

/// The handful of temperatures worth a spot on the overview.
pub fn temperatures(buf: &mut Buffer, ctx: &mut Ctx, area: Rect) {
    let t = ctx.t;
    let s = ctx.s;
    let inner = panel(buf, &t, area, "Temperatures", t.warn, &[]);
    if inner.is_empty() {
        return;
    }
    let mut list: Vec<(String, f32)> = Vec::new();
    if let Some(v) = s.cpu.temp_c {
        list.push(("CPU".into(), v));
    }
    for g in &s.gpus {
        list.push(("GPU".into(), g.temp_c as f32));
        if let Some(v) = g.temp_mem_c {
            list.push(("GPU memory".into(), v as f32));
        }
    }
    for sensor in &s.sensors {
        let primary = match sensor.chip.as_str() {
            "nvme" => sensor.label == "Composite",
            "coretemp" | "k10temp" => false,
            _ => true,
        };
        if primary {
            let name = if sensor.chip == "nvme" {
                sensor.device.clone()
            } else {
                sensor_name(sensor)
            };
            list.push((name, sensor.temp_c));
        }
    }
    let label_w = 18.min(inner.width / 2);
    for (i, (name, v)) in list.iter().take(inner.height as usize).enumerate() {
        let r = Rect::new(inner.x, inner.y + i as u16, inner.width, 1);
        let name: String = name.chars().take(label_w as usize - 1).collect();
        meter(
            buf,
            &t,
            r,
            &name,
            label_w,
            v / 100.0,
            t.temp(*v),
            &format!("{v:.0}°C"),
            5,
        );
    }
}

pub fn temp_history<'a>(ctx: &Ctx<'a>, s: &TempSensor) -> Option<&'a Series> {
    ctx.h.temps.get(&temp_key(&s.chip, &s.device, &s.label))
}
