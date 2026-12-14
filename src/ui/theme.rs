use ratatui::buffer::Buffer;
use ratatui::style::Color;

pub const NAMES: [&str; 4] = ["midnight", "gruvbox", "nord", "terminal"];

#[derive(Clone, Copy)]
pub struct Theme {
    pub bg: Color,
    /// Background of bars, tabs and the selected modal entry.
    pub surface: Color,
    pub border: Color,
    pub text: Color,
    pub dim: Color,
    pub bright: Color,
    pub accent: Color,
    pub select: Color,
    pub cpu: Color,
    pub gpu: Color,
    pub mem: Color,
    pub disk: Color,
    pub down: Color,
    pub up: Color,
    pub good: Color,
    pub warn: Color,
    pub bad: Color,
}

const fn rgb(v: u32) -> Color {
    Color::Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

impl Theme {
    pub fn named(name: &str) -> Theme {
        match name {
            "gruvbox" => Theme {
                bg: rgb(0x1d2021),
                surface: rgb(0x32302f),
                border: rgb(0x504945),
                text: rgb(0xd5c4a1),
                dim: rgb(0x928374),
                bright: rgb(0xfbf1c7),
                accent: rgb(0xfabd2f),
                select: rgb(0x504945),
                cpu: rgb(0x83a598),
                gpu: rgb(0xb8bb26),
                mem: rgb(0xd3869b),
                disk: rgb(0xfe8019),
                down: rgb(0x8ec07c),
                up: rgb(0xfabd2f),
                good: rgb(0xb8bb26),
                warn: rgb(0xfabd2f),
                bad: rgb(0xfb4934),
            },
            "nord" => Theme {
                bg: rgb(0x2e3440),
                surface: rgb(0x3b4252),
                border: rgb(0x4c566a),
                text: rgb(0xd8dee9),
                dim: rgb(0x7b88a1),
                bright: rgb(0xeceff4),
                accent: rgb(0x88c0d0),
                select: rgb(0x434c5e),
                cpu: rgb(0x81a1c1),
                gpu: rgb(0xa3be8c),
                mem: rgb(0xb48ead),
                disk: rgb(0xd08770),
                down: rgb(0x8fbcbb),
                up: rgb(0xebcb8b),
                good: rgb(0xa3be8c),
                warn: rgb(0xebcb8b),
                bad: rgb(0xbf616a),
            },
            "terminal" => Theme {
                bg: Color::Reset,
                surface: Color::Indexed(236),
                border: Color::DarkGray,
                text: Color::Reset,
                dim: Color::DarkGray,
                bright: Color::White,
                accent: Color::Cyan,
                select: Color::Indexed(238),
                cpu: Color::Blue,
                gpu: Color::Green,
                mem: Color::Magenta,
                disk: Color::Yellow,
                down: Color::Cyan,
                up: Color::Yellow,
                good: Color::Green,
                warn: Color::Yellow,
                bad: Color::Red,
            },
            _ => Theme {
                bg: rgb(0x0f111a),
                surface: rgb(0x1b1f2e),
                border: rgb(0x2f354d),
                text: rgb(0xc0caf5),
                dim: rgb(0x6b7394),
                bright: rgb(0xeef1ff),
                accent: rgb(0x7dcfff),
                select: rgb(0x2b3354),
                cpu: rgb(0x7aa2f7),
                gpu: rgb(0x9ece6a),
                mem: rgb(0xbb9af7),
                disk: rgb(0xff9e64),
                down: rgb(0x73daca),
                up: rgb(0xe0af68),
                good: rgb(0x9ece6a),
                warn: rgb(0xe0af68),
                bad: rgb(0xf7768e),
            },
        }
    }

    /// Load colour: stays in `base` while calm, then moves to warn and bad. `level` is 0..1.
    pub fn heat(&self, base: Color, level: f32) -> Color {
        if level < 0.5 {
            base
        } else if level < 0.75 {
            blend(base, self.warn, (level - 0.5) * 4.0)
        } else {
            blend(self.warn, self.bad, ((level - 0.75) * 4.0).min(1.0))
        }
    }

    pub fn temp(&self, celsius: f32) -> Color {
        if celsius < 60.0 {
            self.good
        } else if celsius < 80.0 {
            self.warn
        } else {
            self.bad
        }
    }
}

pub fn blend(a: Color, b: Color, t: f32) -> Color {
    match (a, b) {
        (Color::Rgb(ar, ag, ab), Color::Rgb(br, bg, bb)) => {
            let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t.clamp(0.0, 1.0)) as u8;
            Color::Rgb(mix(ar, br), mix(ag, bg), mix(ab, bb))
        }
        _ if t < 0.5 => a,
        _ => b,
    }
}

/// Replaces 24-bit colours with the nearest xterm-256 ones.
pub fn downsample(buf: &mut Buffer) {
    for cell in &mut buf.content {
        cell.fg = to_256(cell.fg);
        cell.bg = to_256(cell.bg);
    }
}

fn to_256(c: Color) -> Color {
    let Color::Rgb(r, g, b) = c else { return c };
    const STEPS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let near = |v: u8| {
        (0..6)
            .min_by_key(|&i| (STEPS[i] as i32 - v as i32).abs())
            .unwrap_or(0)
    };
    let dist = |x: u8, y: u8, z: u8| {
        [(x, r), (y, g), (z, b)]
            .iter()
            .map(|&(p, q)| (p as i32 - q as i32).pow(2))
            .sum::<i32>()
    };
    let (ri, gi, bi) = (near(r), near(g), near(b));
    let cube = dist(STEPS[ri], STEPS[gi], STEPS[bi]);
    let gray = (((r as u32 + g as u32 + b as u32) / 3).saturating_sub(3) / 10).min(23) as u8;
    let level = 8 + gray * 10;
    if dist(level, level, level) < cube {
        Color::Indexed(232 + gray)
    } else {
        Color::Indexed((16 + 36 * ri + 6 * gi + bi) as u8)
    }
}
