//! The home screen: one frame with a box to paste a link in, what there is to
//! say about the last thing that was pasted, and the newest transcripts.

use std::time::Duration;

use anyhow::Result;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind};
use ratatui::style::{Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::{DefaultTerminal, Frame};

use crate::dates::Day;
use crate::field::{Edit, Field, Look};
use crate::history::Listed;
use crate::look::{ENTER, MUTED, RED, boxed, capped, fitted, keys_on_edge, row};
use crate::progress::CROSS;
use crate::typing::{Run, right_behind, typed};
use crate::{HERE, Plain, cleanup, text, viewer};

pub const HEADING: &str = "Get the words from a video";
const PLACEHOLDER: &str = "Paste a video link here";

/// How many of the newest transcripts are shown.
pub const RECENT: usize = 5;

/// What's said under the box.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Under {
    Nothing,
    /// What the link is, in a line: a search page, a private video.
    Answer(String),
    /// Something went wrong, so how to report it as well.
    Failure(String),
    /// Not a problem.
    Note(String),
}

/// What a key asks for.
#[derive(Debug, PartialEq, Eq)]
enum Act {
    Nothing,
    Go,
    /// A transcript, by its place in Recent.
    Open(usize),
    History,
    Quit,
}

/// What was asked for.
#[derive(Debug, PartialEq, Eq)]
pub enum Asked {
    /// What's in the box.
    Link(String),
    /// A transcript from Recent.
    Open(i64),
    History,
    Quit,
}

/// A row of Recent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Chosen {
    One(usize),
    /// The way to the rest.
    History,
}

/// The newest transcripts, and how many there are altogether.
#[derive(Default)]
pub struct Recent {
    pub rows: Vec<Listed>,
    pub count: usize,
    pub today: Option<Day>,
}

pub struct Home {
    field: Field,
    under: Under,
    /// Read while looking for the rest of a paste, but not part of it.
    next: Option<Event>,
    recent: Recent,
    /// What's chosen in Recent. None while typing goes in the box.
    chosen: Option<Chosen>,
    /// How many transcripts there was room to show.
    shown: usize,
}

impl Home {
    pub fn new() -> Home {
        Home {
            field: Field::new(),
            under: Under::Nothing,
            next: None,
            recent: Recent::default(),
            chosen: None,
            shown: 0,
        }
    }

    /// Empty the box, with nothing under it.
    pub fn clear(&mut self) {
        self.field.clear();
        self.under = Under::Nothing;
        self.chosen = None;
    }

    /// Something is being started, so the home screen isn't what comes next.
    /// A key pressed right behind Enter was meant for that, and is returned.
    pub fn leave(&mut self) -> Option<Event> {
        self.next.take().filter(|e| matches!(e, Event::Key(_)))
    }

    /// There turned out to be no video to start. A key meant for it isn't for
    /// here (Esc would clear the answer before it's been read), but a paste
    /// is, and Ctrl-C is for wherever it lands.
    fn drop_what_was_for_a_video(&mut self) {
        self.next
            .take_if(|e| matches!(e, Event::Key(k) if !viewer::is_ctrl_c(k)));
    }

    /// Under the box: a plain answer. What's in the box stays, to be put right.
    pub fn answer(&mut self, answer: &str) {
        self.under = Under::Answer(answer.to_string());
    }

    /// Under the box: either of those, whichever it is.
    pub fn went_wrong(&mut self, e: &anyhow::Error) {
        let what = format!("{e:#}");
        if e.downcast_ref::<Plain>().is_some() {
            self.answer(&what);
        } else {
            self.failure(&what);
        }
    }

    /// Under the box: something went wrong. What's in the box stays.
    fn failure(&mut self, what: &str) {
        self.under = Under::Failure(what.to_string());
    }

    /// An empty box, with a quiet note under it.
    pub fn note(&mut self, note: &str) {
        self.clear();
        self.under = Under::Note(note.to_string());
    }

    /// What Recent shows from now on. The same row stays chosen, if it's there.
    pub fn show_recent(&mut self, recent: Recent) {
        // It may not be where it was, if another has been saved elsewhere.
        if let Some(Chosen::One(at)) = &mut self.chosen
            && let Some(was) = self.recent.rows.get(*at)
            && let Some(now) = recent.rows.iter().position(|r| r.id == was.id)
        {
            *at = now;
        }
        self.recent = recent;
        if self.recent.rows.is_empty() {
            self.chosen = None;
        }
    }

    /// Show the home screen until something's asked for.
    pub fn ask(&mut self, terminal: &mut DefaultTerminal) -> Result<Asked> {
        self.field.touch();
        self.drop_what_was_for_a_video();
        loop {
            let cursor = self.field.blink();
            cleanup::on_screen(|| terminal.draw(|f| self.draw(f, cursor)))?;
            let event = match self.next.take() {
                Some(event) => event,
                None if event::poll(Duration::from_millis(250))? => event::read()?,
                None => continue,
            };
            match self.take(event, &mut right_behind) {
                Act::Nothing => {}
                Act::Go => return Ok(Asked::Link(self.field.text().to_string())),
                // Ctrl-C came right behind, so that's what's wanted.
                Act::Open(_) | Act::History if self.quitting() => return Ok(Asked::Quit),
                Act::Open(at) => {
                    if let Some(row) = self.recent.rows.get(at) {
                        return Ok(Asked::Open(row.id));
                    }
                }
                Act::History => return Ok(Asked::History),
                Act::Quit => return Ok(Asked::Quit),
            }
        }
    }

    fn quitting(&self) -> bool {
        matches!(&self.next, Some(Event::Key(k)) if viewer::is_ctrl_c(k))
    }

    /// `behind` gives the event that follows within a time, if one does.
    fn take(&mut self, event: Event, behind: &mut impl FnMut(Duration) -> Option<Event>) -> Act {
        match event {
            Event::Paste(pasted) => {
                self.paste(&pasted);
                Act::Nothing
            }
            Event::Key(k) if k.kind == KeyEventKind::Press => match typed(&k) {
                Some(first) => {
                    let run = Run::from(first, behind);
                    self.type_in(run)
                }
                None => self.key(&k),
            },
            _ => Act::Nothing,
        }
    }

    /// Take in what's typed, and Enter.
    fn type_in(&mut self, run: Run) -> Act {
        if run.next.is_some() {
            self.next = run.next.clone();
        }
        if run.is_a_link() {
            self.paste(&run.words);
        } else if let Some(at) = self.chosen {
            return if !run.words.is_empty() && run.words.chars().all(|c| c == 'q') {
                Act::Quit
            } else if !run.enter {
                Act::Nothing
            } else {
                match at {
                    Chosen::One(at) => Act::Open(at),
                    Chosen::History => Act::History,
                }
            };
        } else {
            self.insert(&run.words);
        }
        if run.enter && !self.field.text().trim().is_empty() {
            Act::Go
        } else {
            Act::Nothing
        }
    }

    /// Any other key.
    fn key(&mut self, k: &KeyEvent) -> Act {
        if viewer::is_ctrl_c(k) {
            return Act::Quit;
        }
        if let Some(at) = self.chosen {
            let last = self.shown.saturating_sub(1);
            self.chosen = match (k.code, at) {
                (KeyCode::Up, Chosen::One(0)) => None,
                (KeyCode::Up, Chosen::One(at)) => Some(Chosen::One(at - 1)),
                (KeyCode::Up, Chosen::History) => Some(Chosen::One(last)),
                (KeyCode::Down, Chosen::One(at)) if at < last => Some(Chosen::One(at + 1)),
                (KeyCode::Down | KeyCode::End, _) => Some(Chosen::History),
                (KeyCode::Home, _) => Some(Chosen::One(0)),
                (KeyCode::Esc | KeyCode::Backspace, _) => None,
                _ => Some(at),
            };
            self.field.touch();
            return Act::Nothing;
        }
        match k.code {
            KeyCode::Esc if self.field.is_empty() => return Act::Quit,
            KeyCode::Esc => self.clear(),
            KeyCode::Down if self.shown > 0 => self.chosen = Some(Chosen::One(0)),
            _ => {
                if self.field.key(k) == Edit::Changed {
                    self.under = Under::Nothing;
                }
            }
        }
        Act::Nothing
    }

    /// A whole paste, which is for the box wherever it lands. What's in there
    /// has been answered if something's said under it, so then a paste takes
    /// its place: joined on, it would only be answered the same way again.
    fn paste(&mut self, pasted: &str) {
        self.chosen = None;
        if self.under != Under::Nothing {
            self.clear();
        }
        self.insert(pasted.trim());
    }

    fn insert(&mut self, words: &str) {
        if self.field.insert(words) {
            self.under = Under::Nothing;
        }
    }

    /// `cursor`: whether it's showing just now, as it blinks.
    fn draw(&mut self, f: &mut Frame, cursor: bool) {
        let area = capped(f.area());
        let width = area.width.saturating_sub(4).max(10) as usize;
        let field = Look {
            label: "",
            placeholder: PLACEHOLDER,
            key: Some(ENTER),
            focus: self.chosen.is_none().then_some(cursor),
        };
        let field = self.field.lines(width, &field);
        // The box and the frame's own edges always show. On a short screen
        // what goes first is Recent, from its end, then the heading, then the
        // end of a long message.
        let mut room = (area.height as usize).saturating_sub(2 + field.len());
        let mut under = self.under_lines(width);
        under.truncate(room);
        room -= under.len();
        let mut spare = |lines: usize| {
            let fits = room >= lines;
            room -= if fits { lines } else { 0 };
            fits
        };
        let under_gap = !under.is_empty() && spare(1);
        let heading = spare(2);
        let mut lines = Vec::new();
        if heading {
            lines.extend([Line::from(HEADING).bold(), Line::default()]);
        }
        lines.extend(field);
        if under_gap {
            lines.push(Line::default());
        }
        lines.extend(under);
        lines.extend(self.recent_lines(width, room));
        let keys: &[(&str, &str)] = match self.chosen {
            Some(_) => &[("↑↓", "Choose"), (ENTER, "Open"), ("Esc", "Back")],
            None if self.shown > 0 => &[(ENTER, "Go"), ("↓", "Recent"), ("Esc", "Quit")],
            None => &[(ENTER, "Go"), ("Esc", "Quit")],
        };
        let frame = boxed("TRANSCLIP", None).title_bottom(keys_on_edge(keys));
        fitted(f, area, frame, lines);
    }

    /// The newest transcripts, as many as there's room for, with the way to
    /// the rest. Remembers how many that was.
    fn recent_lines(&mut self, width: usize, room: usize) -> Vec<Line<'static>> {
        // A gap, what they are, at least one, and the way to the rest.
        self.shown = self.recent.rows.len().min(room.saturating_sub(3));
        let Some(today) = self.recent.today.filter(|_| self.shown > 0) else {
            self.shown = 0;
            self.chosen = None;
            return Vec::new();
        };
        // One there's no longer room for gives way to the last there is.
        if let Some(Chosen::One(at)) = &mut self.chosen {
            *at = (*at).min(self.shown - 1);
        }
        let mut spare = room - 3 - self.shown;
        let muted = |words: String| Line::from(words).fg(MUTED);
        let mut lines = vec![Line::default(), muted(format!("Recent, on {HERE}"))];
        if spare > 0 {
            lines.push(Line::default());
            spare -= 1;
        }
        let rows = &self.recent.rows[..self.shown];
        let when: Vec<String> = rows.iter().map(|r| r.when.day.short(today)).collect();
        let chosen = self.chosen;
        lines.extend(transcripts(rows, &when, width).into_iter().enumerate().map(
            |(i, (words, right))| {
                row(
                    TICKED,
                    &words,
                    &right,
                    width,
                    chosen == Some(Chosen::One(i)),
                )
            },
        ));
        let all = match self.recent.count {
            1 => "1 transcript in History".to_string(),
            n => format!("All {} transcripts in History", text::thousands(n)),
        };
        let chosen = self.chosen == Some(Chosen::History);
        lines.push(row("  › ", &all, "", width, chosen));
        let hint = "↓ to pick a recent one or see them all.";
        if spare >= 2 && width >= hint.chars().count() {
            lines.extend([Line::default(), muted(hint.into())]);
        }
        lines
    }

    fn under_lines(&self, width: usize) -> Vec<Line<'static>> {
        let (mark, words) = match &self.under {
            Under::Nothing => return Vec::new(),
            Under::Answer(words) | Under::Failure(words) => {
                (Span::styled(CROSS, Style::new().fg(RED)), words)
            }
            Under::Note(words) => (Span::raw("•"), words),
        };
        // Messages from yt-dlp have a word of advice on a line of its own.
        let words = text::strip_controls(words);
        // Only at spaces, so that an address stays whole where it can.
        let wrap = textwrap::Options::new(width.saturating_sub(2).max(8))
            .word_separator(textwrap::WordSeparator::AsciiSpace);
        let wrapped: Vec<String> = words
            .lines()
            .flat_map(|l| textwrap::wrap(l.trim(), wrap.clone()))
            .map(|l| l.into_owned())
            .collect();
        let mut out: Vec<Line<'static>> = Vec::new();
        for (i, line) in wrapped.into_iter().enumerate() {
            let first = if i == 0 { mark.clone() } else { Span::raw(" ") };
            out.push(Line::from(vec![first, Span::raw(format!(" {line}"))]));
        }
        if matches!(self.under, Under::Note(_)) {
            return out.into_iter().map(|l| l.fg(MUTED)).collect();
        }
        if matches!(self.under, Under::Failure(_)) {
            let report = crate::report_it();
            let report = textwrap::wrap(&report, wrap);
            out.extend(
                report
                    .into_iter()
                    .map(|l| Line::from(format!("  {l}")).fg(MUTED)),
            );
        }
        out
    }
}

/// In front of a transcript in a list.
pub const TICKED: &str = concat!("  ", tick!(), " ");

/// What each transcript's row says: its title, and what's on the right. `when`
/// says when each was made. A narrow screen leaves out how many words.
pub fn transcripts(rows: &[Listed], when: &[String], width: usize) -> Vec<(String, String)> {
    let words = |r: &Listed| match r.words {
        1 => "1 word ".to_string(),
        n => format!("{} words", text::thousands(n)),
    };
    let widest = rows.iter().map(|r| words(r).len()).max().unwrap_or(0);
    let late = when.iter().map(|w| w.len()).max().unwrap_or(0);
    let with_words = width >= 45;
    rows.iter()
        .zip(when)
        .map(|(r, when)| {
            let right = if with_words {
                format!("  {:>widest$}  {when:>late$} ", words(r))
            } else {
                format!("  {when:>late$} ")
            };
            (shown_title(r), right)
        })
        .collect()
}

/// A transcript's title as a list shows it: with where the video is from,
/// unless that's YouTube, or isn't known.
pub fn shown_title(r: &Listed) -> String {
    if r.site.is_youtube() || r.site.name().is_empty() {
        r.title.clone()
    } else {
        format!("{} · {}", r.title, r.site.name())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::KeyModifiers;

    fn press(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn nothing_behind(_: Duration) -> Option<Event> {
        None
    }

    fn with(text: &str) -> Home {
        let mut home = Home::new();
        home.paste(text);
        home
    }

    fn keys(home: &mut Home, s: &str) {
        for c in s.chars() {
            let act = home.take(press(KeyCode::Char(c)), &mut nothing_behind);
            assert_eq!(act, Act::Nothing);
        }
    }

    /// The screen, row by row, with the cursor showing.
    fn rows(home: &mut Home, w: u16, h: u16) -> Vec<String> {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| home.draw(f, true)).unwrap();
        let buf = term.backend().buffer();
        (0..h)
            .map(|y| {
                (0..w)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect()
    }

    /// Just the frame: the rows down to its bottom edge.
    fn frame(home: &mut Home, w: u16, h: u16) -> Vec<String> {
        let mut rows = rows(home, w, h);
        let last = rows.iter().rposition(|r| r.contains('╰')).unwrap();
        assert!(rows[last + 1..].iter().all(|r| r.trim().is_empty()));
        rows.truncate(last + 1);
        rows
    }

    #[cfg(not(windows))]
    #[test]
    fn the_home_screen_at_phone_width() {
        let want = [
            "╭─ TRANSCLIP ─────────────────────────────────────────────╮",
            "│ Get the words from a video                              │",
            "│                                                         │",
            "│ ╭─────────────────────────────────────────────────────╮ │",
            "│ │  Paste a video link here                          ⏎ │ │",
            "│ ╰─────────────────────────────────────────────────────╯ │",
            "╰─ ⏎  Go   Esc  Quit ─────────────────────────────────────╯",
        ];
        assert_eq!(frame(&mut Home::new(), 59, 30), want);
    }

    #[test]
    fn the_home_screen_fits_its_contents_at_any_width() {
        for w in [100, 59, 45, 30] {
            let rows = frame(&mut Home::new(), w, 30);
            assert_eq!(rows.len(), 7, "{rows:#?}");
            for want in ["TRANSCLIP", HEADING, "Paste a video", "Go", "Quit"] {
                assert!(
                    rows.iter().any(|r| r.contains(want)) || w < 45,
                    "missing {want:?} in:\n{rows:#?}"
                );
            }
        }
    }

    #[test]
    fn a_wide_window_keeps_a_readable_width_in_the_middle() {
        let rows = frame(&mut Home::new(), 200, 30);
        assert!(rows[0].starts_with(&format!("{}╭", " ".repeat(50))));
        assert_eq!(rows[0].trim().chars().count(), 100);
    }

    #[cfg(not(windows))]
    #[test]
    fn a_plain_answer_is_one_line_under_the_box_which_keeps_its_text() {
        let mut home = with("https://www.youtube.com/results?search_query=a");
        home.answer("That's a hashtag page, not a video.");
        let want = [
            "╭─ TRANSCLIP ─────────────────────────────────────────────╮",
            "│ Get the words from a video                              │",
            "│                                                         │",
            "│ ╭─────────────────────────────────────────────────────╮ │",
            "│ │ https://www.youtube.com/results?search_query=a    ⏎ │ │",
            "│ ╰─────────────────────────────────────────────────────╯ │",
            "│                                                         │",
            "│ ✗ That's a hashtag page, not a video.                   │",
            "╰─ ⏎  Go   Esc  Quit ─────────────────────────────────────╯",
        ];
        assert_eq!(frame(&mut home, 59, 30), want);
        // All on one line where there's room for it.
        home.answer("That's a YouTube search page, not a video. Paste a link to one video.");
        let rows = frame(&mut home, 100, 30);
        assert!(
            rows.iter()
                .any(|r| r.contains("not a video. Paste a link to one video.")),
            "{rows:#?}"
        );
        assert!(!rows.iter().any(|r| r.contains("--report")), "{rows:#?}");
    }

    #[cfg(not(windows))]
    #[test]
    fn a_long_answer_is_shown_whole_on_a_phone() {
        let mut home = with("https://youtu.be/abc123XYZ_0");
        home.answer(
            "This video isn't available to Transclip. It may have been removed, restricted, or require signing in to YouTube.",
        );
        let want = [
            "│ ✗ This video isn't available to Transclip. It may have  │",
            "│   been removed, restricted, or require signing in to    │",
            "│   YouTube.                                              │",
        ];
        let rows = frame(&mut home, 59, 30);
        let at = rows.iter().position(|r| r.contains("✗")).unwrap();
        assert_eq!(rows[at..at + 3], want);
        assert!(rows[at + 3].contains("Quit"), "{rows:#?}");
    }

    #[test]
    fn a_failure_also_says_how_to_report_it() {
        let mut home = with("https://youtu.be/abc123XYZ_0");
        home.failure("yt-dlp couldn't read that link: it broke\n  Try updating it: brew upgrade");
        for w in [59, 100] {
            let all = frame(&mut home, w, 30).join("\n");
            for want in [
                "it broke",
                "Try updating",
                "--report",
                // Whole, so it can be tapped.
                crate::report::NEW_ISSUE,
                "youtu.be/abc123XYZ_0",
            ] {
                assert!(all.contains(want), "missing {want:?} in:\n{all}");
            }
        }
    }

    #[test]
    fn a_short_screen_keeps_the_box_and_the_keys() {
        let mut home = with("https://youtu.be/abc123XYZ_0");
        home.failure(&"a long message ".repeat(40));
        for h in 5..14 {
            let rows = rows(&mut home, 59, h);
            let all = rows.join("\n");
            assert!(all.contains("youtu.be/abc123XYZ_0"), "{all}");
            assert!(rows.last().unwrap().contains("Quit"), "{all}");
        }
    }

    #[test]
    fn a_stopped_video_leaves_an_empty_box_and_a_quiet_note() {
        let mut home = with("https://youtu.be/abc123XYZ_0");
        home.note("Stopped. Nothing was kept from that video.");
        let all = frame(&mut home, 59, 30).join("\n");
        assert!(all.contains("• Stopped. Nothing was kept from that video."));
        assert!(all.contains(PLACEHOLDER), "{all}");
        assert!(!all.contains(CROSS), "{all}");
    }

    #[test]
    fn esc_clears_the_box_then_quits() {
        let mut home = with("https://youtu.be/abc123XYZ_0");
        home.answer("That video is private.");
        assert_eq!(
            home.take(press(KeyCode::Esc), &mut nothing_behind),
            Act::Nothing
        );
        assert_eq!(home.field.text(), "");
        assert_eq!(home.under, Under::Nothing);
        assert_eq!(
            home.take(press(KeyCode::Esc), &mut nothing_behind),
            Act::Quit
        );
    }

    #[test]
    fn q_and_backspace_in_the_box_are_typing() {
        let mut home = Home::new();
        keys(&mut home, "qq");
        assert_eq!(home.field.text(), "qq");
        let back = || press(KeyCode::Backspace);
        assert_eq!(home.take(back(), &mut nothing_behind), Act::Nothing);
        assert_eq!(home.field.text(), "q");
        // In an empty box too: it never quits.
        for _ in 0..3 {
            assert_eq!(home.take(back(), &mut nothing_behind), Act::Nothing);
        }
        assert_eq!(home.field.text(), "");
    }

    #[test]
    fn enter_goes_only_with_something_in_the_box() {
        let enter = || press(KeyCode::Enter);
        let mut home = Home::new();
        assert_eq!(home.take(enter(), &mut nothing_behind), Act::Nothing);
        keys(&mut home, "  ");
        assert_eq!(home.take(enter(), &mut nothing_behind), Act::Nothing);
        let mut home = with("https://youtu.be/abc123XYZ_0");
        assert_eq!(home.take(enter(), &mut nothing_behind), Act::Go);
        assert_eq!(home.field.text(), "https://youtu.be/abc123XYZ_0");
    }

    #[test]
    fn ctrl_c_quits_and_other_commands_are_not_typed() {
        let with_held = |c, held| Event::Key(KeyEvent::new(KeyCode::Char(c), held));
        let mut home = with("https://youtu.be/abc123XYZ_0");
        for (c, held) in [('a', KeyModifiers::CONTROL), ('b', KeyModifiers::ALT)] {
            let act = home.take(with_held(c, held), &mut nothing_behind);
            assert_eq!(act, Act::Nothing);
        }
        assert_eq!(home.field.text(), "https://youtu.be/abc123XYZ_0");
        // AltGr on Windows.
        let alt_gr = KeyModifiers::CONTROL | KeyModifiers::ALT;
        home.take(with_held('@', alt_gr), &mut nothing_behind);
        assert!(home.field.text().ends_with('@'));
        let ctrl_c = with_held('c', KeyModifiers::CONTROL);
        assert_eq!(home.take(ctrl_c, &mut nothing_behind), Act::Quit);
    }

    #[test]
    fn a_pasted_block_arrives_as_one_and_does_not_start() {
        let mut home = Home::new();
        let pasted = Event::Paste("\nCheck this out\r\nhttps://youtu.be/abc123XYZ_0\n".into());
        assert_eq!(home.take(pasted, &mut nothing_behind), Act::Nothing);
        assert_eq!(
            home.field.text(),
            "Check this out  https://youtu.be/abc123XYZ_0"
        );
        assert_eq!(
            crate::links::read(home.field.text()).as_deref(),
            Ok("https://youtu.be/abc123XYZ_0")
        );
    }

    /// As on Windows: every key at once, with the line break as Enter.
    #[test]
    fn a_paste_that_comes_as_key_presses_does_not_start_half_way() {
        let mut events: std::collections::VecDeque<Event> = "Look at this\nhttps://youtu.be/abc"
            .chars()
            .map(|c| match c {
                '\n' => press(KeyCode::Enter),
                c => press(KeyCode::Char(c)),
            })
            .collect();
        let first = events.pop_front().unwrap();
        let mut home = Home::new();
        let act = home.take(first, &mut |_| events.pop_front());
        assert_eq!(act, Act::Nothing);
        assert_eq!(home.field.text(), "Look at this https://youtu.be/abc");
        // One at the very end is Enter, as it was at the old prompt.
        let mut events: std::collections::VecDeque<Event> =
            [press(KeyCode::Char('x')), press(KeyCode::Enter)].into();
        let first = events.pop_front().unwrap();
        assert_eq!(home.take(first, &mut |_| events.pop_front()), Act::Go);
    }

    #[test]
    fn a_key_behind_the_typing_is_kept_for_next() {
        let mut events: std::collections::VecDeque<Event> = [press(KeyCode::Esc)].into();
        let mut home = Home::new();
        home.take(press(KeyCode::Char('x')), &mut |_| events.pop_front());
        assert_eq!(home.field.text(), "x");
        assert_eq!(home.next, Some(press(KeyCode::Esc)));
    }

    #[test]
    fn a_paste_replaces_what_has_been_answered() {
        let mut home = with("https://www.youtube.com/results?search_query=bridges");
        home.answer("That's a YouTube search page, not a video.");
        home.take(
            Event::Paste("https://youtu.be/abc123XYZ_0".into()),
            &mut nothing_behind,
        );
        assert_eq!(home.field.text(), "https://youtu.be/abc123XYZ_0");
        assert_eq!(home.under, Under::Nothing);
        // But typing puts right what's there.
        home.answer("That video has been removed.");
        keys(&mut home, "1");
        assert_eq!(home.field.text(), "https://youtu.be/abc123XYZ_01");
        assert_eq!(home.under, Under::Nothing);
    }

    /// All at once, as over a connection that stalled, or from dictation.
    fn at_once(home: &mut Home, s: &str) -> Act {
        let mut events: std::collections::VecDeque<Event> =
            s.chars().map(|c| press(KeyCode::Char(c))).collect();
        let first = events.pop_front().unwrap();
        home.take(first, &mut |_| events.pop_front())
    }

    #[test]
    fn letters_that_arrive_together_are_typing_unless_there_is_a_link_in_them() {
        let mut home = with("https://youtu.be/");
        home.answer("There's no video in that link.");
        assert_eq!(at_once(&mut home, "abc123XYZ_0"), Act::Nothing);
        assert_eq!(home.field.text(), "https://youtu.be/abc123XYZ_0");
        // A link takes the place of one that's been answered.
        home.answer("That video has been removed.");
        at_once(&mut home, "https://youtu.be/def456UVW_1");
        assert_eq!(home.field.text(), "https://youtu.be/def456UVW_1");
    }

    /// A key meant for what Enter starts.
    #[test]
    fn a_stop_key_right_behind_enter_is_kept_for_the_video() {
        let ctrl_c = Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
        for stop in [press(KeyCode::Esc), ctrl_c.clone()] {
            let mut home = with("https://youtu.be/abc123XYZ_0");
            let mut behind = Some(stop.clone());
            let go = home.take(press(KeyCode::Enter), &mut |_| behind.take());
            assert_eq!(go, Act::Go);
            // A video starts, so it's for that, and only that.
            assert_eq!(home.leave(), Some(stop));
            assert_eq!(home.next, None);
        }
        // A paste isn't meant for a video.
        let mut home = with("https://youtu.be/abc123XYZ_0");
        home.next = Some(Event::Paste("words".into()));
        assert_eq!(home.leave(), None);
        // No video started. Esc would clear the answer before it's been read,
        // but Ctrl-C still quits, and a paste still goes in the box.
        for (next, kept) in [
            (press(KeyCode::Esc), false),
            (press(KeyCode::Down), false),
            (ctrl_c, true),
            (Event::Paste("words".into()), true),
        ] {
            home.next = Some(next);
            home.drop_what_was_for_a_video();
            assert_eq!(home.next.is_some(), kept);
        }
    }

    #[test]
    fn typing_goes_where_the_cursor_is() {
        let mut home = with("héllo");
        for code in [KeyCode::Home, KeyCode::Right, KeyCode::Delete] {
            home.take(press(code), &mut nothing_behind);
        }
        keys(&mut home, "e");
        assert_eq!(home.field.text(), "hello");
        for code in [KeyCode::End, KeyCode::Left, KeyCode::Backspace] {
            home.take(press(code), &mut nothing_behind);
        }
        assert_eq!(home.field.text(), "helo");
        // Past either end changes nothing.
        for code in [KeyCode::Home, KeyCode::Left, KeyCode::End, KeyCode::Right] {
            home.take(press(code), &mut nothing_behind);
        }
        keys(&mut home, "!");
        assert_eq!(home.field.text(), "helo!");
    }

    fn recent(titles: &[(&str, usize, &str)]) -> Recent {
        let at = |s: &str| crate::dates::When::read(s).unwrap();
        Recent {
            rows: titles
                .iter()
                .enumerate()
                .map(|(i, (title, words, when))| Listed {
                    id: i as i64 + 10,
                    title: (*title).into(),
                    words: *words,
                    when: at(when),
                    site: crate::platform::Site::Known(crate::platform::Platform::YouTube),
                })
                .collect(),
            count: 142,
            today: Some(at("2026-11-23 16:00").day),
        }
    }

    fn five() -> Recent {
        recent(&[
            ("How bridges hold themselves up", 2277, "2026-11-23 15:02"),
            ("Google's Neon is wild...", 2881, "2026-11-23 09:40"),
            (
                "The bridge that tore itself apart in the wind",
                3104,
                "2026-11-21 20:31",
            ),
            ("Why suspension bridges sway", 1940, "2026-11-21 18:12"),
            (
                "Arches: the oldest trick in the book",
                355,
                "2026-11-14 10:00",
            ),
        ])
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn recent_is_under_the_box() {
        let mut home = Home::new();
        home.show_recent(five());
        let want = [
            "╭─ TRANSCLIP ─────────────────────────────────────────────╮",
            "│ Get the words from a video                              │",
            "│                                                         │",
            "│ ╭─────────────────────────────────────────────────────╮ │",
            "│ │  Paste a video link here                          ⏎ │ │",
            "│ ╰─────────────────────────────────────────────────────╯ │",
            "│                                                         │",
            "│ Recent, on this Mac                                     │",
            "│                                                         │",
            "│   ✓ How bridges hold themselves…   2,277 words   today  │",
            "│   ✓ Google's Neon is wild...       2,881 words   today  │",
            "│   ✓ The bridge that tore itself…   3,104 words     Sat  │",
            "│   ✓ Why suspension bridges sway    1,940 words     Sat  │",
            "│   ✓ Arches: the oldest trick in…     355 words  14 Nov  │",
            "│   › All 142 transcripts in History                      │",
            "│                                                         │",
            "│ ↓ to pick a recent one or see them all.                 │",
            "╰─ ⏎  Go   ↓  Recent   Esc  Quit ─────────────────────────╯",
        ];
        assert_eq!(frame(&mut home, 59, 30), want);
        // With no older dates, a title has all the room in the mock-up.
        home.show_recent(recent(&[(
            "How bridges hold themselves up",
            2277,
            "2026-11-23 15:02",
        )]));
        let all = frame(&mut home, 59, 30).join("\n");
        let row = "│   ✓ How bridges hold themselves up  2,277 words  today  │";
        assert!(all.contains(row), "{all}");
        // What's said about the last thing pasted comes first.
        home.answer("That video is private.");
        let rows = frame(&mut home, 59, 30);
        let at = |words: &str| rows.iter().position(|r| r.contains(words)).unwrap();
        assert!(at("That video is private.") < at("Recent, on"));
    }

    #[test]
    fn with_nothing_kept_there_is_no_recent() {
        let mut home = Home::new();
        home.show_recent(Recent::default());
        assert_eq!(frame(&mut home, 59, 30).len(), 7);
        assert_eq!(home.key(&KeyCode::Down.into()), Act::Nothing);
        assert_eq!(home.chosen, None);
    }

    #[test]
    fn one_transcript_is_not_called_all_of_them() {
        let mut home = Home::new();
        home.show_recent(Recent {
            count: 1,
            ..recent(&[("One", 1, "2026-11-23 15:02")])
        });
        let all = frame(&mut home, 59, 30).join("\n");
        assert!(all.contains("› 1 transcript in History"), "{all}");
    }

    /// Which row is a bar right across, if one is.
    fn bar(home: &mut Home, w: u16, h: u16) -> Option<String> {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| home.draw(f, true)).unwrap();
        let buf = term.backend().buffer();
        let lit = |x, y| buf[(x, y)].bg == crate::look::GREEN;
        (0..h)
            .find(|y| (2..w - 2).all(|x| lit(x, *y)))
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect())
    }

    #[test]
    fn down_goes_into_recent_and_up_comes_back() {
        let mut home = Home::new();
        home.show_recent(five());
        let press = |home: &mut Home, code: KeyCode| home.take(press(code), &mut nothing_behind);
        assert_eq!(bar(&mut home, 59, 30), None);
        press(&mut home, KeyCode::Down);
        assert!(bar(&mut home, 59, 30).unwrap().contains("How bridges"));
        assert_eq!(press(&mut home, KeyCode::Enter), Act::Open(0));
        let all = frame(&mut home, 59, 30).join("\n");
        assert!(all.contains("Open   Esc  Back"), "{all}");
        press(&mut home, KeyCode::Up);
        assert_eq!(bar(&mut home, 59, 30), None);

        // Down to the last, which is all of them, and no further.
        for _ in 0..9 {
            press(&mut home, KeyCode::Down);
        }
        assert!(bar(&mut home, 59, 30).unwrap().contains("All 142"));
        assert_eq!(press(&mut home, KeyCode::Enter), Act::History);
        press(&mut home, KeyCode::Up);
        assert_eq!(press(&mut home, KeyCode::Enter), Act::Open(4));

        // Esc goes back a step, and only then quits.
        for back in [KeyCode::Esc, KeyCode::Backspace] {
            home.chosen = Some(Chosen::One(3));
            assert_eq!(press(&mut home, back), Act::Nothing);
            assert_eq!(home.chosen, None);
        }
        assert_eq!(press(&mut home, KeyCode::Esc), Act::Quit);
    }

    #[test]
    fn in_recent_q_quits_and_a_paste_goes_in_the_box() {
        let mut home = Home::new();
        home.show_recent(five());
        frame(&mut home, 59, 30);
        home.key(&KeyCode::Down.into());
        // Nothing else that's typed does anything.
        keys(&mut home, "xyz");
        assert_eq!(at_once(&mut home, "quickly"), Act::Nothing);
        assert_eq!(home.field.text(), "");
        assert_eq!(home.chosen, Some(Chosen::One(0)));
        let q = home.take(press(KeyCode::Char('q')), &mut nothing_behind);
        assert_eq!(q, Act::Quit);
        let link = "https://youtu.be/abc123XYZ_0";
        home.take(Event::Paste(link.into()), &mut nothing_behind);
        assert_eq!((home.field.text(), home.chosen), (link, None));
        // However it arrives.
        home.clear();
        home.chosen = Some(Chosen::One(2));
        at_once(&mut home, link);
        assert_eq!((home.field.text(), home.chosen), (link, None));
        // Esc on the way back leaves what's in the box alone.
        home.key(&KeyCode::Down.into());
        home.key(&KeyCode::Esc.into());
        assert_eq!((home.field.text(), home.chosen), (link, None));
    }

    #[test]
    fn recent_is_the_same_place_to_come_back_to() {
        let mut home = Home::new();
        home.show_recent(five());
        frame(&mut home, 59, 30);
        home.chosen = Some(Chosen::One(3));
        home.show_recent(five());
        frame(&mut home, 59, 30);
        assert_eq!(home.chosen, Some(Chosen::One(3)));
        // One fewer, as when that one was deleted.
        let mut fewer = five();
        fewer.rows.pop();
        home.chosen = Some(Chosen::One(4));
        home.show_recent(fewer);
        frame(&mut home, 59, 30);
        assert_eq!(home.chosen, Some(Chosen::One(3)));
        // History stays chosen, however many there are above it.
        home.chosen = Some(Chosen::History);
        let mut shown = Vec::new();
        for h in [12, 30, 11, 40] {
            frame(&mut home, 59, h);
            assert_eq!(home.chosen, Some(Chosen::History));
            shown.push(home.shown);
            assert!(bar(&mut home, 59, h).unwrap().contains("All 142"));
            let go = home.take(press(KeyCode::Enter), &mut nothing_behind);
            assert_eq!(go, Act::History);
        }
        assert!(shown[0] < shown[1] && shown[2] < shown[3], "{shown:?}");
        // And one that's still shown stays chosen when there's more room.
        frame(&mut home, 59, 12);
        home.chosen = Some(Chosen::One(1));
        frame(&mut home, 59, 30);
        assert_eq!(home.chosen, Some(Chosen::One(1)));
        home.show_recent(Recent::default());
        assert_eq!(home.chosen, None);
    }

    #[test]
    fn the_same_transcript_stays_chosen_when_another_is_saved_elsewhere() {
        let mut home = Home::new();
        home.show_recent(five());
        frame(&mut home, 59, 30);
        home.chosen = Some(Chosen::One(1));
        let mut more = five();
        more.rows.insert(
            0,
            Listed {
                id: 99,
                title: "A newer one".into(),
                ..more.rows[0].clone()
            },
        );
        more.rows.pop();
        home.show_recent(more);
        frame(&mut home, 59, 30);
        assert_eq!(home.chosen, Some(Chosen::One(2)));
        assert!(bar(&mut home, 59, 30).unwrap().contains("Google's Neon"));
        // One that has gone leaves the place it had.
        home.show_recent(Recent {
            rows: five().rows.split_off(2),
            ..five()
        });
        frame(&mut home, 59, 30);
        assert_eq!(home.chosen, Some(Chosen::One(2)));
    }

    #[test]
    fn ctrl_c_right_behind_enter_in_recent_quits() {
        let mut home = Home::new();
        home.show_recent(five());
        frame(&mut home, 59, 30);
        home.chosen = Some(Chosen::One(0));
        let ctrl_c = Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
        let mut behind = Some(ctrl_c);
        let act = home.take(press(KeyCode::Enter), &mut |_| behind.take());
        assert_eq!(act, Act::Open(0));
        assert!(home.quitting());
        home.next = Some(press(KeyCode::Esc));
        assert!(!home.quitting());
    }

    #[test]
    fn a_short_screen_shows_as_much_of_recent_as_fits() {
        for said in [None, Some("a long message ".repeat(20))] {
            let mut home = Home::new();
            home.show_recent(five());
            if let Some(said) = &said {
                home.failure(said);
            }
            for w in [30, 45, 59, 100] {
                for h in 5..34 {
                    let all = rows(&mut home, w, h);
                    assert!(all.iter().any(|r| r.contains("Paste a")), "{all:#?}");
                    let bottom = all.iter().rfind(|r| r.contains('╰')).unwrap();
                    assert!(bottom.starts_with('╰'), "{all:#?}");
                    // Whatever is shown can be chosen, and no more than that.
                    let ticks = all.iter().filter(|r| r.contains(TICKED)).count();
                    assert_eq!(home.shown, ticks, "{w}x{h}: {all:#?}");
                    home.chosen = (ticks > 0).then_some(Chosen::History);
                    if ticks > 0 {
                        assert!(bar(&mut home, w, h).unwrap().contains("142"));
                    }
                }
            }
        }
    }
}
