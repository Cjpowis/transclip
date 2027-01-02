//! A box to type in: what's in it, where typing goes, and how it looks.

use std::time::{Duration, Instant};

use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

use crate::look::{self, INK, LIGHT, MUTED, cut, green, label_style};
use crate::text;

#[derive(Clone)]
pub struct Field {
    text: String,
    /// Where typing goes, as a byte position in it.
    cursor: usize,
    /// When the cursor last moved: it starts each blink showing.
    moved: Instant,
}

/// What a key did to it.
#[derive(Debug, PartialEq, Eq)]
pub enum Edit {
    Changed,
    Moved,
    Nothing,
}

/// How it's drawn.
#[derive(Default)]
pub struct Look<'a> {
    /// In front of what's typed.
    pub label: &'a str,
    /// While there's nothing in it.
    pub placeholder: &'a str,
    /// In front of that, if there's room for both.
    pub mark: Option<&'a str>,
    /// After it, fainter, if there's room: an example.
    pub hint: &'a str,
    /// A key button on its right.
    pub key: Option<&'a str>,
    /// What's different about it while there's something to draw the eye to.
    pub glow: Glow,
    /// Whether typing goes in it, and the cursor is showing just now.
    pub focus: Option<bool>,
}

/// Colours in place of the usual ones; None leaves one as it is.
#[derive(Default)]
pub struct Glow {
    /// The key button's.
    pub key: Option<Style>,
    /// The box's edge's.
    pub edge: Option<Color>,
    /// Words in place of the placeholder and what goes with it, drawn so, if
    /// they fit.
    pub words: Vec<Span<'static>>,
}

/// A key button that has nothing to do just now.
pub fn unlit() -> Style {
    Style::new().fg(LIGHT).bg(look::quiet())
}

/// How long the cursor shows for, and then is gone for.
const BLINK: Duration = Duration::from_millis(500);

/// Whether the cursor's showing, that long after it last moved, and how long
/// until that changes.
fn blinking(since: Duration) -> (bool, Duration) {
    let (blinks, into) = (
        since.as_nanos() / BLINK.as_nanos(),
        since.as_nanos() % BLINK.as_nanos(),
    );
    let left = BLINK - Duration::from_nanos(into as u64);
    (blinks.is_multiple_of(2), left)
}

/// How long a page with nothing pressed stays as it is, so how long to wait for
/// a key before drawing it again: until the clock changes, or the cursor in
/// `typing`, the box that's being typed in, if there's one. Drawn at any other
/// times, a blink would be longer or shorter than the one before it.
pub fn stays_for(typing: Option<&Field>) -> Duration {
    let clock = look::until_the_minute();
    typing.map_or(clock, |f| blinking(f.moved.elapsed()).1.min(clock))
}

impl Field {
    pub fn new() -> Field {
        Field {
            text: String::new(),
            cursor: 0,
            moved: Instant::now(),
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Whether typing goes after all of it.
    pub fn at_end(&self) -> bool {
        self.cursor == self.text.len()
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
        self.touch();
    }

    /// Start a blink of the cursor.
    pub fn touch(&mut self) {
        self.moved = Instant::now();
    }

    /// Whether the cursor is showing just now, as it blinks.
    pub fn blink(&self) -> bool {
        blinking(self.moved.elapsed()).0
    }

    /// Put words in where the cursor is. Says whether there were any.
    pub fn insert(&mut self, words: &str) -> bool {
        self.touch();
        let words = text::strip_controls(words).replace(['\n', '\t'], " ");
        self.text.insert_str(self.cursor, &words);
        self.cursor += words.len();
        !words.is_empty()
    }

    /// The keys that change what's in it, other than typing.
    pub fn key(&mut self, k: &KeyEvent) -> Edit {
        let before = self.text[..self.cursor].chars().next_back();
        let after = self.text[self.cursor..].chars().next();
        match (k.code, before, after) {
            (KeyCode::Backspace, Some(c), _) => {
                self.cursor -= c.len_utf8();
                self.text.remove(self.cursor);
                self.touch();
                return Edit::Changed;
            }
            (KeyCode::Delete, _, Some(_)) => {
                self.text.remove(self.cursor);
                self.touch();
                return Edit::Changed;
            }
            (KeyCode::Left, before, _) => self.cursor -= before.map_or(0, char::len_utf8),
            (KeyCode::Right, _, after) => self.cursor += after.map_or(0, char::len_utf8),
            (KeyCode::Home, ..) => self.cursor = 0,
            (KeyCode::End, ..) => self.cursor = self.text.len(),
            _ => return Edit::Nothing,
        }
        self.touch();
        Edit::Moved
    }

    /// In a green border while typing goes in it, a quiet one while it
    /// doesn't, and not filled in.
    pub fn lines(&self, width: usize, look: &Look) -> [Line<'static>; 3] {
        let width = width.max(4);
        let inner = width - 2;
        let edge = Style::new().fg(match (look.glow.edge, look.focus) {
            (Some(edge), _) => edge,
            (None, Some(_)) => green(),
            (None, None) => look::quiet(),
        });
        // Only if that leaves room to type in, as with the label. Lit while
        // typing goes in the box.
        let lit_key = look.glow.key.unwrap_or(match look.focus {
            Some(_) => label_style(),
            None => unlit(),
        });
        let key = look
            .key
            .map(|key| Span::styled(format!(" {key} "), lit_key))
            .filter(|key| inner >= key.width() + 6);
        let key_width = key.as_ref().map_or(0, Span::width);
        // A space in front of the words, and one between them and the key.
        let mut spans = vec![Span::raw(" ")];
        // Only if that leaves room to type in.
        if !look.label.is_empty() && inner >= look.label.len() + key_width + 8 {
            spans.push(Span::styled(
                format!("{} ", look.label),
                Style::new().fg(MUTED),
            ));
        }
        let used: usize = spans.iter().map(Span::width).sum();
        let room = inner.saturating_sub(used + key_width + 1);
        let lit = |on: bool| {
            if on {
                Style::new().fg(INK).bg(green())
            } else {
                Style::new()
            }
        };
        let cursor = look.focus.unwrap_or(false);
        if self.text.is_empty() {
            spans.push(Span::styled(" ", lit(cursor)));
            let mut left = room.saturating_sub(1);
            let glowing: usize = look.glow.words.iter().map(Span::width).sum();
            if (1..=left).contains(&glowing) {
                left = 0;
                spans.extend(look.glow.words.iter().cloned());
            }
            let wide = textwrap::core::display_width;
            // The mark only with the whole of what goes in, then the example
            // only if it fits whole too.
            let mark = look.mark.map(|m| format!("{m} "));
            if let Some(mark) = mark.filter(|m| wide(m) + wide(look.placeholder) <= left) {
                left -= wide(&mark);
                spans.push(Span::styled(mark, Style::new().fg(MUTED)));
            }
            if left > 0 && !look.placeholder.is_empty() {
                let words = cut(look.placeholder, left);
                left -= wide(&words);
                spans.push(Span::styled(words, Style::new().fg(MUTED)));
            }
            let hint = format!("  {}", look.hint);
            if !look.hint.is_empty() && wide(&hint) <= left {
                spans.push(Span::styled(hint, Style::new().fg(look::faint())));
            }
        } else {
            let (before, at, after) = window(&self.text, self.cursor, room);
            spans.push(Span::raw(before));
            spans.push(Span::styled(at, lit(cursor)));
            spans.push(Span::raw(after));
        }
        let used: usize = spans.iter().map(Span::width).sum();
        let pad = inner.saturating_sub(used + key_width);
        spans.push(Span::raw(" ".repeat(pad)));
        spans.extend(key);
        spans.insert(0, Span::styled("│", edge));
        spans.push(Span::styled("│", edge));
        let side = "─".repeat(inner);
        [
            Line::styled(format!("╭{side}╮"), edge),
            Line::from(spans),
            Line::styled(format!("╰{side}╯"), edge),
        ]
    }
}

/// The part of `text` to show in `room` columns: what's before the cursor, at
/// it (a space at the end), and after it. "…" stands for what doesn't fit.
fn window(text: &str, cursor: usize, room: usize) -> (String, String, String) {
    let width = |c: char| textwrap::core::display_width(c.encode_utf8(&mut [0; 4]));
    let (before, rest) = text.split_at(cursor);
    let mut rest = rest.chars();
    let at = rest.next().unwrap_or(' ');
    let after: Vec<char> = rest.collect();
    let total = |s: &str| textwrap::core::display_width(s);
    if total(before) + width(at) + after.iter().copied().map(width).sum::<usize>() <= room {
        return (before.to_string(), at.to_string(), after.iter().collect());
    }
    // As much as fits before the cursor, then as much as fits after it, with
    // room kept for a "…" at each end, if there's that much.
    let marks = room >= width(at) + 2;
    let mut left = room.saturating_sub(width(at) + 2);
    let mut kept: Vec<char> = Vec::new();
    let mut cut_before = false;
    for c in before.chars().rev() {
        if width(c) > left {
            cut_before = true;
            break;
        }
        left -= width(c);
        kept.push(c);
    }
    kept.reverse();
    let mut shown = String::new();
    if cut_before && marks {
        shown.push('…');
    }
    shown.extend(kept);
    let mut tail = String::new();
    for c in after {
        if width(c) > left {
            if marks {
                tail.push('…');
            }
            break;
        }
        left -= width(c);
        tail.push(c);
    }
    (shown, at.to_string(), tail)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_box_is_never_wider_than_it_is_given() {
        for text in ["", "a", "cables and towers", "日本語の橋"] {
            let mut field = Field::new();
            field.insert(text);
            for (label, key) in [
                ("", None),
                ("Search", None),
                ("", Some("⏎")),
                ("Search", Some("Enter")),
            ] {
                let look = Look {
                    label,
                    placeholder: "Search your transcripts",
                    key,
                    glow: Default::default(),
                    focus: Some(true),
                    ..Look::default()
                };
                for width in 6..80 {
                    for line in field.lines(width, &look) {
                        assert_eq!(line.width(), width, "{text:?} {label:?} {width}: {line}");
                    }
                }
            }
        }
    }

    fn home_look(focus: Option<bool>) -> Look<'static> {
        Look {
            label: "",
            placeholder: "Paste video link…",
            key: Some("⏎"),
            glow: Default::default(),
            focus,
            ..Look::default()
        }
    }

    #[test]
    fn an_empty_box_shows_what_goes_in_it() {
        let field = Field::new();
        let row = |width| field.lines(width, &home_look(Some(false)))[1].to_string();
        assert_eq!(row(40), "│  Paste video link…                 ⏎ │");
        assert_eq!(row(20), "│  Paste video…  ⏎ │");
    }

    #[test]
    fn the_box_has_no_fill_and_only_its_key_is_lit() {
        let field = Field::new();
        for focus in [Some(true), None] {
            let row = &field.lines(55, &home_look(focus))[1];
            let lit: Vec<&str> = row
                .spans
                .iter()
                .filter(|s| s.style.bg.is_some())
                .map(|s| s.content.as_ref())
                .collect();
            let want = if focus == Some(true) {
                vec![" ", " ⏎ "]
            } else {
                vec![" ⏎ "]
            };
            assert_eq!(lit, want, "{focus:?}");
        }
    }

    #[test]
    fn a_long_paste_shows_the_end_being_typed_at() {
        let all: String = ('a'..='z').collect();
        assert_eq!(
            window(&all, 26, 27),
            (all.clone(), " ".into(), String::new())
        );
        let (before, at, after) = window(&all, 26, 10);
        assert_eq!(
            (before.as_str(), at.as_str(), after.as_str()),
            ("…tuvwxyz", " ", "")
        );
        let (before, at, after) = window(&all, 0, 10);
        assert_eq!(
            (before.as_str(), at.as_str(), after.as_str()),
            ("", "a", "bcdefgh…")
        );
        for cursor in 0..=26 {
            let (b, a, c) = window(&all, cursor, 10);
            let w = textwrap::core::display_width(&format!("{b}{a}{c}"));
            assert!(w <= 10, "{b}{a}{c}");
        }
        // Wide characters are counted as they're drawn.
        let wide = "日本語の橋のビデオ";
        let (b, a, c) = window(wide, wide.len(), 10);
        assert!(textwrap::core::display_width(&format!("{b}{a}{c}")) <= 10);
        // Where there's hardly any room, what's typed at comes before "…".
        for text in ["中ab", "ab中", wide, all.as_str()] {
            let places = text.char_indices().map(|(at, _)| at).chain([text.len()]);
            for (cursor, room) in places.flat_map(|at| (2..7).map(move |room| (at, room))) {
                let (b, a, c) = window(text, cursor, room);
                let w = textwrap::core::display_width(&format!("{b}{a}{c}"));
                assert!(w <= room, "{w} > {room}: {b}{a}{c}");
            }
        }
    }

    /// Waiting as long as it says is just long enough to see the cursor change.
    #[test]
    fn a_page_is_drawn_again_just_as_its_cursor_changes() {
        let ns = Duration::from_nanos(1);
        for since in [0, 1, 250, 499, 500, 501, 753, 999, 1000, 86_400_250] {
            let since = Duration::from_millis(since);
            let (showing, left) = blinking(since);
            assert!(
                left > Duration::ZERO && left <= BLINK,
                "{since:?}: {left:?}"
            );
            assert_eq!(blinking(since + left - ns).0, showing, "{since:?}");
            assert_ne!(blinking(since + left).0, showing, "{since:?}");
        }
        // It starts by showing.
        assert!(blinking(Duration::ZERO).0);
        // With no box it's as long as the clock's the same.
        let field = Field::new();
        assert!(stays_for(Some(&field)) <= BLINK);
        assert!(stays_for(None) <= Duration::from_secs(60));
    }
}
