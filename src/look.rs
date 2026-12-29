//! How every full screen looks: the colours, the rounded boxes with a
//! highlighted label on the top edge, and the key buttons.

use std::num::NonZeroU16;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use ratatui::Frame;
use ratatui::buffer::{Buffer, CellDiffOption};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Padding, Paragraph};

/// The accent: the frame's label, the box, keys and what's chosen. Green
/// unless Options says otherwise.
static ACCENT: AtomicU32 = AtomicU32::new(0x50C878);

pub fn green() -> Color {
    let v = ACCENT.load(Ordering::Relaxed);
    Color::Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// Use `rgb` as the accent from now on.
pub fn set_accent(rgb: u32) {
    ACCENT.store(rgb, Ordering::Relaxed);
}
pub const AMBER: Color = Color::Rgb(255, 184, 0);
pub const RED: Color = Color::Rgb(235, 90, 90);
pub const MUTED: Color = Color::Rgb(120, 140, 160);
/// Not reached yet, on the live screen.
pub const DIM: Color = Color::Rgb(95, 107, 125);
/// The empty part of a bar.
pub const BAR_REST: Color = Color::Rgb(61, 90, 138);
/// Dark text on a coloured label.
pub const INK: Color = Color::Rgb(21, 24, 36);
/// Frames and the lines that divide a page: quiet, so what's in them comes
/// first.
const QUIET: Color = Color::Rgb(60, 66, 86);
/// Text on a dark terminal, whose own text colour may be a colour.
pub const LIGHT: Color = Color::Rgb(213, 217, 224);
/// Fainter than MUTED: the names of columns, an example.
const FAINT: Color = Color::Rgb(95, 103, 121);
/// The way on to the rest of something.
pub const LINK: Color = Color::Rgb(111, 150, 144);

/// What came of asking the terminal whether it's dark, for the colours that
/// only read well on one.
struct Asked {
    /// None if it didn't say.
    dark: Option<bool>,
    /// It answered, and soon enough to be asked something else.
    quick: bool,
}

static ASKED: OnceLock<Asked> = OnceLock::new();

/// Ask the terminal, once, whether it's dark. Its answer comes back as if
/// typed, and is read past anything typed before it, which would be lost:
/// so the caller asks only with nothing typed waiting. One that doesn't say
/// is taken as not. Not under GNU screen, which can answer late, when the
/// answer would be typed into the box. Returns whether it was quick to answer.
pub fn find_out_if_dark() -> bool {
    let asked = ASKED.get_or_init(|| {
        let term = std::env::var("TERM").unwrap_or_default();
        let screen = std::env::var_os("STY").is_some()
            || (term.starts_with("screen") && std::env::var_os("TMUX").is_none());
        // It isn't asked, and nor are these.
        if screen || matches!(term.as_str(), "" | "dumb") {
            let (dark, quick) = (None, false);
            return Asked { dark, quick };
        }
        let ask = terminal_colorsaurus::QueryOptions::default();
        let began = Instant::now();
        let theme = terminal_colorsaurus::theme_mode(ask).ok();
        Asked {
            dark: theme.map(|theme| theme == terminal_colorsaurus::ThemeMode::Dark),
            quick: began.elapsed() < Duration::from_millis(250),
        }
    });
    asked.quick
}

/// What Options says about the terminal's colours: 0 ask it, 1 dark, 2 light.
static COLOURS: AtomicU8 = AtomicU8::new(0);

/// Whether to ask the terminal, or take it as dark or light: 0, 1 or 2.
pub fn set_colours(how: u8) {
    COLOURS.store(how, Ordering::Relaxed);
}

/// Whether it's known to be dark. Not known means not.
pub fn dark() -> bool {
    is_dark() == Some(true)
}

/// Whether it's known to be light. Not known means not.
pub fn light() -> bool {
    is_dark() == Some(false)
}

fn is_dark() -> Option<bool> {
    match COLOURS.load(Ordering::Relaxed) {
        1 => Some(true),
        2 => Some(false),
        _ => ASKED.get()?.dark,
    }
}

/// A soft band behind the row that's chosen.
pub fn band() -> Color {
    if dark() {
        Color::Rgb(31, 35, 56)
    } else {
        Color::Rgb(228, 232, 240)
    }
}

/// Fainter than the lines that divide a page: the one under pinned videos.
pub fn fainter() -> Color {
    if dark() {
        Color::Rgb(48, 54, 74)
    } else {
        Color::Rgb(200, 205, 214)
    }
}

/// Frames and dividing lines: quiet on a dark terminal. On a light one the
/// dark grey that is would be the loudest thing there.
pub fn quiet() -> Color {
    if dark() { QUIET } else { MUTED }
}

/// Fainter than MUTED on a dark terminal; DIM on a light one.
pub fn faint() -> Color {
    if dark() { FAINT } else { DIM }
}

/// Ordinary text: light on a dark terminal, else the terminal's own colour.
pub fn text() -> Style {
    if dark() {
        Style::new().fg(LIGHT)
    } else {
        Style::new()
    }
}

/// A key on its own, as the bottom edge shows them: bold, and green on a
/// dark terminal, where that reads well.
pub fn key_style() -> Style {
    let style = Style::new().add_modifier(Modifier::BOLD);
    if dark() { style.fg(green()) } else { style }
}

/// The Enter key, on its button. Windows 10's console font has no ⏎.
pub const ENTER: &str = if cfg!(windows) { "Enter" } else { "⏎" };

/// Wider than this, the screen stays this wide in the middle, so lines of
/// transcript don't run right across a big desktop window.
const MAX_WIDTH: u16 = 100;

pub fn capped(full: Rect) -> Rect {
    if full.width > MAX_WIDTH {
        Rect {
            x: full.x + (full.width - MAX_WIDTH) / 2,
            width: MAX_WIDTH,
            ..full
        }
    } else {
        full
    }
}

pub fn label_style() -> Style {
    Style::new()
        .fg(INK)
        .bg(green())
        .add_modifier(Modifier::BOLD)
}

/// A rounded box with a highlighted label, and maybe a note, on its top edge.
pub fn boxed(label: &str, note: Option<String>) -> Block<'static> {
    boxed_warning(label, note, None)
}

/// As `boxed`, with a warning in amber after the note.
pub fn boxed_warning(label: &str, note: Option<String>, warning: Option<&str>) -> Block<'static> {
    let muted = Style::new().fg(MUTED);
    let mut title = vec![
        Span::styled("─", Style::new().fg(quiet())),
        Span::styled(format!(" {label} "), label_style()),
    ];
    let mut after = Vec::new();
    if let Some(note) = note {
        after.push(Span::styled(note, muted));
    }
    if let Some(warning) = warning {
        if !after.is_empty() {
            after.push(Span::styled(" · ", muted));
        }
        after.push(Span::styled(warning.to_string(), Style::new().fg(AMBER)));
    }
    if !after.is_empty() {
        title.push(Span::styled(" ", muted));
        title.extend(after);
        title.push(Span::styled(" ", muted));
    }
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(quiet()))
        .title(Line::from(title))
        .padding(Padding::horizontal(1))
}

/// Keys, each with its word after it, `gap` columns apart: the key bold, the
/// word quiet, no buttons drawn round them.
pub fn keys(keys: &[(&str, &str)], gap: usize) -> Line<'static> {
    let mut spans = Vec::new();
    for (i, (key, word)) in keys.iter().enumerate() {
        if i > 0 {
            spans.push(Span::raw(" ".repeat(gap)));
        }
        spans.push(Span::styled(format!(" {key} "), key_style()));
        spans.push(Span::styled(format!(" {word}"), Style::new().fg(MUTED)));
    }
    Line::from(spans)
}

/// The first of `choices` that fits in `width` columns, roomily if it can be,
/// or else the last: put the most said first and the least last.
pub fn keys_to_fit(choices: &[&[(&str, &str)]], width: usize) -> Line<'static> {
    choices
        .iter()
        .flat_map(|c| [keys(c, 3), keys(c, 1)])
        .find(|line| line.width() <= width)
        .unwrap_or_else(|| keys(choices.last().copied().unwrap_or_default(), 1))
}

/// The keys of a one-frame page, for its bottom edge.
pub fn keys_on_edge(items: &[(&str, &str)]) -> Line<'static> {
    let mut spans = vec![Span::styled("─", Style::new().fg(quiet()))];
    spans.extend(keys(items, 2).spans);
    spans.push(Span::raw(" "));
    Line::from(spans)
}

/// The first of `choices` that fits on the bottom edge of a frame `width`
/// columns wide, or else the last.
pub fn keys_on_edge_to_fit(choices: &[&[(&str, &str)]], width: u16) -> Line<'static> {
    choices
        .iter()
        .map(|c| keys_on_edge(c))
        .find(|line| line.width() + 2 <= width as usize)
        .unwrap_or_else(|| keys_on_edge(choices.last().copied().unwrap_or_default()))
}

/// Keys on the bottom edge of a frame `width` columns wide: on the left, and the
/// way out on the right, if there's room for both.
pub fn edges(
    frame: Block<'static>,
    left: &[(&str, &str)],
    right: (&str, &str),
    width: u16,
) -> Block<'static> {
    let left = keys_on_edge(left);
    let mut done = keys(&[right], 0).spans;
    done.extend([Span::raw(" "), Span::styled("─", Style::new().fg(quiet()))]);
    let done = Line::from(done);
    let both = left.width() + done.width() + 3 <= width as usize;
    let frame = frame.title_bottom(left);
    match both {
        true => frame.title_bottom(done.right_aligned()),
        false => frame,
    }
}

/// A page in one frame: a label and maybe a note on its top left, and maybe
/// something on its top right, if there's room for it.
pub fn page(
    label: &str,
    note: Option<String>,
    right: Option<String>,
    width: u16,
) -> Block<'static> {
    let used = 2 + label.len() + 2 + note.as_ref().map_or(0, |n| n.len() + 2);
    let page = boxed(label, note);
    match right {
        Some(right) if used + right.len() + 6 <= width as usize => page
            .title_top(Line::styled(format!(" {right} "), Style::new().fg(MUTED)).right_aligned()),
        _ => page,
    }
}

/// A row of a list: a mark, then words cut short to fit, then something at the
/// right edge, unless that leaves the words next to no room. The one chosen is
/// a bar right across.
pub fn row(mark: &str, words: &str, right: &str, width: usize, chosen: bool) -> Line<'static> {
    let wide = textwrap::core::display_width;
    let squeezed = wide(mark) + wide(right) + wide(words).min(8) > width;
    let right = if squeezed { "" } else { right };
    let room = width.saturating_sub(wide(mark) + wide(right));
    let words = cut(words, room);
    let pad = room.saturating_sub(wide(&words));
    let spans = [
        (mark.to_string(), Style::new().fg(green())),
        (words + &" ".repeat(pad), Style::new()),
        (right.to_string(), Style::new().fg(MUTED)),
    ];
    Line::from(
        spans
            .into_iter()
            .map(|(s, style)| Span::styled(s, if chosen { label_style() } else { style }))
            .collect::<Vec<_>>(),
    )
}

/// Put `lines` in a frame that's only as tall as they are, at the top of
/// `area`.
pub fn fitted(f: &mut Frame, area: Rect, frame: Block<'static>, lines: Vec<Line<'static>>) {
    let page = Rect {
        height: (lines.len() as u16 + 2).min(area.height),
        ..area
    };
    f.render_widget(Paragraph::new(lines).block(frame), page);
}

/// `s` cut to fit `width` columns, ending "…" if anything was cut.
pub fn cut(s: &str, width: usize) -> String {
    let w = textwrap::core::display_width;
    if w(s) <= width {
        return s.to_string();
    }
    let mut out = String::new();
    for ch in s.chars() {
        if w(&out) + w(ch.encode_utf8(&mut [0; 4])) + 1 > width {
            break;
        }
        out.push(ch);
    }
    out.trim_end().to_string() + "…"
}

/// A box in the middle of `area`, `w` by `h`, cleared, with a label on its
/// top edge. What's inside it.
pub fn over(f: &mut Frame, area: Rect, w: u16, h: u16, label: &str) -> Rect {
    use ratatui::widgets::Clear;
    let w = w.min(area.width.saturating_sub(4));
    let h = h.min(area.height.saturating_sub(2));
    let rect = Rect {
        x: area.x + (area.width - w) / 2,
        y: area.y + (area.height - h) / 2,
        width: w,
        height: h,
    };
    f.render_widget(Clear, rect);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(quiet()))
        .title(Line::from(vec![
            Span::styled("─", Style::new().fg(quiet())),
            Span::styled(format!(" {label} "), label_style()),
        ]))
        .padding(Padding::horizontal(1));
    let inner = block.inner(rect);
    f.render_widget(block, rect);
    inner
}

/// A slim bar at the left of the row that's chosen.
pub fn marker(chosen: bool) -> Span<'static> {
    if chosen {
        Span::styled("▌", Style::new().fg(green()))
    } else {
        Span::raw(" ")
    }
}

/// The row's spans, with a soft band behind them if it's the one chosen.
pub fn banded(spans: Vec<Span<'static>>, chosen: bool) -> Line<'static> {
    if !chosen {
        return Line::from(spans);
    }
    Line::from(
        spans
            .into_iter()
            .map(|s| s.patch_style(Style::new().bg(band())))
            .collect::<Vec<_>>(),
    )
}

/// The ways to sort, with the one in use marked and the one highlighted lit.
pub fn sort_menu(f: &mut Frame, area: Rect, sorts: &[(&str, &str)], at: usize, current: usize) {
    let inner = over(f, area, 40, sorts.len() as u16 + 4, "SORT BY");
    let width = inner.width as usize;
    let mut lines = vec![Line::default()];
    for (i, (name, hint)) in sorts.iter().enumerate() {
        let lit = i == at;
        let dot = if i == current { "● " } else { "  " };
        let style = if lit {
            Style::new().fg(green()).bold()
        } else {
            text()
        };
        let gap = width.saturating_sub(1 + 2 + name.len() + hint.chars().count() + 1);
        lines.push(banded(
            vec![
                marker(lit),
                Span::styled(dot, Style::new().fg(green())),
                Span::styled(name.to_string(), style),
                Span::raw(" ".repeat(gap)),
                Span::styled(format!("{hint} "), Style::new().fg(faint())),
            ],
            lit,
        ));
    }
    f.render_widget(Paragraph::new(lines), inner);
}

/// On the right edge of `area`, from `y` down: which `view` of `all` lines are
/// shown, from `start`. Nothing if they all are.
pub fn scroll_bar(f: &mut Frame, area: Rect, y: u16, view: usize, start: usize, all: usize) {
    if all <= view || view == 0 {
        return;
    }
    let thumb = (view * view / all).max(1);
    let pos = (view - thumb) * start / (all - view).max(1);
    for i in 0..thumb {
        let rect = Rect {
            x: area.x + area.width - 1,
            y: y + (pos + i) as u16,
            width: 1,
            height: 1,
        };
        let bar = Span::styled("┃", Style::new().fg(MUTED));
        f.render_widget(Paragraph::new(bar), rect);
    }
}

/// Every key a screen takes, and what each does, over it until a key's
/// pressed.
pub fn key_help(f: &mut Frame, area: Rect, keys: &[(&str, &str)]) {
    let inner = over(f, area, 52, keys.len() as u16 + 5, "KEYS");
    let mut lines = vec![Line::default()];
    for (k, what) in keys {
        lines.push(Line::from(vec![
            Span::styled(format!(" {k:<7}"), key_style()),
            Span::styled(what.to_string(), text()),
        ]));
    }
    lines.push(Line::default());
    lines.push(Line::styled(
        " Any key closes this.",
        Style::new().fg(faint()),
    ));
    f.render_widget(Paragraph::new(lines), inner);
}

/// Mark what's drawn in `width` columns from `x` on row `y` as a link, for a
/// terminal that can open them (OSC 8). Any part of it opens all of `url`,
/// though it's drawn over several rows. Each letter is marked by itself, as
/// only those that change are drawn again.
pub fn link(buf: &mut Buffer, (x, y): (u16, u16), width: u16, url: &str) {
    // Nothing that could end the mark early, and do something else.
    if crate::web::Address::read(url).is_none() {
        return;
    }
    for x in x..x.saturating_add(width) {
        if let Some(cell) = buf.cell_mut((x, y)) {
            let marked = format!("\x1b]8;;{url}\x1b\\{}\x1b]8;;\x1b\\", cell.symbol());
            cell.set_symbol(&marked)
                .set_diff_option(CellDiffOption::ForcedWidth(NonZeroU16::MIN));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_letter_of_a_link_opens_all_of_it() {
        let mut buf = Buffer::with_lines(["ab https://a.com/x yz"]);
        let before = Buffer::empty(buf.area);
        link(&mut buf, (3, 0), 15, "https://a.com/x");
        assert_eq!(
            buf[(3, 0)].symbol(),
            "\x1b]8;;https://a.com/x\x1b\\h\x1b]8;;\x1b\\"
        );
        let marked = |x| buf[(x, 0)].symbol().contains("https://a.com/x");
        let which: Vec<u16> = (0..21).filter(|x| marked(*x)).collect();
        assert_eq!(which, (3..18).collect::<Vec<_>>());
        // Every one is drawn where it was, and none that's the same again.
        let drawn: Vec<u16> = before.diff(&buf).iter().map(|(x, ..)| *x).collect();
        assert!((3..18).all(|x| drawn.contains(&x)), "{drawn:?}");
        assert!(drawn.contains(&19) && drawn.contains(&0), "{drawn:?}");
        assert!(buf.diff(&buf.clone()).is_empty());
        // Off the edge, or with something in it that isn't an address.
        link(&mut buf, (20, 0), 9, "https://a.com/x");
        link(&mut buf, (0, 5), 9, "https://a.com/x");
        let mut buf = Buffer::with_lines(["ab"]);
        link(&mut buf, (0, 0), 2, "https://a.com/\x1b\\\x1b[2J");
        assert_eq!(buf, Buffer::with_lines(["ab"]));
    }

    #[test]
    fn cut_ends_with_an_ellipsis_only_when_it_cuts() {
        assert_eq!(cut("Wes Roth", 20), "Wes Roth");
        assert_eq!(cut("Wes Roth", 8), "Wes Roth");
        assert_eq!(cut("Wes Roth", 7), "Wes Ro…");
        // No space left dangling before the "…".
        assert_eq!(cut("Wes Roth", 5), "Wes…");
        assert_eq!(cut("Wes Roth", 0), "…");
    }

    #[test]
    fn a_narrow_row_keeps_its_words() {
        let at = |width| row(" x ", "How bridges", " today ", width, false).to_string();
        assert_eq!(at(30), " x How bridges          today ");
        assert_eq!(at(18), " x How bri… today ");
        // No room for both.
        assert_eq!(at(17), " x How bridges   ");
        assert_eq!(at(10), " x How br…");
        // Something short needs no more room than it takes.
        assert_eq!(
            row(" x ", "Up", " today ", 12, false).to_string(),
            " x Up today "
        );
    }

    #[test]
    fn keys_shrink_to_fit_and_the_least_said_is_never_dropped() {
        let all: &[(&str, &str)] = &[("c", "Copy"), ("q", "Quit")];
        let least: &[(&str, &str)] = &[("q", "Quit")];
        let at = |w| keys_to_fit(&[all, least], w).to_string();
        assert_eq!(at(40), " c  Copy    q  Quit");
        assert_eq!(at(18), " c  Copy  q  Quit");
        assert_eq!(at(10), " q  Quit");
        assert_eq!(at(3), " q  Quit");
    }
}
