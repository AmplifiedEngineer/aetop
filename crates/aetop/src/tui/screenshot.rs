// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The aetop pictures under `docs/images`, drawn from the real view with the
//! real theme, so their colors cannot drift. Each `Shot` names a picture,
//! its theme, its range and how to set up the app. The test renders every
//! shot with sample data and a fixed clock, and compares it with the
//! committed file. After an intended change, rewrite the file with
//! `UPDATE_SNAPSHOTS=1 cargo test -p aetop --lib tui::screenshot`
//! and review the diff.

use super::app::App;
use super::data::{Data, LimitsView};
use super::reader::Reader;
use super::sample;
use super::session_details::{Activity, Prompt, SessionDetails};
use super::theme::{ColorDepth, PaletteExt, Theme};
use super::view::render;
use crate::query::{live_view, Range, WeekStart};
use aekit::tui::ratatui::backend::TestBackend;
use aekit::tui::ratatui::buffer::Buffer;
use aekit::tui::ratatui::crossterm::event::KeyCode;
use aekit::tui::ratatui::layout::Rect;
use aekit::tui::ratatui::style::{Color, Modifier};
use aekit::tui::ratatui::Terminal;
use std::fmt::Write;
use std::path::PathBuf;

/// 2026-12-23 00:46 UTC, late enough in the month for a full chart.
const NOW: i64 = 1_797_986_760;
const COLS: u16 = 150;
const ROWS: u16 = 44;
/// The rows of the Sessions picture, with room for the insights and the prompts.
const TALL_ROWS: u16 = 56;
const CELL_W: f64 = 8.4;
const CELL_H: f64 = 18.0;
const MARGIN: f64 = 14.0;
const BASELINE: f64 = 13.7;
const FONT: &str = "SFMono-Regular,Menlo,Consolas,'DejaVu Sans Mono',monospace";

/// Page and default text colors, and which table gives the named terminal
/// colors their value.
///
/// The Standard theme paints its own page, so its ground comes from the
/// palette. The Dark and Light themes keep the terminal's own colors: a
/// default ground and the sixteen named ANSI colors. A picture has no
/// terminal, so it uses one fixed page and one fixed table per theme.
struct Ground {
    bg: String,
    fg: String,
    light: bool,
}

/// The sixteen named ANSI colors, as they look on a dark page.
const ANSI_DARK: [(Color, &str); 16] = [
    (Color::Black, "#000000"),
    (Color::Red, "#e5534b"),
    (Color::Green, "#57ab5a"),
    (Color::Yellow, "#daaa3f"),
    (Color::Blue, "#539bf5"),
    (Color::Magenta, "#b083f0"),
    (Color::Cyan, "#39c5cf"),
    (Color::Gray, "#adbac7"),
    (Color::DarkGray, "#768390"),
    (Color::LightRed, "#ff938a"),
    (Color::LightGreen, "#6bc46d"),
    (Color::LightYellow, "#eac55f"),
    (Color::LightBlue, "#6cb6ff"),
    (Color::LightMagenta, "#dcbdfb"),
    (Color::LightCyan, "#56d4dd"),
    (Color::White, "#ffffff"),
];

/// The same names as they look on a white page: darker, so they read.
const ANSI_LIGHT: [(Color, &str); 16] = [
    (Color::Black, "#1f2328"),
    (Color::Red, "#cf222e"),
    (Color::Green, "#116329"),
    (Color::Yellow, "#7d4e00"),
    (Color::Blue, "#0969da"),
    (Color::Magenta, "#8250df"),
    (Color::Cyan, "#1b7c83"),
    (Color::Gray, "#6e7781"),
    (Color::DarkGray, "#57606a"),
    (Color::LightRed, "#a40e26"),
    (Color::LightGreen, "#1a7f37"),
    (Color::LightYellow, "#9a6700"),
    (Color::LightBlue, "#0550ae"),
    (Color::LightMagenta, "#6639ba"),
    (Color::LightCyan, "#3192aa"),
    (Color::White, "#ffffff"),
];

impl Ground {
    fn new(theme: Theme) -> Ground {
        let pal = theme.palette(ColorDepth::True);
        let light = theme == Theme::Light;
        let (bg, fg) = if light {
            ("#ffffff", "#1f2328")
        } else {
            ("#1e1e1e", "#d4d4d4")
        };
        let mut ground = Ground {
            bg: bg.to_string(),
            fg: fg.to_string(),
            light,
        };
        ground.bg = ground.hex(pal.color(pal.bg), bg);
        ground.fg = ground.hex(pal.color(pal.fg), fg);
        ground
    }

    /// A color as `#rrggbb`. A color the table does not know, such as the
    /// terminal default, takes `fallback`.
    fn hex(&self, color: Color, fallback: &str) -> String {
        match color {
            Color::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
            named => {
                let table = if self.light { &ANSI_LIGHT } else { &ANSI_DARK };
                table
                    .iter()
                    .find(|(c, _)| *c == named)
                    .map_or(fallback, |(_, hex)| hex)
                    .to_string()
            }
        }
    }
}

/// One run of same-styled text on a row: first cell, cell count, fill, text, bold.
type Run = Option<(u16, u16, String, String, bool)>;

/// One picture: the file path under `docs/images`, the theme and range to
/// draw, the text for screen readers, and a step that sets the public `App`
/// fields to reach the view.
struct Shot {
    file: String,
    label: String,
    theme: Theme,
    range: Range,
    setup: fn(&mut App),
    /// Whether the conversation window is open over it.
    reading: bool,
    rows: u16,
}

/// The views of the aetop page, each drawn in both themes. The stem is the
/// start of the file name under `docs/images/aetop/`.
struct View {
    stem: &'static str,
    label: &'static str,
    setup: fn(&mut App),
    /// Whether the conversation window is open over it.
    reading: bool,
    rows: u16,
}

/// The default layout has three tabs; `App::new` starts with the one tab
/// layout, so a tab shot sets the layout first.
fn tabs(app: &mut App, tab: usize) {
    app.layout = super::layout::Layout::default();
    app.go_tab(tab as isize);
}

fn charts(app: &mut App) {
    tabs(app, 0);
}

/// The default layout with a tab of the user's own, which is selected.
fn own_tab(app: &mut App, tab: &str) {
    let text = format!("{};{tab}", super::layout::Layout::default().to_text());
    app.layout = super::layout::Layout::parse(&text).unwrap();
    app.go_tab(app.layout.tabs.len() as isize - 1);
}

fn breakdown(app: &mut App) {
    tabs(app, 1);
}

fn sample_insights() -> crate::insights::Insights {
    let tip = |title: &str, text: &str, usd, saves| crate::insights::Tip {
        title: title.into(),
        text: text.into(),
        usd,
        saves,
    };
    crate::insights::Insights {
        at: NOW - 12 * 60,
        by: "Haiku".into(),
        tips: vec![
            tip(
                "Start a new session after a long break",
                "The agent wrote its context to the cache again after a long pause. Run /clear when you return.",
                0.16,
                true,
            ),
            tip(
                "Say what is slow",
                "\"The test is slow\" named no file and no target. Give the test and the time you want.",
                2.58,
                false,
            ),
        ],
    }
}

fn sessions(app: &mut App) {
    tabs(app, 2);
    // The live session has one model, the one before it has three.
    app.selected[super::sort::Panel::SessionList.index()] = 1;
    let Some(id) = app.selected_session() else {
        return;
    };
    let mut events = sample::events(NOW);
    events.retain(|e| e.session_id == id);
    let named = |calls: &[(&str, u64)]| calls.iter().map(|(n, c)| (n.to_string(), *c)).collect();
    let (messages, compactions) = sample::session_messages(&events);
    let details = SessionDetails::of(&messages).map(|mut d| {
        d.agents = named(&[("Explore", 6), ("reviewer", 2)]);
        d.skills = named(&[("commit", 3), ("plan", 1)]);
        d.insights = Some(sample_insights());
        d
    });
    app.session = details.map(|d| (id.clone(), Ok(d)));
    let texts = [
        "Why does the nightly import fail?",
        "Write to a temporary name, then rename it. Add a test.",
        "The test is slow. Can it use a smaller file?",
        "Review the change before I merge it.",
        "Commit it and open a pull request.",
    ];
    let step = messages.len() / texts.len();
    let prompts = messages.iter().step_by(step).zip(texts);
    let activity = Activity {
        prompts: prompts
            .map(|(e, text)| Prompt {
                at: e.timestamp,
                text: text.into(),
            })
            .collect(),
        tools: named(&[("Bash", 48), ("Edit", 31), ("Read", 27), ("Grep", 9)]),
        failed: Some(4),
        compactions,
        context: Vec::new(),
    };
    app.session_activity = Some((id, Ok(activity)));
}

fn insights(app: &mut App) {
    own_tab(
        app,
        "Insights=insights.savings,insights.prompts:2|insights.tools,insights.sessions:2",
    );
    app.show_overview(Ok(sample::overview(NOW)));
}

fn help(app: &mut App) {
    charts(app);
    app.help = Some(0);
}

fn layout_editor(app: &mut App) {
    own_tab(app, "Costs=spend:2,hourly|models,tokens:2|");
    app.editor = Some(super::editor::Editor::new(&app.layout, app.tab));
}

fn add_panel(app: &mut App) {
    own_tab(app, "History=sessions,spend.daily|");
    let mut editor = super::editor::Editor::new(&app.layout, app.tab);
    for key in ['a', 'j', 'j'] {
        editor.key(KeyCode::Char(key));
    }
    app.layout = editor.layout.clone();
    app.editor = Some(editor);
}

fn budget(app: &mut App) {
    charts(app);
    app.budget_popup = Some(super::budget_popup::BudgetPopup::default());
}

fn details(app: &mut App) {
    charts(app);
    app.details = true;
}

const VIEWS: &[View] = &[
    View {
        stem: "details",
        label: "AE Agent Budget Dashboard details window: this month against last month, and every limit with its figures",
        setup: details,
        reading: false,
        rows: ROWS,
    },
    View {
        stem: "charts",
        label: "AE Agent Budget Dashboard Charts tab: burn-up, models, spend per hour, spend per day by model and tokens per day",
        setup: charts,
        reading: false,
        rows: ROWS,
    },
    View {
        stem: "breakdown",
        label: "AE Agent Budget Dashboard Breakdown tab: health, models, live sessions, tools, skills, agents and projects",
        setup: breakdown,
        reading: false,
        rows: ROWS,
    },
    View {
        stem: "sessions",
        label: "AE Agent Budget Dashboard Sessions tab: the active sessions, then the earlier ones, beside the figures and the prompts of the selected one",
        setup: sessions,
        reading: false,
        rows: TALL_ROWS,
    },
    View {
        stem: "insights",
        label: "AE Agent Budget Dashboard with an Insights tab added: what could be saved, the costliest prompts, the failed tool calls and the costliest sessions",
        setup: insights,
        reading: false,
        rows: ROWS,
    },
    View {
        stem: "help",
        label: "AE Agent Budget Dashboard help window listing every key",
        setup: help,
        reading: false,
        rows: ROWS,
    },
    View {
        stem: "layout-editor",
        label: "AE Agent Budget Dashboard layout editor on a custom Costs tab with a wide daily spending chart selected beside hourly spending",
        setup: layout_editor,
        reading: false,
        rows: ROWS,
    },
    View {
        stem: "budget",
        label: "AE Agent Budget Dashboard budget window over the Charts tab, asking for a monthly budget",
        setup: budget,
        reading: false,
        rows: ROWS,
    },
    View {
        stem: "conversation",
        label: "AE Agent Budget Dashboard conversation window: the prompts, the replies and the tool calls of one session",
        setup: sessions,
        reading: true,
        rows: ROWS,
    },
    View {
        stem: "add-panel",
        label: "AE Agent Budget Dashboard layout editor adding a panel, which shows on the tab with its figures before it is kept",
        setup: add_panel,
        reading: false,
        rows: ROWS,
    },
];

/// The shots in `docs/images/aetop/`, in two themes, plus the older monthly
/// picture on the default theme that the old guide and outside links use.
fn shots() -> Vec<Shot> {
    let mut all = vec![Shot {
        file: "aetop-month.svg".to_string(),
        label: "AE Agent Budget Dashboard monthly charts view with sample data".to_string(),
        theme: Theme::Standard,
        range: Range::CurrentMonth,
        setup: charts,
        reading: false,
        rows: ROWS,
    }];
    for view in VIEWS {
        for (ground, theme) in [("dark", Theme::Standard), ("light", Theme::Light)] {
            all.push(Shot {
                file: format!("aetop/{}-{ground}.svg", view.stem),
                label: format!("{}, sample data, {ground} theme", view.label),
                theme,
                range: Range::CurrentMonth,
                setup: view.setup,
                reading: view.reading,
                rows: view.rows,
            });
        }
    }
    all
}

/// The sample data comes only from `sample` and the fixed clock `NOW`, in
/// UTC. It reads no environment, user name or store.
fn buffer(shot: &Shot) -> (Buffer, Ground) {
    crate::tz::set(crate::tz::Zone::Utc);
    let events = sample::events(NOW);
    let live = live_view(&events, &events, &events, NOW);
    let mut app = App::new(shot.range);
    app.theme = shot.theme;
    // The default is off, which also draws the burn-up solid instead of dotted.
    app.icon = super::icon::Icon::Wide;
    let mut data = Data::build(&events, live, NOW, shot.range, "");
    data.limits = LimitsView::build(
        &sample::sources(NOW),
        &events,
        NOW,
        WeekStart::Monday,
        shot.range,
    );
    sample::add_telemetry(&mut data);
    app.data = Some(data);
    (shot.setup)(&mut app);
    let mut terminal = Terminal::new(TestBackend::new(COLS, shot.rows)).unwrap();
    let screen = Rect::new(0, 0, COLS, shot.rows);
    let reader = Reader::showing("7c1e40b2", sample::conversation(NOW), screen);
    terminal
        .draw(|f| {
            render(f, &app);
            if shot.reading {
                reader.render(f, &app.theme.palette(app.depth));
            }
        })
        .unwrap();
    let ground = Ground::new(shot.theme);
    (terminal.backend().buffer().clone(), ground)
}

/// A block glyph as the part of its cell it fills: left, top, width, height
/// in eighths of the cell.
fn block(symbol: &str) -> Option<(u8, u8, u8, u8)> {
    let c = symbol.chars().next()?;
    match c {
        '█' => Some((0, 0, 8, 8)),
        '▀' => Some((0, 0, 8, 4)),
        '▌' => Some((0, 0, 4, 8)),
        '▐' => Some((4, 0, 4, 8)),
        // U+2581 is one eighth tall, U+2587 seven.
        '▁'..='▇' => {
            let eighths = (c as u32 - 0x2580) as u8;
            Some((0, 8 - eighths, 8, eighths))
        }
        _ => None,
    }
}

/// A wide glyph such as an emoji takes two cells.
fn symbol_cells(symbol: &str) -> u16 {
    if symbol.chars().any(|c| c as u32 >= 0x1F000) {
        2
    } else {
        1
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn flush(run: &mut Run, top: f64, out: &mut String) {
    if let Some((x, cells, fill, body, bold)) = run.take() {
        let weight = if bold { " font-weight=\"700\"" } else { "" };
        let _ = write!(
            out,
            "<text x=\"{:.1}\" y=\"{:.1}\" fill=\"{fill}\" textLength=\"{:.1}\" \
             lengthAdjust=\"spacingAndGlyphs\"{weight}>{}</text>",
            MARGIN + f64::from(x) * CELL_W,
            top + BASELINE,
            f64::from(cells) * CELL_W,
            escape(&body)
        );
    }
}

/// A box inside the cell at column `x`, in eighths of a cell: left, top,
/// width, height.
fn rect(out: &mut String, x: u16, top: f64, cells: u16, part: (u8, u8, u8, u8), fill: &str) {
    let (l, t, w, h) = part;
    let unit_w = CELL_W / 8.0;
    let unit_h = CELL_H / 8.0;
    let _ = write!(
        out,
        "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" fill=\"{fill}\"/>",
        MARGIN + f64::from(x) * CELL_W + f64::from(l) * unit_w,
        top + f64::from(t) * unit_h,
        f64::from(w) * unit_w * f64::from(cells),
        f64::from(h) * unit_h,
    );
}

fn render_row(buf: &Buffer, y: u16, ground: &Ground, out: &mut String) {
    let top = MARGIN + f64::from(y) * CELL_H;
    let mut run: Run = None;
    let mut x = 0;
    while x < COLS {
        let cell = &buf[(x, y)];
        let (fill, paper) = if cell.modifier.contains(Modifier::REVERSED) {
            (
                ground.hex(cell.bg, &ground.bg),
                ground.hex(cell.fg, &ground.fg),
            )
        } else {
            (
                ground.hex(cell.fg, &ground.fg),
                ground.hex(cell.bg, &ground.bg),
            )
        };
        let symbol = cell.symbol();
        let cells = symbol_cells(symbol);
        if paper != ground.bg {
            flush(&mut run, top, out);
            rect(out, x, top, cells, (0, 0, 8, 8), &paper);
        }
        if let Some(part) = block(symbol) {
            flush(&mut run, top, out);
            rect(out, x, top, cells, part, &fill);
        } else if symbol.trim().is_empty() {
            flush(&mut run, top, out);
        } else {
            let bold = cell.modifier.contains(Modifier::BOLD);
            match &mut run {
                Some((rx, rc, rf, body, rb)) if *rf == fill && *rb == bold && *rx + *rc == x => {
                    body.push_str(symbol);
                    *rc += cells;
                }
                _ => {
                    flush(&mut run, top, out);
                    run = Some((x, cells, fill, symbol.to_string(), bold));
                }
            }
        }
        x += cells;
    }
    flush(&mut run, top, out);
}

/// A row's elements share one line; an empty row writes nothing.
fn render_line(buf: &Buffer, y: u16, ground: &Ground, out: &mut String) {
    let start = out.len();
    render_row(buf, y, ground, out);
    if out.len() > start {
        out.push('\n');
    }
}

fn render_svg(buf: &Buffer, ground: &Ground, label: &str) -> String {
    let width = f64::from(COLS) * CELL_W + 2.0 * MARGIN;
    let height = f64::from(buf.area.height) * CELL_H + 2.0 * MARGIN;
    let mut out = String::new();
    let _ = writeln!(
        out,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\" \
         viewBox=\"0 0 {width} {height}\" role=\"img\" \
         aria-label=\"{label}\">"
    );
    let _ = writeln!(
        out,
        "<rect width=\"100%\" height=\"100%\" rx=\"10\" fill=\"{}\"/>",
        ground.bg
    );
    let _ = writeln!(
        out,
        "<g shape-rendering=\"crispEdges\" font-family=\"{FONT}\" font-size=\"13.5\" \
         xml:space=\"preserve\">"
    );
    for y in 0..buf.area.height {
        render_line(buf, y, ground, &mut out);
    }
    out.push_str("</g>\n</svg>\n");
    out
}

fn image_path(shot: &Shot) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/images")
        .join(&shot.file)
}

#[test]
fn every_picture_matches_its_committed_svg() {
    for shot in &shots() {
        // Arrange
        let path = image_path(shot);
        let (buf, ground) = buffer(shot);

        // Act
        let svg = render_svg(&buf, &ground, &shot.label);

        // Assert
        if std::env::var_os("UPDATE_SNAPSHOTS").is_some() {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, &svg).unwrap();
            continue;
        }
        let want = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("missing {}: {e}", path.display()));
        assert_eq!(
            svg, want,
            "docs/images/{} is out of date; rerun with UPDATE_SNAPSHOTS=1 if intended",
            shot.file
        );
    }
}

/// A picture is published, so it must show no account email, real or made up.
#[test]
fn no_picture_shows_an_email_address() {
    for shot in &shots() {
        // Arrange
        let (buf, ground) = buffer(shot);

        // Act
        let svg = render_svg(&buf, &ground, &shot.label);

        // Assert
        assert!(!svg.contains('@'), "{} shows an at sign", shot.file);
    }
}

#[test]
fn a_picture_has_one_line_per_terminal_row() {
    // Arrange
    let all = shots();
    let shot = &all[0];
    let (buf, ground) = buffer(shot);

    // Act
    let svg = render_svg(&buf, &ground, &shot.label);

    // Assert
    let lines = svg.lines().count();
    assert!(
        lines <= usize::from(TALL_ROWS) + 10,
        "{lines} lines, the limit is {}",
        TALL_ROWS + 10
    );
}

#[test]
fn every_view_has_both_themes() {
    // Arrange
    let all = shots();

    // Act
    let files: Vec<&str> = all.iter().map(|s| s.file.as_str()).collect();

    // Assert
    for view in VIEWS {
        for theme in ["dark", "light"] {
            let want = format!("aetop/{}-{theme}.svg", view.stem);
            assert!(files.contains(&want.as_str()), "missing {want}");
        }
    }
    assert_eq!(files.len(), VIEWS.len() * 2 + 1);
}

#[test]
fn no_two_views_draw_the_same_screen() {
    // Arrange
    let all = shots();

    // Act
    let drawn: Vec<(String, String)> = all
        .iter()
        .filter(|s| s.file.starts_with("aetop/"))
        .map(|s| {
            let (buf, ground) = buffer(s);
            (s.file.clone(), render_svg(&buf, &ground, ""))
        })
        .collect();

    // Assert
    for (i, (a, svg_a)) in drawn.iter().enumerate() {
        for (b, svg_b) in &drawn[i + 1..] {
            assert_ne!(svg_a, svg_b, "{a} and {b} draw the same screen");
        }
    }
}

#[test]
fn the_two_themes_of_a_view_differ() {
    // Arrange
    let all = shots();
    let draw = |file: &str| {
        let shot = all.iter().find(|s| s.file == file).unwrap();
        let (buf, ground) = buffer(shot);
        render_svg(&buf, &ground, "")
    };

    // Act
    let dark = draw("aetop/charts-dark.svg");
    let light = draw("aetop/charts-light.svg");

    // Assert
    assert_ne!(dark, light);
}
