//! How every full screen looks: the colours, the rounded boxes with a
//! highlighted label on the top edge, and the key buttons.

use std::num::NonZeroU16;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use ratatui::Frame;
use ratatui::buffer::{Buffer, CellDiffOption};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Padding, Paragraph};

use crate::dates::When;

/// The accent: the frame's label, the box, keys and what's chosen. Green
/// unless Options says otherwise.
static ACCENT: AtomicU32 = AtomicU32::new(0x50C878);

pub fn green() -> Color {
    let v = ACCENT.load(Ordering::Relaxed);
    Color::Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// A colour part of the way from `a` to `b`: 0 is `a`, 1 is `b`.
pub fn mix(a: Color, b: Color, part: f32) -> Color {
    let (Color::Rgb(r, g, bl), Color::Rgb(r2, g2, b2)) = (a, b) else {
        return b;
    };
    let along = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * part).round() as u8;
    Color::Rgb(along(r, r2), along(g, g2), along(bl, b2))
}

/// Which of the text that isn't highlighted Options' text colour is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextOn {
    /// The words by the keys.
    Keys,
    /// Those, and the rest of the grey text.
    Grey,
    /// All of it, the grey in a dimmer shade.
    All,
}

/// What Options says of text that isn't highlighted, and of keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Words {
    /// None: the colours it has anyway.
    pub colour: Option<u32>,
    pub on: TextOn,
    pub bold: bool,
    /// A key is the letter lit in its word, under the page, rather than
    /// beside the word on the page's bottom edge.
    pub in_word: bool,
}

const PLAIN: Words = Words {
    colour: None,
    on: TextOn::Grey,
    bold: false,
    in_word: false,
};

#[cfg(not(test))]
static WORDS: std::sync::RwLock<Words> = std::sync::RwLock::new(PLAIN);

#[cfg(not(test))]
pub fn set_words(words: Words) {
    *WORDS.write().unwrap_or_else(|e| e.into_inner()) = words;
}

#[cfg(not(test))]
pub fn words() -> Words {
    *WORDS.read().unwrap_or_else(|e| e.into_inner())
}

// Each test has its own, as they run at the same time.
#[cfg(test)]
thread_local! {
    static WORDS: std::cell::Cell<Words> = const { std::cell::Cell::new(PLAIN) };
}

#[cfg(test)]
pub fn set_words(words: Words) {
    WORDS.set(words);
}

#[cfg(test)]
pub fn words() -> Words {
    WORDS.get()
}

/// Whether keys are shown in their words.
pub fn in_word() -> bool {
    words().in_word
}

/// A page that's been drawn, with its text in the colour Options says.
pub fn finish(page: &mut Buffer) {
    recolour(page, words());
    // Its own text would be, and that could be on white, so only one that says
    // it's dark is left as it is.
    finish_on(page, LIGHT_BEHIND.get().copied().flatten());
}

/// Whether the terminal has said that it's light.
pub fn light() -> bool {
    LIGHT_BEHIND.get() == Some(&Some(true))
}

/// `light`: whether it's said to be, or None if it hasn't said.
fn finish_on(page: &mut Buffer, light: Option<bool>) {
    if light != Some(false) {
        darken(page);
    }
}

/// Text that isn't highlighted is known by its colour, so that no page has to
/// say which it is. Lines, boxes and blocks of colour stay as they are.
pub fn recolour(buf: &mut Buffer, words: Words) {
    if words.colour.is_none() && !words.bold {
        return;
    }
    let all = words.on == TextOn::All;
    for cell in &mut buf.content {
        // How far towards what it's on, so that what's faint still is.
        let faded = match cell.fg {
            KEY_WORD | MUTED | SOFT | LINK if all => 0.35,
            KEY_WORD => 0.0,
            MUTED | SOFT | LINK if words.on == TextOn::Grey => 0.0,
            FAINT | DIM if all => 0.5,
            FAINT | DIM if words.on == TextOn::Grey => 0.2,
            LIGHT | Color::Reset if all => 0.0,
            _ => continue,
        };
        let drawn = |c: char| ('\u{2500}'..='\u{259f}').contains(&c);
        if cell.symbol().chars().any(drawn) {
            continue;
        }
        if let Some(rgb) = words.colour {
            cell.fg = mix(rgb_colour(rgb), INK, faded);
        }
        if words.bold {
            cell.modifier.insert(Modifier::BOLD);
        }
    }
}

pub fn rgb_colour(rgb: u32) -> Color {
    Color::Rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

/// Use `rgb` as the accent from now on.
pub fn set_accent(rgb: u32) {
    ACCENT.store(rgb, Ordering::Relaxed);
}
pub const AMBER: Color = Color::Rgb(255, 184, 0);
pub const RED: Color = Color::Rgb(235, 90, 90);
/// For what goes ahead, in a question where each answer has a colour.
pub const GO: Color = Color::Rgb(76, 200, 107);
/// For what will be gone soon.
pub const BROWN: Color = Color::Rgb(180, 130, 86);
pub const MUTED: Color = Color::Rgb(120, 140, 160);
/// The word by a key: MUTED to look at, and told apart by `recolour`.
const KEY_WORD: Color = Color::Rgb(120, 140, 161);
/// MUTED to look at, and always so: what the grey text is without a colour.
pub const PLAIN_GREY: Color = Color::Rgb(120, 140, 162);
/// LIGHT to look at, but not what a row is about: how many words, and when.
const SOFT: Color = Color::Rgb(213, 217, 225);
/// Not reached yet, on the live screen.
pub const DIM: Color = Color::Rgb(95, 107, 125);
/// The empty part of a bar.
pub const BAR_REST: Color = Color::Rgb(61, 90, 138);
/// Dark text on a coloured label.
pub const INK: Color = Color::Rgb(21, 24, 36);
/// Frames and the lines that divide a page: quiet, so what's in them comes
/// first.
const QUIET: Color = Color::Rgb(60, 66, 86);
/// Ordinary text. The terminal's own colour for it may be any colour.
pub const LIGHT: Color = Color::Rgb(213, 217, 224);
/// Fainter than MUTED: the names of columns, an example.
const FAINT: Color = Color::Rgb(95, 103, 121);
/// The way on to the rest of something.
pub const LINK: Color = Color::Rgb(111, 150, 144);

/// What's made of a link or a file, and kept. Each has a mark and a colour of
/// its own, the same on every screen, as on the map.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Strand {
    Words,
    Audio,
    Video,
}

impl Strand {
    pub fn colour(self) -> Color {
        match self {
            Strand::Words => AMBER,
            Strand::Audio => Color::Rgb(99, 179, 255),
            Strand::Video => Color::Rgb(230, 233, 239),
        }
    }

    /// A clapperboard and bars of sound, where the sites' logos are from a font
    /// that has them, and plain ones in any other.
    pub fn mark(self) -> Span<'static> {
        self.mark_in(LOGOS.load(Ordering::Relaxed))
    }

    pub fn mark_in(self, logos: bool) -> Span<'static> {
        let mark = match (self, logos) {
            (Strand::Words, _) => "¶",
            (Strand::Audio, true) => "\u{f0ea2}",
            (Strand::Video, true) => "\u{f0fce}",
            (Strand::Audio, false) => "♫",
            (Strand::Video, false) => "▷",
        };
        Span::styled(mark, Style::new().fg(self.colour()))
    }
}

/// Whether the icons Options says are from a font of them.
static LOGOS: AtomicBool = AtomicBool::new(false);

pub fn set_logos(on: bool) {
    LOGOS.store(on, Ordering::Relaxed);
}

impl From<crate::library::Kind> for Strand {
    fn from(kind: crate::library::Kind) -> Strand {
        match kind {
            crate::library::Kind::Audio => Strand::Audio,
            crate::library::Kind::Video => Strand::Video,
        }
    }
}

/// A line across a page, over what's said at the end of it.
pub fn rule(width: usize) -> Line<'static> {
    let across = "─".repeat(width.saturating_sub(4));
    Line::styled(format!("  {across}"), Style::new().fg(quiet()))
}

/// The frame of a page that's one of a few, with which it is at its top right.
pub fn stepped(label: &str, note: Option<String>, step: &str, width: u16) -> Block<'static> {
    let wide = textwrap::core::display_width;
    let used = wide(label) + note.as_deref().map_or(0, |n| wide(n) + 2) + wide(step) + 9;
    let frame = boxed(label, note);
    if step.is_empty() || used > width as usize {
        return frame;
    }
    let muted = Style::new().fg(MUTED);
    let step = Span::styled(format!(" {step} "), muted);
    let edge = Span::styled("─", Style::new().fg(quiet()));
    frame.title_top(Line::from(vec![step, edge]).right_aligned())
}

/// Whether something in a list is chosen: a tick, or an empty ring.
pub fn tick(on: bool) -> Span<'static> {
    match on {
        true => Span::styled(crate::TICK, key_style()),
        false => Span::styled("○", Style::new().fg(quiet())),
    }
}

/// What some of a list is, over it.
pub fn heading(name: impl Into<String>) -> Line<'static> {
    Line::styled(name.into(), text().add_modifier(Modifier::BOLD))
}

/// Where a list's search is, until `/` opens it: what's typed to, and how much
/// there is to search.
pub fn search_box(what: &str, width: usize) -> [Line<'static>; 3] {
    let words = cut(&format!("Type / to search {what}"), width.saturating_sub(5));
    let look = crate::field::Look {
        label: "",
        placeholder: "",
        key: None,
        glow: crate::field::Glow {
            words: vec![Span::styled(words, Style::new().fg(faint()))],
            ..Default::default()
        },
        focus: None,
        ..Default::default()
    };
    crate::field::Field::new().lines(width, &look)
}

/// Where a list's search is, until `/` opens it, with something said at its end
/// if there's room.
pub fn search_line(what: &str, right: &str, width: usize) -> Line<'static> {
    let muted = Style::new().fg(MUTED);
    let wide = textwrap::core::display_width;
    let what = cut(&format!("Search {what}"), width.saturating_sub(4));
    let mut spans = vec![
        Span::styled("  / ", key_style()),
        Span::styled(what.clone(), muted),
    ];
    let used = 4 + wide(&what) + 3 + wide(right) + 1;
    if !right.is_empty() && used <= width {
        let gap = " ".repeat(width - used + 3);
        spans.push(Span::styled(format!("{gap}{right}"), muted));
    }
    Line::from(spans)
}

/// Which minute it is, `since` 1970, and how long until the next. They start
/// together everywhere, as time zones are whole minutes apart.
fn minute(since: std::time::Duration) -> (u64, std::time::Duration) {
    let minute = since.as_secs() / 60;
    let next = std::time::Duration::from_secs((minute + 1) * 60);
    (minute, next - since)
}

fn this_minute() -> (u64, std::time::Duration) {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    minute(since.unwrap_or_default())
}

/// How long until the clock at the top of a page says something else.
pub fn until_the_minute() -> std::time::Duration {
    this_minute().1
}

/// The time by this computer's clock, looked at once a minute.
#[cfg(not(test))]
fn now() -> When {
    thread_local! {
        static LAST: std::cell::Cell<Option<(u64, When)>> = const { std::cell::Cell::new(None) };
    }
    let (minute, _) = this_minute();
    let last = LAST.get().filter(|(at, _)| *at == minute);
    let (_, now) = last.unwrap_or_else(|| (minute, When::now()));
    LAST.set(Some((minute, now)));
    now
}

/// Always the same in a test.
#[cfg(test)]
fn now() -> When {
    When::read("2026-11-23 16:02").unwrap()
}

/// A page in one frame, with tabs on its top left, the one that's open lit, and
/// the day and time at its top right, as much of them as there's room for.
pub fn tabbed(names: &[&str], at: usize, width: u16) -> Block<'static> {
    let edge = Style::new().fg(quiet());
    let mut spans = vec![Span::styled("─", edge)];
    for (i, name) in names.iter().enumerate() {
        let style = match i == at {
            true => label_style(),
            false => Style::new().fg(MUTED),
        };
        if i > 0 {
            spans.push(Span::raw(" "));
        }
        spans.push(Span::styled(format!(" {name} "), style));
    }
    let long = |spans: &[Span]| spans.iter().map(Span::width).sum::<usize>();
    let frame = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(edge)
        .padding(Padding::horizontal(1));
    let now = now();
    let time = now.clock();
    let choices = [
        format!("{}  {time}", now.day.with_ordinal()),
        format!("{}  {time}", now.day.written_short()),
        time,
    ];
    let left = (width as usize).saturating_sub(long(&spans) + 6);
    let frame = frame.title(Line::from(spans));
    let Some(words) = choices.into_iter().find(|c| c.len() <= left) else {
        return frame;
    };
    let end = vec![
        Span::styled(format!(" {words} "), Style::new().fg(MUTED)),
        Span::styled("─", edge),
    ];
    frame.title_top(Line::from(end).right_aligned())
}

/// For a wait: yellow.
pub fn waits() -> Color {
    Color::Rgb(240, 220, 105)
}

/// Every page is drawn for a dark terminal, and dark is the only look there
/// is. Whether this one has said that it's light, or dark: unless it's dark,
/// what's behind a page is made dark too, or its light text couldn't be read.
static LIGHT_BEHIND: OnceLock<Option<bool>> = OnceLock::new();

/// Ask the terminal, once, whether it's light. Its answer comes back as if
/// typed, and is read past anything typed before it, which would be lost:
/// so the caller asks only with nothing typed waiting. Not under GNU screen, which can answer late, when the
/// answer would be typed into the box.
pub fn find_out_if_light() {
    LIGHT_BEHIND.get_or_init(|| {
        let term = std::env::var("TERM").unwrap_or_default();
        let screen = std::env::var_os("STY").is_some()
            || (term.starts_with("screen") && std::env::var_os("TMUX").is_none());
        let ask = terminal_colorsaurus::QueryOptions::default();
        if screen {
            return None;
        }
        let said = terminal_colorsaurus::theme_mode(ask).ok()?;
        Some(said == terminal_colorsaurus::ThemeMode::Light)
    });
}

/// Without that, unless it's known to be light: it's there in case, and isn't
/// part of what the rain washes away.
pub fn unpaint(page: &mut Buffer) {
    if light() {
        return;
    }
    for cell in &mut page.content {
        if cell.bg == INK {
            cell.bg = Color::Reset;
        }
    }
}

/// Dark behind everything that has no colour of its own behind it, and light
/// text where it would have been the terminal's.
fn darken(buf: &mut Buffer) {
    for cell in &mut buf.content {
        if cell.bg == Color::Reset {
            cell.bg = INK;
        }
        if cell.fg == Color::Reset {
            cell.fg = LIGHT;
        }
    }
}

/// A soft band behind the row that's chosen. It's never a light one.
pub fn band() -> Color {
    Color::Rgb(31, 35, 56)
}

/// Frames and dividing lines.
pub fn quiet() -> Color {
    QUIET
}

/// Fainter than MUTED.
pub fn faint() -> Color {
    FAINT
}

/// Ordinary text: light, whatever the terminal's own colour for it.
pub fn text() -> Style {
    Style::new().fg(LIGHT)
}

/// As `text`, for what's beside what a row is about.
pub fn soft() -> Style {
    Style::new().fg(SOFT)
}

/// A key on its own, as the bottom edge shows them.
pub fn key_style() -> Style {
    Style::new().fg(green()).add_modifier(Modifier::BOLD)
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
        spans.push(Span::styled(format!(" {word}"), Style::new().fg(KEY_WORD)));
    }
    Line::from(spans)
}

/// A key, and the word for what it does.
pub type Hint<'a> = (&'a str, &'a str);

/// Backspace does the same: on a Mac it's the key that says delete.
pub const DEL: Hint = ("Del", "Delete");

/// Said, as Esc isn't for going back while something's being made.
pub const STOP: Hint = ("Esc", "Stop");

/// A key in its word: the letter lit, and the rest quiet. One that isn't the
/// start of a word there stays beside it. Esc and Del are known without one,
/// but for what Esc does to a question about deleting.
fn hint((key, word): Hint) -> Vec<Span<'static>> {
    let quiet = |s: &str| Span::styled(s.to_string(), Style::new().fg(KEY_WORD));
    let lit = |s: String| Span::styled(s, key_style());
    if (key, word) == DEL || (key == "Esc" && !word.starts_with("Keep") && (key, word) != STOP) {
        return vec![lit(key.to_string())];
    }
    let mut letters = key.chars();
    let letter = letters
        .next()
        .filter(|c| c.is_ascii_alphabetic() && letters.next().is_none());
    let at = letter.and_then(|key| {
        let starts = |(i, c): &(usize, char)| {
            c.eq_ignore_ascii_case(&key) && (*i == 0 || word[..*i].ends_with(' '))
        };
        word.char_indices().find(starts)
    });
    match at {
        Some((i, c)) => {
            let after = &word[i + c.len_utf8()..];
            let parts = [
                quiet(&word[..i]),
                lit(c.to_ascii_uppercase().to_string()),
                quiet(after),
            ];
            parts.into_iter().filter(|s| s.width() > 0).collect()
        }
        None => vec![lit(key.to_string()), quiet(&format!(" {word}"))],
    }
}

/// The row of keys under a page, `width` columns wide: the first of `choices`
/// that fits, each what goes on the left and what goes on the right, before
/// Esc, the way out of every page, which is always on it. So q, which also
/// is, isn't; nor is Scroll, which is said over what it scrolls.
fn keys_row(choices: &[(&[Hint], &[Hint])], width: usize) -> Line<'static> {
    let line = |(left, right): &(&[Hint], &[Hint]), gap: usize| {
        let kept = |hints: &[Hint]| {
            let wanted = |h: &&Hint| !matches!(**h, ("Esc" | "q", _) | ("↑↓", "Scroll"));
            let mut spans: Vec<Span<'static>> = Vec::new();
            for h in hints.iter().filter(wanted) {
                if !spans.is_empty() {
                    spans.push(Span::raw(" ".repeat(gap)));
                }
                spans.extend(hint(*h));
            }
            spans
        };
        let (start, mut end) = (kept(left), kept(right));
        if !end.is_empty() {
            end.push(Span::raw(" ".repeat(gap)));
        }
        let esc = left.iter().chain(*right).find(|h| h.0 == "Esc");
        end.extend(hint(esc.copied().unwrap_or(("Esc", ""))));
        let long = |spans: &[Span]| spans.iter().map(Span::width).sum::<usize>();
        let used = long(&start) + long(&end) + 2;
        let between = width.checked_sub(used)?;
        if between < gap && !start.is_empty() {
            return None;
        }
        let mut spans = vec![Span::raw(" ")];
        spans.extend(start);
        spans.push(Span::raw(" ".repeat(between)));
        spans.extend(end);
        spans.push(Span::raw(" "));
        Some(Line::from(spans))
    };
    let none: (&[Hint], &[Hint]) = (&[], &[]);
    choices
        .iter()
        .chain([&none])
        .flat_map(|c| [(c, 4), (c, 3), (c, 2)])
        .find_map(|(c, gap)| line(c, gap))
        .unwrap_or_default()
}

/// The part of `area` for a page in one frame: all of it, or all but a row for
/// the keys under it, as Options says.
pub fn above_keys(area: Rect) -> Rect {
    match in_word() && area.height > 4 {
        true => Rect {
            height: area.height - 1,
            ..area
        },
        false => area,
    }
}

/// Draw the row of keys under `page` (see `keys_row`), if there's a row there.
pub fn keys_under(f: &mut Frame, page: Rect, choices: &[(&[Hint], &[Hint])]) {
    let row = Rect {
        y: page.bottom(),
        height: 1,
        ..page
    };
    if row.y < f.area().bottom() {
        let keys = keys_row(choices, row.width as usize);
        f.render_widget(Paragraph::new(keys), row);
    }
}

/// That the arrows scroll, at the right of an empty row over what they do.
pub fn scroll_hint() -> Line<'static> {
    let mut spans = hint(("↑↓", "Scroll"));
    spans.push(Span::raw(" "));
    Line::from(spans).right_aligned()
}

/// The first of `choices` that fits in `width` columns, roomily if it can be,
/// or else the last: put the most said first and the least last.
pub fn keys_to_fit(choices: &[&[(&str, &str)]], width: usize) -> Line<'static> {
    if in_word() {
        let choices: Vec<(&[Hint], &[Hint])> = choices.iter().map(|c| (*c, &[][..])).collect();
        return keys_row(&choices, width);
    }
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

/// One key and its word, for somewhere else on a page.
pub fn key(key: Hint) -> Vec<Span<'static>> {
    match in_word() {
        true => hint(key),
        false => keys(&[key], 0).spans,
    }
}

/// Keys on the bottom edge of `frame`, drawn in `page`: on the left, and the
/// way out on the right, if there's room for both. Or under it, as Options says.
pub fn edges(
    f: &mut Frame,
    page: Rect,
    frame: Block<'static>,
    left: &[(&str, &str)],
    right: (&str, &str),
) -> Block<'static> {
    // What there isn't room for goes from the end.
    let fewer = || (0..=left.len()).rev().map(|n| &left[..n]);
    if in_word() {
        let right = [right];
        let choices: Vec<(&[Hint], &[Hint])> = fewer().map(|l| (l, &right[..])).collect();
        keys_under(f, page, &choices);
        return frame;
    }
    let width = page.width as usize;
    let way_out = |hint: Hint| {
        let mut done = keys(&[hint], 0).spans;
        done.extend([Span::raw(" "), Span::styled("─", Style::new().fg(quiet()))]);
        Line::from(done)
    };
    // The way out stays, before any of the others.
    let done = match way_out(right) {
        done if done.width() + 2 <= width => done,
        _ => way_out((right.0, "")),
    };
    let both = fewer()
        .filter(|l| !l.is_empty())
        .map(keys_on_edge)
        .find(|l| l.width() + done.width() + 3 <= width);
    match both {
        Some(left) => frame.title_bottom(left).title_bottom(done.right_aligned()),
        None => frame.title_bottom(done.right_aligned()),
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

/// Where a frame that's only as tall as `lines` of what's in it goes, at the
/// top of `area`.
pub fn fitting(area: Rect, lines: usize) -> Rect {
    Rect {
        height: (lines as u16 + 2).min(area.height),
        ..area
    }
}

/// Put `lines` in such a frame.
pub fn fitted(f: &mut Frame, area: Rect, frame: Block<'static>, lines: Vec<Line<'static>>) {
    let page = fitting(area, lines.len());
    f.render_widget(Paragraph::new(lines).block(frame), page);
}

/// The same from its start, for a place, whose end is what tells it from others.
pub fn cut_start(s: &str, width: usize) -> String {
    let w = textwrap::core::display_width;
    if w(s) <= width {
        return s.to_string();
    }
    let mut at = s.len();
    for (i, _) in s.char_indices().rev() {
        if w(&s[i..]) + 1 > width {
            break;
        }
        at = i;
    }
    format!("…{}", &s[at..])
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

/// The key for what a page's other keys do.
pub const MORE: Hint = ("?", "More");

/// Some of what a page's keys do, under a heading.
pub type Keys<'a> = (&'a str, Vec<(&'a str, &'a str)>);

/// What every key of a page does, in place of it, until one's pressed.
pub fn more(f: &mut Frame, area: Rect, groups: &[Keys]) {
    let area = above_keys(area);
    let width = area.width.saturating_sub(4) as usize;
    let long = |(_, keys): &Keys| keys.len();
    let all: usize = groups.iter().map(long).sum();
    let room = area.height.saturating_sub(2) as usize;
    // A gap after each heading as well, if there's room for all of them.
    let airy = all + groups.len() * 3 < room;
    let gaps = all + groups.len() * 2 <= room;
    let mut lines = Vec::new();
    for (name, keys) in groups {
        if gaps {
            lines.push(Line::default());
        }
        lines.push(Line::styled(
            format!("  {name}"),
            text().add_modifier(Modifier::BOLD),
        ));
        if airy {
            lines.push(Line::default());
        }
        for (key, what) in keys {
            lines.push(Line::from(vec![
                Span::styled(format!("  {key:<5} "), key_style()),
                Span::styled(cut(what, width.saturating_sub(8)), text()),
            ]));
        }
    }
    f.render_widget(ratatui::widgets::Clear, area);
    let frame = boxed("More", Some("for the page you're on".into()));
    let frame = edges(f, area, frame, &[], ("Esc", "Back"));
    f.render_widget(Paragraph::new(lines).block(frame), area);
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

    /// What a line says, with what's lit in brackets.
    fn lit(spans: &[Span]) -> String {
        let say = |s: &Span| match s.style.fg == Some(KEY_WORD) || s.content.trim().is_empty() {
            true => s.content.to_string(),
            false => format!("[{}]", s.content),
        };
        spans.iter().map(say).collect()
    }

    #[test]
    fn a_place_is_cut_from_its_start() {
        for (place, width, shown) in [
            ("~/Movies", 8, "~/Movies"),
            ("~/Movies", 7, "…Movies"),
            ("/Volumes/影片/夏天", 6, "…/夏天"),
            ("/Volumes/影片/夏天", 5, "…夏天"),
            ("~/Movies", 1, "…"),
            ("", 0, ""),
        ] {
            assert_eq!(cut_start(place, width), shown);
        }
    }

    #[test]
    fn a_key_is_lit_in_its_word_or_stays_beside_it() {
        for (key, word, says) in [
            ("c", "Copy", "[C]opy"),
            ("H", "History", "[H]istory"),
            ("o", "Delete older", "Delete [O]lder"),
            ("n", "Next match", "[N]ext match"),
            // Not the start of a word there, or not a letter.
            ("x", "Delete", "[x] Delete"),
            ("P", "Unpin", "[P] Unpin"),
            ("/", "Search", "[/] Search"),
            ("↑↓", "Choose", "[↑↓] Choose"),
            ("Space", "Choose", "[Space] Choose"),
            // Known without a word, but for a question about deleting.
            ("Esc", "Back", "[Esc]"),
            ("Del", "Delete", "[Del]"),
            ("Del", "For good", "[Del] For good"),
            ("?", "More", "[?] More"),
            ("Esc", "Keep them", "[Esc] Keep them"),
        ] {
            assert_eq!(lit(&hint((key, word))), says);
        }
    }

    #[test]
    fn the_row_of_keys_always_ends_with_esc_and_never_says_quit() {
        let all: &[Hint] = &[
            ("c", "Copy"),
            ("s", "Save"),
            ("↑↓", "Scroll"),
            ("Esc", "Back"),
            ("q", "Quit"),
        ];
        let less: &[Hint] = &[("c", "Copy"), ("q", "Quit")];
        let row = |w| keys_row(&[(all, &[]), (less, &[])], w).to_string();
        assert_eq!(row(30), " Copy    Save             Esc ");
        for w in 5..120 {
            let row = row(w);
            assert_eq!(row.chars().count(), w, "{row:?}");
            assert!(row.ends_with("Esc "), "{row:?}");
            assert!(!row.contains("Quit") && !row.contains("Scroll"), "{row:?}");
            assert_eq!(row.contains("Copy"), w >= 11, "{w} {row:?}");
        }
        // Too narrow for anything.
        assert_eq!(row(3), "");
    }

    #[test]
    fn a_text_colour_changes_what_it_is_for_and_nothing_else() {
        let green = green();
        let at = |on, colour, bold| {
            let mut buf = Buffer::empty(Rect::new(0, 0, 7, 1));
            let given = [
                ("w", KEY_WORD),
                ("m", MUTED),
                ("t", LIGHT),
                ("r", Color::Reset),
                ("a", green),
                ("─", MUTED),
                (" ", MUTED),
            ];
            for (x, (s, fg)) in given.into_iter().enumerate() {
                buf[(x as u16, 0)].set_symbol(s).set_fg(fg);
            }
            let words = Words {
                colour,
                on,
                bold,
                in_word: false,
            };
            recolour(&mut buf, words);
            let changed: String = (0..7u16)
                .zip(given)
                .filter(|(x, (_, fg))| buf[(*x, 0)].fg != *fg)
                .map(|(_, (s, _))| s)
                .collect();
            let bold: String = (0..7u16)
                .filter(|x| buf[(*x, 0)].modifier.contains(Modifier::BOLD))
                .map(|x| given[x as usize].0)
                .collect();
            (changed, bold)
        };
        let mint = Some(0x8FD6BD);
        // The spaces between words too, so that the terminal isn't told of a
        // change of colour at each.
        assert_eq!(at(TextOn::Keys, mint, false), ("w".into(), "".into()));
        assert_eq!(at(TextOn::Grey, mint, false), ("wm ".into(), "".into()));
        assert_eq!(at(TextOn::All, mint, false), ("wmtr ".into(), "".into()));
        // Bold goes by the same, with a colour chosen or not.
        assert_eq!(at(TextOn::Grey, None, true), ("".into(), "wm ".into()));
        assert_eq!(
            at(TextOn::All, mint, true),
            ("wmtr ".into(), "wmtr ".into())
        );
        assert_eq!(at(TextOn::All, None, false), ("".into(), "".into()));
    }

    /// Nothing's left to a light terminal's own colours, and a label keeps its.
    #[test]
    fn a_light_terminal_is_dark_behind_every_page() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 4, 1));
        buf[(1, 0)].set_symbol("t");
        buf[(2, 0)].set_symbol("m").set_fg(MUTED);
        buf[(3, 0)].set_symbol("L").set_style(label_style());
        darken(&mut buf);
        let at = |x: u16| (buf[(x, 0)].fg, buf[(x, 0)].bg);
        assert_eq!([at(0), at(1)], [(LIGHT, INK); 2]);
        assert_eq!(at(2), (MUTED, INK));
        assert_eq!(at(3), (INK, green()));
    }

    /// The row that's chosen is on a band much nearer black than white.
    #[test]
    fn what_is_chosen_is_never_on_white() {
        for colour in [band(), quiet()] {
            let Color::Rgb(r, g, b) = colour else {
                panic!("{colour:?}")
            };
            assert!(r.max(g).max(b) < 100, "{colour:?}");
        }
    }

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

    /// GNU screen isn't asked, and others may not answer. Its own background
    /// could be white, and the words are nearly that.
    #[test]
    fn a_page_is_dark_unless_the_terminal_says_it_is_already() {
        for (light, behind) in [(Some(true), INK), (None, INK), (Some(false), Color::Reset)] {
            let mut page = Buffer::empty(Rect::new(0, 0, 3, 1));
            finish_on(&mut page, light);
            assert!(page.content.iter().all(|c| c.bg == behind), "{light:?}");
        }
    }

    #[test]
    fn the_clock_is_looked_at_again_as_the_minute_changes() {
        use std::time::Duration;
        let at = |ms| minute(Duration::from_millis(ms));
        assert_eq!(at(0), (0, Duration::from_secs(60)));
        assert_eq!(at(59_999), (0, Duration::from_millis(1)));
        assert_eq!(at(60_000), (1, Duration::from_secs(60)));
        assert_eq!(at(1_798_761_642_500).1, Duration::from_millis(17_500));
    }
}
