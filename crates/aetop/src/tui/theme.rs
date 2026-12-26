// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! Colors for the terminal view. `t` cycles the themes. `Mono` uses no color
//! at all, for terminals and pipes that cannot show it.
//!
//! The `default` theme is quiet: a near black ground, one neutral border for
//! every panel, and one accent that marks the focused panel and the charts.
//! Color beyond that means something: a model, or how full a limit is. State
//! is also shown by words and glyphs. The `safe` theme puts the Okabe and Ito
//! (2008) color universal design palette on the same ground, for common color
//! vision differences. The `spectrum` theme blends the usage color along the
//! HSV hue wheel from green to red.

use ratatui::style::Color;

/// A color as hue (0 to 360 degrees), saturation and value (0 to 100 percent).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hsv {
    pub h: u16,
    pub s: u8,
    pub v: u8,
}

impl Hsv {
    pub const fn new(h: u16, s: u8, v: u8) -> Hsv {
        Hsv { h, s, v }
    }

    pub fn rgb(self) -> Rgb {
        hsv_to_rgb(
            f64::from(self.h),
            f64::from(self.s) / 100.0,
            f64::from(self.v) / 100.0,
        )
    }

    /// The color `t` of the way (0 to 1) from `self` to `to`. The hue takes
    /// the shorter way round the wheel.
    fn mix(self, to: Hsv, t: f64) -> Rgb {
        let (a, b) = (f64::from(self.h), f64::from(to.h));
        let turn = (b - a + 540.0).rem_euclid(360.0) - 180.0;
        let by = |x: u8, y: u8| f64::from(x) + (f64::from(y) - f64::from(x)) * t;
        hsv_to_rgb(
            a + turn * t,
            by(self.s, to.s) / 100.0,
            by(self.v, to.v) / 100.0,
        )
    }
}

/// HSV to RGB. `h` is in degrees and wraps (360 is 0), `s` and `v` run 0 to 1
/// and are clamped.
pub fn hsv_to_rgb(h: f64, s: f64, v: f64) -> Rgb {
    let (s, v) = (s.clamp(0.0, 1.0), v.clamp(0.0, 1.0));
    let h = h.rem_euclid(360.0) / 60.0;
    let c = v * s;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u8 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    let byte = |n: f64| ((n + m) * 255.0).round() as u8;
    Rgb(byte(r), byte(g), byte(b))
}

/// Usage thresholds, in percent of the limit. The usage color holds its calm
/// stop below `USAGE_RISING`, moves to the next stop at each threshold, and
/// stays at the alarm stop from `USAGE_LIMIT` up.
pub const USAGE_RISING: f64 = 50.0;
pub const USAGE_HIGH: f64 = 70.0;
pub const USAGE_CRITICAL: f64 = 90.0;
pub const USAGE_LIMIT: f64 = 100.0;

/// How the burn-up line and fill color a usage percent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Usage {
    /// Four stops (calm, high, critical, alarm) that blend between the
    /// thresholds.
    Smooth([Hsv; 4]),
    /// Four inks that change at each threshold, for the 16 color themes.
    Steps([Ink; 4]),
}

impl Usage {
    pub fn at(self, pct: f64) -> Ink {
        match self {
            Usage::Smooth(stops) => {
                let (from, to, t) = if pct < USAGE_RISING {
                    return Ink::Rgb(stops[0].rgb());
                } else if pct < USAGE_HIGH {
                    (0, 1, (pct - USAGE_RISING) / (USAGE_HIGH - USAGE_RISING))
                } else if pct < USAGE_CRITICAL {
                    (1, 2, (pct - USAGE_HIGH) / (USAGE_CRITICAL - USAGE_HIGH))
                } else if pct < USAGE_LIMIT {
                    (
                        2,
                        3,
                        (pct - USAGE_CRITICAL) / (USAGE_LIMIT - USAGE_CRITICAL),
                    )
                } else {
                    return Ink::Rgb(stops[3].rgb());
                };
                Ink::Rgb(stops[from].mix(stops[to], t))
            }
            Usage::Steps(inks) => {
                let step = if pct < USAGE_RISING {
                    0
                } else if pct < USAGE_HIGH {
                    1
                } else if pct < USAGE_CRITICAL {
                    2
                } else {
                    3
                };
                inks[step]
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Theme {
    #[default]
    Standard,
    /// The default palette with a usage color that blends. Opt-in.
    Spectrum,
    /// Colors that stay apart with common color vision differences. Opt-in.
    Safe,
    Dark,
    Light,
    Mono,
}

/// How many colors the terminal can show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ColorDepth {
    #[default]
    True,
    Ansi256,
    Ansi16,
}

impl ColorDepth {
    /// From `COLORTERM` and `TERM`: true color when `COLORTERM` says so, 256
    /// colors when `TERM` names them, else the 16 basic ones.
    pub fn detect(colorterm: Option<&str>, term: Option<&str>) -> ColorDepth {
        if matches!(colorterm, Some("truecolor" | "24bit")) {
            ColorDepth::True
        } else if term.is_some_and(|t| t.contains("256color")) {
            ColorDepth::Ansi256
        } else {
            ColorDepth::Ansi16
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

/// A color role value: the terminal's own color, a named 16 color, or an RGB
/// value that is reduced to the terminal's depth when drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ink {
    Default,
    Named(Color),
    Rgb(Rgb),
}

/// Every color the view uses, by role.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub depth: ColorDepth,
    pub mono: bool,
    pub bg: Ink,
    /// The ground of a window over the screen, a step above `bg`.
    pub surface: Ink,
    pub fg: Ink,
    pub title: Ink,
    /// The accent: the focused panel, the keys and the plain chart bars.
    pub hi: Ink,
    /// Text on a ground of `hi`.
    pub on_hi: Ink,
    pub sel_bg: Ink,
    pub sel_fg: Ink,
    /// Secondary text: notes, axis labels, table heads.
    pub inactive: Ink,
    /// The outline of a panel without the focus.
    pub border: Ink,
    /// The unfilled part of a meter and the grid lines of a chart.
    pub track: Ink,
    pub live: Ink,
    pub warn: Ink,
    pub error: Ink,
    /// The burn-up line and fill by percent of the limit.
    pub usage: Usage,
    /// One color per series, for what is told apart by name (a model).
    pub series: [Ink; SERIES],
}

/// How far the screen behind a window fades into the ground, from 0 to 1.
const FADE: f64 = 0.7;

/// How many series colors a palette has. More series share them.
pub const SERIES: usize = 8;

#[cfg(test)]
const fn gray(v: u8) -> Rgb {
    Rgb(v, v, v)
}

const fn hex(rgb: u32) -> Rgb {
    Rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

/// Okabe and Ito (2008) sky blue and orange, for the `safe` theme.
const SKY: Rgb = hex(0x56b4e9);
const ORANGE: Rgb = hex(0xe69f00);

/// The colors of the default theme that more than one role wears.
const TEXT: Rgb = hex(0xd5d9e0);
const ACCENT: Rgb = hex(0x5cc8ff);
const GREEN: Rgb = hex(0x4fd18b);
const YELLOW: Rgb = hex(0xd8dc5a);
const AMBER: Rgb = hex(0xffb547);
const RED: Rgb = hex(0xff6b5e);

const fn ink(rgb: Rgb) -> Ink {
    Ink::Rgb(rgb)
}

impl Theme {
    /// Every theme, in the order `next` visits them.
    pub const ALL: [Theme; 6] = [
        Theme::Standard,
        Theme::Spectrum,
        Theme::Safe,
        Theme::Dark,
        Theme::Light,
        Theme::Mono,
    ];

    pub fn next(self) -> Theme {
        match self {
            Theme::Standard => Theme::Spectrum,
            Theme::Spectrum => Theme::Safe,
            Theme::Safe => Theme::Dark,
            Theme::Dark => Theme::Light,
            Theme::Light => Theme::Mono,
            Theme::Mono => Theme::Standard,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Theme::Standard => "default",
            Theme::Spectrum => "spectrum",
            Theme::Safe => "safe",
            Theme::Dark => "dark",
            Theme::Light => "light",
            Theme::Mono => "mono",
        }
    }

    pub fn parse(name: &str) -> Option<Theme> {
        Theme::ALL.into_iter().find(|t| t.name() == name)
    }

    pub fn palette(self, depth: ColorDepth) -> Palette {
        match self {
            // Too few colors for the quiet ones here: the grays would reduce to
            // black and the greens and reds to gray.
            Theme::Standard if depth == ColorDepth::Ansi16 => Theme::Dark.palette(depth),
            Theme::Standard => Palette {
                depth,
                mono: false,
                bg: ink(hex(0x101216)),
                surface: ink(hex(0x1a1e26)),
                fg: ink(TEXT),
                title: ink(TEXT),
                hi: ink(ACCENT),
                on_hi: ink(hex(0x101216)),
                sel_bg: ink(hex(0x232936)),
                sel_fg: ink(TEXT),
                inactive: ink(hex(0x808896)),
                border: ink(hex(0x363c47)),
                track: ink(hex(0x2a303b)),
                live: ink(GREEN),
                warn: ink(AMBER),
                error: ink(RED),
                usage: Usage::Steps([ink(GREEN), ink(YELLOW), ink(AMBER), ink(RED)]),
                series: [
                    ink(ACCENT),
                    ink(hex(0xf58fb7)),
                    ink(AMBER),
                    ink(GREEN),
                    ink(hex(0xc3a6ff)),
                    ink(hex(0x3f7fd0)),
                    ink(hex(0xb5792c)),
                    ink(hex(0xa9b0bb)),
                ],
            },
            // The default palette with the full hue wheel for severity: green,
            // yellow, orange, then red. Each stop is bright enough for black.
            Theme::Spectrum => Palette {
                live: ink(Hsv::new(130, 85, 75).rgb()),
                warn: ink(Hsv::new(30, 90, 95).rgb()),
                error: ink(Hsv::new(0, 65, 100).rgb()),
                usage: Usage::Smooth([
                    Hsv::new(130, 85, 75),
                    Hsv::new(55, 85, 95),
                    Hsv::new(30, 90, 95),
                    Hsv::new(0, 65, 100),
                ]),
                ..Theme::Standard.palette(depth)
            },
            Theme::Safe => Palette {
                // Dark enough for the vermillion below to read on it.
                surface: ink(hex(0x15181f)),
                hi: ink(SKY),
                live: ink(hex(0x009e73)),
                warn: ink(ORANGE),
                error: ink(hex(0xd55e00)),
                // Okabe and Ito bluish green, yellow, orange and vermillion
                // as HSV stops, so the blend stays on safe hues.
                usage: Usage::Smooth([
                    Hsv::new(164, 100, 62),
                    Hsv::new(56, 72, 94),
                    Hsv::new(41, 100, 90),
                    Hsv::new(26, 100, 84),
                ]),
                series: [
                    ink(SKY),
                    ink(ORANGE),
                    ink(hex(0xcc79a7)),
                    ink(hex(0x009e73)),
                    ink(hex(0xf0e442)),
                    ink(hex(0x1b6fb5)),
                    ink(hex(0xd55e00)),
                    ink(hex(0xbbbbbb)),
                ],
                ..Theme::Standard.palette(depth)
            },
            Theme::Dark => Palette {
                depth,
                mono: false,
                bg: Ink::Default,
                surface: Ink::Default,
                fg: Ink::Default,
                title: Ink::Default,
                hi: Ink::Named(Color::Cyan),
                on_hi: Ink::Named(Color::Black),
                sel_bg: Ink::Named(Color::Blue),
                sel_fg: Ink::Named(Color::White),
                inactive: Ink::Named(Color::DarkGray),
                border: Ink::Named(Color::DarkGray),
                track: Ink::Named(Color::DarkGray),
                live: Ink::Named(Color::Green),
                warn: Ink::Named(Color::Yellow),
                error: Ink::Named(Color::Red),
                usage: Usage::Steps([
                    Ink::Named(Color::Green),
                    Ink::Named(Color::Yellow),
                    Ink::Named(Color::LightRed),
                    Ink::Named(Color::Red),
                ]),
                series: [
                    Ink::Named(Color::Cyan),
                    Ink::Named(Color::Yellow),
                    Ink::Named(Color::Magenta),
                    Ink::Named(Color::Green),
                    Ink::Named(Color::LightRed),
                    Ink::Named(Color::LightBlue),
                    Ink::Named(Color::LightMagenta),
                    Ink::Named(Color::LightGreen),
                ],
            },
            // Bright colors vanish on a white ground, so use the dark ones.
            Theme::Light => Palette {
                hi: Ink::Named(Color::Blue),
                on_hi: Ink::Named(Color::White),
                // Pale, so the blue of a model still shows on the row.
                sel_bg: ink(hex(0xd6e4fa)),
                sel_fg: Ink::Named(Color::Black),
                inactive: Ink::Named(Color::Gray),
                border: Ink::Named(Color::Gray),
                track: Ink::Named(Color::Gray),
                warn: ink(Rgb(160, 100, 0)),
                usage: Usage::Steps([
                    Ink::Named(Color::Green),
                    ink(Rgb(160, 100, 0)),
                    Ink::Named(Color::Magenta),
                    Ink::Named(Color::Red),
                ]),
                series: [
                    Ink::Named(Color::Blue),
                    ink(Rgb(160, 100, 0)),
                    Ink::Named(Color::Magenta),
                    Ink::Named(Color::Green),
                    Ink::Named(Color::Red),
                    Ink::Named(Color::Cyan),
                    Ink::Named(Color::DarkGray),
                    ink(Rgb(120, 120, 0)),
                ],
                ..Theme::Dark.palette(depth)
            },
            Theme::Mono => Palette {
                mono: true,
                hi: Ink::Default,
                on_hi: Ink::Default,
                sel_bg: Ink::Default,
                sel_fg: Ink::Default,
                inactive: Ink::Default,
                border: Ink::Default,
                track: Ink::Default,
                live: Ink::Default,
                warn: Ink::Default,
                error: Ink::Default,
                usage: Usage::Steps([Ink::Default; 4]),
                series: [Ink::Default; SERIES],
                ..Theme::Dark.palette(depth)
            },
        }
    }
}

/// The 16 basic colors with the values xterm shows, for the nearest match.
const BASIC: [(Color, Rgb); 16] = [
    (Color::Black, Rgb(0, 0, 0)),
    (Color::Red, Rgb(205, 0, 0)),
    (Color::Green, Rgb(0, 205, 0)),
    (Color::Yellow, Rgb(205, 205, 0)),
    (Color::Blue, Rgb(0, 0, 238)),
    (Color::Magenta, Rgb(205, 0, 205)),
    (Color::Cyan, Rgb(0, 205, 205)),
    (Color::Gray, Rgb(229, 229, 229)),
    (Color::DarkGray, Rgb(127, 127, 127)),
    (Color::LightRed, Rgb(255, 0, 0)),
    (Color::LightGreen, Rgb(0, 255, 0)),
    (Color::LightYellow, Rgb(255, 255, 0)),
    (Color::LightBlue, Rgb(92, 92, 255)),
    (Color::LightMagenta, Rgb(255, 0, 255)),
    (Color::LightCyan, Rgb(0, 255, 255)),
    (Color::White, Rgb(255, 255, 255)),
];

fn distance(a: Rgb, b: Rgb) -> i32 {
    let d = |x: u8, y: u8| (i32::from(x) - i32::from(y)).pow(2);
    d(a.0, b.0) + d(a.1, b.1) + d(a.2, b.2)
}

/// The nearest of the 6 levels of the 256 color cube.
fn cube_level(v: u8) -> u8 {
    const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    (0..6u8)
        .min_by_key(|i| (i32::from(LEVELS[usize::from(*i)]) - i32::from(v)).abs())
        .unwrap_or(0)
}

impl Rgb {
    /// This color at the given depth. 256 colors use the cube or, for a gray,
    /// the 24 step gray ramp, whichever is nearer.
    pub fn at(self, depth: ColorDepth) -> Color {
        match depth {
            ColorDepth::True => Color::Rgb(self.0, self.1, self.2),
            ColorDepth::Ansi256 => {
                let levels = [0, 95, 135, 175, 215, 255];
                let (r, g, b) = (cube_level(self.0), cube_level(self.1), cube_level(self.2));
                let cube = Rgb(
                    levels[usize::from(r)],
                    levels[usize::from(g)],
                    levels[usize::from(b)],
                );
                let avg = ((u16::from(self.0) + u16::from(self.1) + u16::from(self.2)) / 3) as u8;
                let step = (i32::from(avg) - 8 + 5) / 10;
                let step = step.clamp(0, 23) as u8;
                let ramp_v = 8 + 10 * step;
                let ramp = Rgb(ramp_v, ramp_v, ramp_v);
                if distance(self, ramp) < distance(self, cube) {
                    Color::Indexed(232 + step)
                } else {
                    Color::Indexed(16 + 36 * r + 6 * g + b)
                }
            }
            ColorDepth::Ansi16 => BASIC
                .iter()
                .min_by_key(|(_, c)| distance(self, *c))
                .map_or(Color::Reset, |(color, _)| *color),
        }
    }
}

impl Palette {
    /// `color` faded most of the way into the ground, for what lies behind a
    /// window. A color the terminal picks itself has no value to blend, so it
    /// becomes the secondary color.
    pub fn behind(&self, color: Color) -> Color {
        match (color, self.color(self.bg)) {
            (Color::Rgb(r, g, b), Color::Rgb(br, bg, bb)) => {
                let mix = |from: u8, to: u8| {
                    (f64::from(from) + (f64::from(to) - f64::from(from)) * FADE).round() as u8
                };
                Color::Rgb(mix(r, br), mix(g, bg), mix(b, bb))
            }
            _ => self.color(self.inactive),
        }
    }

    pub fn color(&self, ink: Ink) -> Color {
        match ink {
            Ink::Default => Color::Reset,
            Ink::Named(c) => c,
            Ink::Rgb(rgb) => rgb.at(self.depth),
        }
    }

    /// The usage ink at `pct` percent of the limit.
    pub fn usage_ink(&self, pct: f64) -> Ink {
        self.usage.at(pct)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_visits_every_theme_and_wraps() {
        let mut t = Theme::Standard;
        let mut seen = vec![t];
        for _ in 0..Theme::ALL.len() {
            t = t.next();
            seen.push(t);
        }
        assert_eq!(
            seen,
            [
                Theme::Standard,
                Theme::Spectrum,
                Theme::Safe,
                Theme::Dark,
                Theme::Light,
                Theme::Mono,
                Theme::Standard
            ]
        );
    }

    #[test]
    fn the_default_theme_is_the_default_and_names_round_trip() {
        assert_eq!(Theme::default(), Theme::Standard);
        for t in Theme::ALL {
            assert_eq!(Theme::parse(t.name()), Some(t));
        }
        assert_eq!(Theme::parse("solarized"), None);
    }

    #[test]
    fn the_default_theme_uses_its_documented_values() {
        let p = Theme::Standard.palette(ColorDepth::True);
        for (name, ink, value) in [
            ("bg", p.bg, 0x101216),
            ("surface", p.surface, 0x1a1e26),
            ("fg", p.fg, 0xd5d9e0),
            ("title", p.title, 0xd5d9e0),
            ("hi", p.hi, 0x5cc8ff),
            ("sel_bg", p.sel_bg, 0x232936),
            ("inactive", p.inactive, 0x808896),
            ("border", p.border, 0x363c47),
            ("track", p.track, 0x2a303b),
            ("live", p.live, 0x4fd18b),
            ("warn", p.warn, 0xffb547),
            ("error", p.error, 0xff6b5e),
        ] {
            assert_eq!(ink, Ink::Rgb(hex(value)), "{name}");
        }
    }

    #[test]
    fn the_screen_behind_a_window_fades_toward_the_ground() {
        let p = Theme::Standard.palette(ColorDepth::True);
        let ground = p.color(p.bg);

        assert_eq!(p.behind(ground), ground);
        assert_eq!(
            p.behind(Color::Rgb(0xd5, 0xd9, 0xe0)),
            Color::Rgb(75, 78, 83)
        );
        // Colors the terminal picks have no value to blend.
        let dark = Theme::Dark.palette(ColorDepth::True);
        assert_eq!(dark.behind(Color::Green), Color::DarkGray);
    }

    #[test]
    fn a_line_and_the_selection_still_show_in_16_colors() {
        let p = Theme::Standard.palette(ColorDepth::Ansi16);
        for ink in [p.border, p.track, p.sel_bg] {
            assert_ne!(p.color(ink), Color::Black, "{ink:?}");
        }
    }

    #[test]
    fn depth_comes_from_colorterm_then_term() {
        use ColorDepth::*;
        assert_eq!(ColorDepth::detect(Some("truecolor"), Some("xterm")), True);
        assert_eq!(ColorDepth::detect(Some("24bit"), None), True);
        assert_eq!(ColorDepth::detect(None, Some("xterm-256color")), Ansi256);
        assert_eq!(ColorDepth::detect(None, Some("linux")), Ansi16);
        assert_eq!(ColorDepth::detect(None, None), Ansi16);
    }

    #[test]
    fn colors_reduce_to_the_256_and_16_color_sets() {
        // A gray lands on the gray ramp, a hue on the cube, red on basic red.
        assert_eq!(gray(0xcc).at(ColorDepth::Ansi256), Color::Indexed(252));
        assert_eq!(Rgb(255, 0, 0).at(ColorDepth::Ansi256), Color::Indexed(196));
        assert_eq!(Rgb(0, 0, 0).at(ColorDepth::Ansi256), Color::Indexed(16));
        assert_eq!(Rgb(0xdc, 0x4c, 0x4c).at(ColorDepth::Ansi16), Color::Red);
        assert_eq!(gray(0x30).at(ColorDepth::Ansi16), Color::Black);
        assert_eq!(gray(0xee).at(ColorDepth::Ansi16), Color::Gray);
    }

    #[test]
    fn hsv_converts_at_the_edges() {
        assert_eq!(hsv_to_rgb(0.0, 1.0, 1.0), Rgb(255, 0, 0));
        assert_eq!(hsv_to_rgb(360.0, 1.0, 1.0), Rgb(255, 0, 0));
        assert_eq!(hsv_to_rgb(120.0, 1.0, 1.0), Rgb(0, 255, 0));
        assert_eq!(hsv_to_rgb(240.0, 1.0, 1.0), Rgb(0, 0, 255));
        assert_eq!(hsv_to_rgb(200.0, 0.0, 0.5), Rgb(128, 128, 128));
        assert_eq!(hsv_to_rgb(200.0, 1.0, 0.0), Rgb(0, 0, 0));
        assert_eq!(hsv_to_rgb(60.0, 1.0, 1.0), Rgb(255, 255, 0));
        assert_eq!(hsv_to_rgb(-60.0, 1.0, 1.0), hsv_to_rgb(300.0, 1.0, 1.0));
    }

    fn usage_rgb(p: &Palette, pct: f64) -> Rgb {
        match p.usage_ink(pct) {
            Ink::Rgb(c) => c,
            other => panic!("expected RGB, got {other:?}"),
        }
    }

    #[test]
    fn the_usage_gradient_has_no_jump_at_a_threshold() {
        let p = Theme::Spectrum.palette(ColorDepth::True);
        for edge in [USAGE_HIGH, USAGE_CRITICAL, USAGE_LIMIT] {
            let (a, b) = (usage_rgb(&p, edge - 0.1), usage_rgb(&p, edge));
            let d = |x: u8, y: u8| i32::from(x).abs_diff(i32::from(y));
            assert!(d(a.0, b.0) + d(a.1, b.1) + d(a.2, b.2) < 12, "{edge}");
        }
    }

    #[test]
    fn the_stepped_usage_inks_change_at_each_threshold() {
        for theme in [Theme::Standard, Theme::Dark, Theme::Light] {
            let p = theme.palette(ColorDepth::True);
            let at = |pct| p.usage_ink(pct);
            assert_eq!(at(49.0), at(0.0));
            assert_ne!(at(50.0), at(49.0));
            assert_eq!(at(69.0), at(50.0));
            assert_ne!(at(70.0), at(69.0));
            assert_eq!(at(89.0), at(70.0));
            assert_ne!(at(90.0), at(89.0));
            assert_eq!(at(100.0), at(90.0));
            assert_eq!(at(250.0), at(100.0));
        }
        let mono = Theme::Mono.palette(ColorDepth::True);
        assert_eq!(mono.color(mono.usage_ink(95.0)), Color::Reset);
    }

    #[test]
    fn usage_colors_reduce_to_the_256_and_16_color_sets() {
        for depth in [ColorDepth::Ansi256, ColorDepth::Ansi16] {
            let p = Theme::Standard.palette(depth);
            let calm = p.color(p.usage_ink(10.0));
            let alarm = p.color(p.usage_ink(110.0));
            assert_ne!(calm, alarm);
            assert!(!matches!(calm, Color::Rgb(..)));
        }
    }

    #[test]
    fn the_spectrum_theme_is_opt_in_and_a_full_cycle_returns_to_the_default() {
        assert_ne!(Theme::default(), Theme::Spectrum);
        assert_eq!(Theme::parse("spectrum"), Some(Theme::Spectrum));
        let mut t = Theme::Spectrum;
        for _ in 0..Theme::ALL.len() {
            t = t.next();
        }
        assert_eq!(t, Theme::Spectrum);
        assert_eq!(Theme::Mono.next(), Theme::Standard);
    }

    #[test]
    fn the_spectrum_gradient_holds_then_moves_through_each_threshold() {
        let p = Theme::Spectrum.palette(ColorDepth::True);
        let Usage::Smooth(stops) = p.usage else {
            panic!("the spectrum theme blends");
        };
        let at = |pct| usage_rgb(&p, pct);
        assert_eq!(at(49.0), stops[0].rgb());
        assert_eq!(at(50.0), stops[0].rgb());
        assert_ne!(at(69.0), stops[1].rgb());
        assert_eq!(at(70.0), stops[1].rgb());
        assert_ne!(at(89.0), stops[2].rgb());
        assert_eq!(at(90.0), stops[2].rgb());
        assert_eq!(at(100.0), stops[3].rgb());
        assert_eq!(at(101.0), stops[3].rgb());
        assert_eq!(at(400.0), stops[3].rgb());
    }

    #[test]
    fn the_spectrum_runs_from_green_to_red() {
        let p = Theme::Spectrum.palette(ColorDepth::True);
        let calm = usage_rgb(&p, 0.0);
        let alarm = usage_rgb(&p, 100.0);
        assert!(calm.1 > calm.0, "calm is green: {calm:?}");
        assert!(alarm.0 > alarm.1, "alarm is red: {alarm:?}");
    }

    #[test]
    fn the_spectrum_stays_readable_on_its_ground_and_in_reduced_depths() {
        use crate::tui::a11y::{contrast, rgb_of, NON_TEXT_CONTRAST};
        let p = Theme::Spectrum.palette(ColorDepth::True);
        for pct in [0.0, 50.0, 60.0, 70.0, 80.0, 90.0, 95.0, 100.0] {
            let ratio = contrast(usage_rgb(&p, pct), rgb_of(p.bg));
            assert!(ratio >= NON_TEXT_CONTRAST, "{pct}% is {ratio:.2}");
        }
        for depth in [ColorDepth::Ansi256, ColorDepth::Ansi16] {
            let p = Theme::Spectrum.palette(depth);
            let calm = p.color(p.usage_ink(0.0));
            let alarm = p.color(p.usage_ink(100.0));
            assert_ne!(calm, alarm);
            assert!(!matches!(calm, Color::Rgb(..)));
        }
    }

    #[test]
    fn the_safe_theme_keeps_its_safe_usage_hues() {
        let p = Theme::Safe.palette(ColorDepth::True);
        // The HSV stop (26, 100, 84) rounds to one step off the vermillion hex.
        assert_eq!(usage_rgb(&p, 100.0), Rgb(214, 93, 0));
        assert_eq!(p.error, ink(hex(0xd55e00)));
    }

    #[test]
    fn no_series_color_disappears_on_the_selected_row() {
        for theme in Theme::ALL.into_iter().filter(|t| *t != Theme::Mono) {
            for depth in [ColorDepth::True, ColorDepth::Ansi256, ColorDepth::Ansi16] {
                let p = theme.palette(depth);
                for ink in p.series {
                    assert_ne!(p.color(ink), p.color(p.sel_bg), "{theme:?} {depth:?}");
                }
            }
        }
    }

    #[test]
    fn mono_sets_no_color() {
        let p = Theme::Mono.palette(ColorDepth::True);
        assert!(p.mono);
        for i in [p.fg, p.hi, p.border, p.live, p.warn, p.error, p.bg] {
            assert_eq!(p.color(i), Color::Reset);
        }
    }

    /// Contrast and color-blind checks. The method is WCAG 2.x contrast from
    /// sRGB relative luminance, and the Machado et al. (2009) simulation at
    /// full severity in linear RGB, compared with CIE76 delta E in CIELAB.
    mod accessibility {
        use super::*;
        use crate::tui::a11y::{confusable, contrast, rgb_of, NON_TEXT_CONTRAST, TEXT_CONTRAST};

        /// The themes that set every color themselves, on their own ground.
        fn full_color() -> [(&'static str, Palette); 3] {
            [Theme::Standard, Theme::Spectrum, Theme::Safe]
                .map(|t| (t.name(), t.palette(ColorDepth::True)))
        }

        fn safe() -> Palette {
            Theme::Safe.palette(ColorDepth::True)
        }

        #[test]
        fn text_roles_meet_the_text_contrast_on_the_screen_and_on_a_window() {
            for (theme, p) in full_color() {
                for ground in [p.bg, p.surface] {
                    for (name, ink) in [
                        ("fg", p.fg),
                        ("title", p.title),
                        ("inactive", p.inactive),
                        ("hi", p.hi),
                        ("warn", p.warn),
                        ("error", p.error),
                        ("live", p.live),
                    ] {
                        let ratio = contrast(rgb_of(ink), rgb_of(ground));
                        assert!(
                            ratio >= TEXT_CONTRAST,
                            "{theme}: {name} on {ground:?} is {ratio:.2}"
                        );
                    }
                }
            }
        }

        #[test]
        fn the_selected_row_and_the_selected_tab_meet_the_text_contrast() {
            for (theme, p) in full_color() {
                for (text, ground) in [(p.sel_fg, p.sel_bg), (p.on_hi, p.hi)] {
                    let ratio = contrast(rgb_of(text), rgb_of(ground));
                    assert!(ratio >= TEXT_CONTRAST, "{theme}: {text:?} is {ratio:.2}");
                }
            }
        }

        #[test]
        fn every_series_meets_the_non_text_contrast() {
            for (theme, p) in full_color() {
                for ink in p.series {
                    let ratio = contrast(rgb_of(ink), rgb_of(p.bg));
                    assert!(ratio >= NON_TEXT_CONTRAST, "{theme}: {ink:?} is {ratio:.2}");
                }
            }
        }

        #[test]
        fn the_state_colors_stay_apart_under_each_color_vision_type() {
            let p = safe();
            let states = [rgb_of(p.warn), rgb_of(p.error), rgb_of(p.live)];
            assert_eq!(confusable(&states), None);
        }

        #[test]
        fn text_and_shape_roles_hold_up_after_reduction_to_256_colors() {
            let p = Theme::Standard.palette(ColorDepth::Ansi256);
            let back = |ink: Ink| match p.color(ink) {
                Color::Indexed(i) => indexed_rgb(i),
                other => panic!("expected an indexed color, got {other:?}"),
            };
            let bg = back(p.bg);
            for ink in [p.fg, p.inactive, p.hi, p.warn, p.error, p.live] {
                assert!(contrast(back(ink), bg) >= TEXT_CONTRAST, "{ink:?}");
            }
            for ink in p.series {
                assert!(contrast(back(ink), bg) >= NON_TEXT_CONTRAST, "{ink:?}");
            }
        }

        /// The xterm value of a 256 color index of 16 or more.
        fn indexed_rgb(i: u8) -> Rgb {
            if i >= 232 {
                return gray(8 + 10 * (i - 232));
            }
            let level = |n: u8| if n == 0 { 0 } else { 55 + 40 * n };
            let n = i - 16;
            Rgb(level(n / 36), level(n / 6 % 6), level(n % 6))
        }

        #[test]
        fn every_series_pair_stays_apart_under_each_color_vision_type() {
            let series = safe().series.map(rgb_of);
            assert_eq!(confusable(&series), None);
        }

        #[test]
        fn the_usage_stops_meet_the_contrast_and_stay_apart_under_color_vision_types() {
            let p = safe();
            let Usage::Smooth(stops) = p.usage else {
                panic!("the safe theme blends");
            };
            let rgbs: Vec<Rgb> = stops.iter().map(|s| s.rgb()).collect();
            for c in &rgbs {
                assert!(contrast(*c, rgb_of(p.bg)) >= NON_TEXT_CONTRAST, "{c:?}");
            }
            assert_eq!(confusable(&rgbs), None);
        }

        #[test]
        fn the_checker_flags_two_near_grays() {
            let grays = [gray(0x77), gray(0x7a)];
            assert!(confusable(&grays).is_some());
        }

        #[test]
        fn the_checker_rejects_a_low_contrast_gray() {
            assert!(contrast(gray(0x60), Rgb(0, 0, 0)) < TEXT_CONTRAST);
        }
    }
}
