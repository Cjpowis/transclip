//! How every full screen looks: the colours, the rounded boxes with a
//! highlighted label on the top edge, and the key buttons.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Padding, Paragraph};

pub const GREEN: Color = Color::Rgb(80, 200, 120);
pub const AMBER: Color = Color::Rgb(255, 184, 0);
pub const RED: Color = Color::Rgb(235, 90, 90);
pub const MUTED: Color = Color::Rgb(120, 140, 160);
/// Not reached yet, on the live screen.
pub const DIM: Color = Color::Rgb(95, 107, 125);
/// The empty part of a bar.
pub const BAR_REST: Color = Color::Rgb(61, 90, 138);
/// Behind the words in a box to type in.
pub const FIELD: Color = Color::Rgb(34, 42, 60);
/// Dark text on a coloured label.
pub const INK: Color = Color::Rgb(21, 24, 36);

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
    Style::new().fg(INK).bg(GREEN).add_modifier(Modifier::BOLD)
}

/// A rounded box with a highlighted label, and maybe a note, on its top edge.
pub fn boxed(label: &str, note: Option<String>) -> Block<'static> {
    boxed_warning(label, note, None)
}

/// As `boxed`, with a warning in amber after the note.
pub fn boxed_warning(label: &str, note: Option<String>, warning: Option<&str>) -> Block<'static> {
    let muted = Style::new().fg(MUTED);
    let mut title = vec![
        Span::styled("─", muted),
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
        .border_style(Style::new().fg(MUTED))
        .title(Line::from(title))
        .padding(Padding::horizontal(1))
}

/// Key buttons, each with its word after it, `gap` columns apart.
pub fn keys(keys: &[(&str, &str)], gap: usize) -> Line<'static> {
    let chip = Style::new().fg(INK).bg(MUTED).add_modifier(Modifier::BOLD);
    let mut spans = Vec::new();
    for (i, (key, word)) in keys.iter().enumerate() {
        if i > 0 {
            spans.push(Span::raw(" ".repeat(gap)));
        }
        spans.push(Span::styled(format!(" {key} "), chip));
        spans.push(Span::raw(format!(" {word}")));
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
    let mut spans = vec![Span::styled("─", Style::new().fg(MUTED))];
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
        (mark.to_string(), Style::new().fg(GREEN)),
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

#[cfg(test)]
mod tests {
    use super::*;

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
