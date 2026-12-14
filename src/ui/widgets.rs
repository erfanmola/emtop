//! Drawing primitives that write straight into the buffer.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};

use super::theme::Theme;
use crate::hub::Series;

/// A run of styled text.
pub type Span<'a> = (&'a str, Style);

pub fn fg(c: Color) -> Style {
    Style::new().fg(c)
}

pub fn bold(c: Color) -> Style {
    Style::new().fg(c).add_modifier(Modifier::BOLD)
}

/// Writes `text` clipped to `max` cells and returns the cells used.
pub fn text(buf: &mut Buffer, x: u16, y: u16, max: u16, s: &str, style: Style) -> u16 {
    let area = *buf.area();
    if max == 0 || y >= area.bottom() || x >= area.right() {
        return 0;
    }
    let max = max.min(area.right() - x);
    let (end, _) = buf.set_stringn(x, y, s, max as usize, style);
    end - x
}

pub fn spans(buf: &mut Buffer, x: u16, y: u16, max: u16, parts: &[Span]) -> u16 {
    let mut used = 0;
    for (s, style) in parts {
        used += text(buf, x + used, y, max.saturating_sub(used), s, *style);
    }
    used
}

/// Right-aligned text ending at `right` (exclusive).
pub fn text_right(buf: &mut Buffer, left: u16, right: u16, y: u16, s: &str, style: Style) {
    let w = s.chars().count() as u16;
    let x = right.saturating_sub(w).max(left);
    text(buf, x, y, right.saturating_sub(x), s, style);
}

pub fn fill(buf: &mut Buffer, area: Rect, style: Style) {
    let area = area.intersection(*buf.area());
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            buf[(x, y)].set_symbol(" ").set_style(style);
        }
    }
}

/// Rounded box with a title on the left and a note on the right. Returns the inside.
pub fn panel(
    buf: &mut Buffer,
    t: &Theme,
    area: Rect,
    title: &str,
    color: Color,
    note: &[Span],
) -> Rect {
    if area.width < 4 || area.height < 2 {
        return Rect::default();
    }
    let border = fg(t.border);
    let (l, r, top, bottom) = (area.x, area.right() - 1, area.y, area.bottom() - 1);
    for x in l + 1..r {
        text(buf, x, top, 1, "─", border);
        text(buf, x, bottom, 1, "─", border);
    }
    for y in top + 1..bottom {
        text(buf, l, y, 1, "│", border);
        text(buf, r, y, 1, "│", border);
    }
    text(buf, l, top, 1, "╭", border);
    text(buf, r, top, 1, "╮", border);
    text(buf, l, bottom, 1, "╰", border);
    text(buf, r, bottom, 1, "╯", border);
    let inner_w = area.width - 4;
    let used = text(buf, l + 2, top, inner_w, &format!(" {title} "), bold(color));
    let note_w: u16 = note.iter().map(|(s, _)| s.chars().count() as u16).sum();
    if note_w > 0 && used + note_w + 2 <= inner_w {
        let x = r - 2 - note_w - 1;
        text(buf, x, top, 1, " ", border);
        let w = spans(buf, x + 1, top, note_w, note);
        text(buf, x + 1 + w, top, 1, " ", border);
    } else if note_w > 0 {
        // Too narrow for everything: keep the first (most important) span.
        let (s, style) = note[0];
        let w = s.chars().count() as u16;
        if used + w + 2 <= inner_w {
            text(buf, r - 2 - w, top, w + 1, &format!("{s} "), style);
        }
    }
    Rect::new(area.x + 1, area.y + 1, area.width - 2, area.height - 2)
}

#[derive(Clone, Copy, PartialEq)]
pub enum GraphStyle {
    Braille,
    Block,
}

/// Filled area graph, newest sample at the right edge.
/// `color` receives the height of a cell row in 0..1.
pub fn graph(
    buf: &mut Buffer,
    area: Rect,
    data: Option<&Series>,
    max: f32,
    style: GraphStyle,
    color: impl Fn(f32) -> Color,
) {
    let area = area.intersection(*buf.area());
    let Some(data) = data else { return };
    if area.is_empty() || max <= 0.0 {
        return;
    }
    let (per_cell_x, per_cell_y) = match style {
        GraphStyle::Braille => (2usize, 4usize),
        GraphStyle::Block => (1, 8),
    };
    let columns = area.width as usize * per_cell_x;
    let dots = area.height as usize * per_cell_y;
    let skip = data.len().saturating_sub(columns);
    let offset = columns.saturating_sub(data.len());
    let height = |column: usize| -> usize {
        if column < offset {
            return 0;
        }
        let v = data[skip + column - offset];
        // Always draw a baseline so an idle graph still reads as a graph.
        ((v / max).clamp(0.0, 1.0) * dots as f32).round().max(1.0) as usize
    };
    // Dot bits of the left and right braille columns, bottom row first.
    const LEFT: [u32; 4] = [0x40, 0x04, 0x02, 0x01];
    const RIGHT: [u32; 4] = [0x80, 0x20, 0x10, 0x08];
    const BLOCKS: [&str; 9] = [" ", "▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];
    let mut symbol = [0u8; 4];
    for cx in 0..area.width as usize {
        let h: [usize; 2] = [
            height(cx * per_cell_x),
            height(cx * per_cell_x + per_cell_x - 1),
        ];
        for row in 0..area.height as usize {
            let base = row * per_cell_y;
            let level = (row as f32 + 0.5) / area.height as f32;
            let y = area.bottom() - 1 - row as u16;
            let x = area.x + cx as u16;
            let s: &str = match style {
                GraphStyle::Braille => {
                    let mut bits = 0;
                    for d in 0..4 {
                        if h[0] > base + d {
                            bits |= LEFT[d];
                        }
                        if h[1] > base + d {
                            bits |= RIGHT[d];
                        }
                    }
                    if bits == 0 {
                        continue;
                    }
                    char::from_u32(0x2800 + bits)
                        .unwrap_or(' ')
                        .encode_utf8(&mut symbol)
                }
                GraphStyle::Block => {
                    let fill = h[0].saturating_sub(base).min(8);
                    if fill == 0 {
                        continue;
                    }
                    BLOCKS[fill]
                }
            };
            buf[(x, y)].set_symbol(s).set_fg(color(level));
        }
    }
}

/// Faint horizontal guides with percentage labels, drawn before the graph.
pub fn grid(buf: &mut Buffer, t: &Theme, area: Rect, max: f32, unit: &str) {
    if area.height < 5 || area.width < 20 {
        return;
    }
    let style = fg(t.border);
    for (i, frac) in [1.0f32, 0.5].iter().enumerate() {
        let y = area.y + if i == 0 { 0 } else { area.height / 2 };
        for x in (area.x..area.right()).step_by(4) {
            text(buf, x, y, 1, "┈", style);
        }
        text(
            buf,
            area.x,
            y,
            8,
            &format!("{:.0}{unit}", max * frac),
            fg(t.dim),
        );
    }
}

/// Horizontal bar made of stacked segments, each `(fraction, colour)`.
pub fn bar(buf: &mut Buffer, t: &Theme, x: u16, y: u16, width: u16, segments: &[(f32, Color)]) {
    if width == 0 {
        return;
    }
    let eighths = width as f32 * 8.0;
    const PARTIAL: [&str; 8] = ["", "▏", "▎", "▍", "▌", "▋", "▊", "▉"];
    let mut ends = Vec::with_capacity(segments.len());
    let mut total = 0.0;
    for (frac, color) in segments {
        total = (total + frac.max(0.0)).min(1.0);
        ends.push((total * eighths, *color));
    }
    let filled = (total * eighths).round() as u32;
    for i in 0..width {
        let start = i as u32 * 8;
        let amount = filled.saturating_sub(start).min(8);
        let (symbol, color) = if amount == 0 {
            (" ", t.text)
        } else {
            // The segment under the middle of the filled part colours the cell.
            let middle = start as f32 + amount as f32 / 2.0;
            let color = ends
                .iter()
                .find(|(end, _)| *end >= middle)
                .or(ends.last())
                .map_or(t.text, |(_, c)| *c);
            (
                if amount == 8 {
                    "█"
                } else {
                    PARTIAL[amount as usize]
                },
                color,
            )
        };
        text(
            buf,
            x + i,
            y,
            1,
            symbol,
            Style::new().fg(color).bg(t.surface),
        );
    }
}

/// "label ████▌      value" in one line.
#[allow(clippy::too_many_arguments)]
pub fn meter(
    buf: &mut Buffer,
    t: &Theme,
    area: Rect,
    label: &str,
    label_w: u16,
    fraction: f32,
    color: Color,
    value: &str,
    value_w: u16,
) {
    if area.is_empty() {
        return;
    }
    text(
        buf,
        area.x,
        area.y,
        label_w.min(area.width),
        label,
        fg(t.dim),
    );
    let value_w = value_w.min(area.width.saturating_sub(label_w));
    let bar_w = area.width.saturating_sub(label_w + value_w + 1);
    bar(
        buf,
        t,
        area.x + label_w,
        area.y,
        bar_w,
        &[(fraction, color)],
    );
    text_right(
        buf,
        area.right() - value_w,
        area.right(),
        area.y,
        value,
        fg(t.text),
    );
}

pub fn bytes(v: u64) -> String {
    scaled(v as f64, "B")
}

pub fn rate(v: f64) -> String {
    format!("{}/s", scaled(v, "B"))
}

fn scaled(mut v: f64, base: &str) -> String {
    const UNITS: [&str; 5] = ["", "K", "M", "G", "T"];
    let mut i = 0;
    while v >= 1000.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{v:.0} {base}")
    } else if v < 10.0 {
        format!("{v:.2} {}{base}", UNITS[i])
    } else if v < 100.0 {
        format!("{v:.1} {}{base}", UNITS[i])
    } else {
        format!("{v:.0} {}{base}", UNITS[i])
    }
}

/// Compact size for table columns: "51.7M".
pub fn short(v: u64) -> String {
    scaled(v as f64, "").replace(' ', "")
}

pub fn uptime(secs: u64) -> String {
    let (d, h, m) = (secs / 86_400, secs / 3600 % 24, secs / 60 % 60);
    if d > 0 {
        format!("{d}d {h}h {m}m")
    } else if h > 0 {
        format!("{h}h {m}m")
    } else {
        format!("{m}m {}s", secs % 60)
    }
}

/// htop's TIME+ column.
pub fn cpu_time(secs: f64) -> String {
    let total = secs as u64;
    if total >= 3600 {
        format!("{}h{:02}:{:02}", total / 3600, total / 60 % 60, total % 60)
    } else {
        format!("{}:{:05.2}", total / 60, secs % 60.0)
    }
}
