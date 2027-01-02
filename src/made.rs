//! What was made of files: each thing in its section, to open, copy or delete.
//! And, while they're being made, how each is getting on.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::Result;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::{DefaultTerminal, Frame};

use crate::history::VideoKey;
use crate::library::Item;
use crate::look::{self, DEL, ENTER, Hint, MORE, MUTED, RED, Strand, capped, green, marker};
use crate::question::SETTLE;
use crate::show::{Job, JobState};
use crate::typing::Last;
use crate::{Transcript, cleanup, save, text, typing, viewer};

pub enum What {
    /// A transcript, and its number in History, if it's kept there.
    Words(Box<Transcript>, Option<i64>),
    /// A file that's in the library.
    Kept(Box<Item>),
}

pub struct Made {
    pub what: What,
    /// It's several in one.
    pub joined: bool,
    /// What it's of, for its own page.
    pub key: VideoKey,
    /// Where its words are saved as a text file, if they are.
    pub text: Option<PathBuf>,
}

impl Made {
    /// Its words are only here: not in History, or in a file.
    fn is_loose(&self) -> bool {
        matches!(self.what, What::Words(_, None)) && self.text.is_none()
    }

    pub fn strand(&self) -> Strand {
        match &self.what {
            What::Words(..) => Strand::Words,
            What::Kept(item) => item.media.kind.into(),
        }
    }

    pub fn title(&self) -> &str {
        match &self.what {
            What::Words(t, _) => &t.title,
            What::Kept(item) => &item.media.title,
        }
    }

    /// "2,104 words", or how long it is.
    pub fn end(&self) -> String {
        match &self.what {
            What::Words(t, _) => match t.words() {
                1 => "1 word".into(),
                n => format!("{} words", text::thousands(n)),
            },
            What::Kept(item) => item.media.length.map_or("—".into(), text::clock),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Asked {
    Back,
    Quit,
    /// These are by where each is on the page.
    Open(usize),
    /// Go to its own page.
    Info(usize),
    Delete(usize),
    /// Copy all the words.
    Copy,
    /// Some words are still to be saved, so it's time to try again.
    Again,
}

pub struct Page {
    made: Vec<Made>,
    /// What couldn't be, and why.
    failed: Vec<(String, String)>,
    at: usize,
    /// It wasn't stopped.
    finished: bool,
    /// Whether that's on, for the words to be kept in.
    pub history: bool,
    /// How many files' words are there that were only wanted for all in one.
    pub quiet: usize,
    /// They were all there already.
    pub had: bool,
    /// What's said after how it went.
    pub also: String,
    /// The folders that it's in.
    pub places: Vec<PathBuf>,
    /// What couldn't be saved with it.
    pub notes: Vec<String>,
    said: Option<(String, bool)>,
    /// What the last key would lose for good, if it's pressed again.
    warned: Option<Loses>,
    /// When a key that would lose words was last pressed.
    tried: Last,
    /// When it was first shown.
    since: Instant,
    help: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Loses {
    All,
    One(usize),
}

/// How long before words that couldn't be saved are tried again.
const AGAIN: Duration = Duration::from_secs(1);

const SECTIONS: [(Strand, &str); 3] = [
    (Strand::Words, "Words"),
    (Strand::Audio, "Audio"),
    (Strand::Video, "Video"),
];

impl Page {
    /// `made`: in the order they were made.
    /// `finished`: it wasn't stopped.
    pub fn new(mut made: Vec<Made>, failed: Vec<(String, String)>, finished: bool) -> Page {
        // As they're listed.
        made.sort_by_key(|m| SECTIONS.iter().position(|(s, _)| *s == m.strand()));
        Page {
            made,
            failed,
            at: 0,
            finished,
            history: true,
            quiet: 0,
            had: false,
            also: String::new(),
            places: Vec::new(),
            notes: Vec::new(),
            said: None,
            warned: None,
            tried: Last::default(),
            since: Instant::now(),
            help: false,
        }
    }

    /// Give those that weren't in History their numbers there, if they are by
    /// now.
    pub fn number(&mut self, number: impl Fn(&VideoKey, &Transcript) -> Option<i64>) {
        for made in &mut self.made {
            if let What::Words(t, id @ None) = &mut made.what {
                *id = number(&made.key, t);
            }
        }
    }

    pub fn say(&mut self, words: impl Into<String>, wrong: bool) {
        self.said = Some((words.into(), wrong));
    }

    pub fn one(&self, at: usize) -> Option<&Made> {
        self.made.get(at)
    }

    /// Whether it's all kept.
    fn how_it_went(&self) -> String {
        let unsaved = |m: &&Made| matches!(m.what, What::Words(_, None));
        // With History on, those that aren't in it yet are still to be, whether or
        // not they're in a file too.
        let waiting = self.still_to_save();
        let loose = !self.history && self.made.iter().any(Made::is_loose);
        let filed = !self.history && self.made.iter().filter(unsaved).any(|m| !m.is_loose());
        let is_kept = |m: &Made| match self.history {
            true => !unsaved(&m),
            false => !m.is_loose(),
        };
        let any = self.made.iter().any(is_kept);
        let all = !waiting && !loose && self.failed.is_empty();
        let mut said = vec![match (self.finished, all, any) {
            _ if self.had => "You have all of these already.".to_string(),
            (false, true, _) => "Stopped. What was ready is kept.".into(),
            (false, false, _) => "Stopped.".into(),
            (true, true, _) => "All of it is kept.".into(),
            (true, false, true) => "The rest is kept.".into(),
            (true, false, false) => String::new(),
        }];
        if loose {
            said.push("History is off, so the words are only here until you go back.".into());
        }
        if waiting {
            // Another program has it.
            said.push(
                "Not all the words are in History yet. They're saved as soon as they can be."
                    .into(),
            );
        }
        if filed {
            said.push("History is off, so the words are only in their text files.".into());
        }
        said.push(match self.quiet {
            0 => String::new(),
            1 => "The words of 1 file are in History.".into(),
            n => format!("The words of {n} files are in History."),
        });
        said.push(self.also.clone());
        said.push(match &self.places[..] {
            [] => String::new(),
            [one] => format!("Its files are in {}.", save::display(one)),
            // Each in one of its own, in the same one.
            [one, ..] => {
                let all = one.parent().unwrap_or(one);
                format!("Their files are in {}.", save::display(all))
            }
        });
        said.retain(|s| !s.is_empty());
        said.join(" ")
    }

    /// Another program has History, so there are words waiting for it.
    fn still_to_save(&self) -> bool {
        let loose = |m: &Made| matches!(m.what, What::Words(_, None));
        self.history && self.made.iter().any(loose)
    }

    /// Whether there are words that would be gone for good.
    fn would_lose(&self, which: Loses) -> bool {
        !self.history
            && match which {
                Loses::All => self.made.iter().any(Made::is_loose),
                Loses::One(at) => self.made.get(at).is_some_and(Made::is_loose),
            }
    }

    /// Whether a key that loses words is to do it: they've been told, and
    /// pressed it again. Not one that was for the page before.
    fn sure(&mut self, which: Loses, words: &str) -> bool {
        if !self.would_lose(which) {
            return true;
        }
        // Held down, its repeats aren't a second press.
        let held = self.tried.within(Last::ONE_PRESS);
        if self.since.elapsed() < SETTLE {
            return false;
        }
        if self.warned == Some(which) && !held {
            return true;
        }
        self.warned = Some(which);
        self.said = Some((words.into(), true));
        false
    }

    /// Take it off, as it's been deleted.
    pub fn remove(&mut self, at: usize) {
        if at < self.made.len() {
            self.made.remove(at);
        }
        // It was said of that one, and another has its place now.
        self.warned = None;
        self.at = self.at.min(self.made.len().saturating_sub(1));
    }

    /// The transcripts, for copying: those of all in one if there is one, as
    /// the others are in it.
    pub fn words(&self) -> Vec<&Transcript> {
        let all = |joined: bool| {
            self.made
                .iter()
                .filter(move |m| m.joined || !joined)
                .filter_map(|m| match &m.what {
                    What::Words(t, _) => Some(&**t),
                    What::Kept(_) => None,
                })
                .collect::<Vec<_>>()
        };
        match all(true) {
            none if none.is_empty() => all(false),
            joined => joined,
        }
    }

    pub fn ask(&mut self, terminal: &mut DefaultTerminal) -> Result<Asked> {
        let mut waiting: VecDeque<(Event, bool)> = VecDeque::new();
        let since = Instant::now();
        loop {
            cleanup::draw(terminal, |f| self.draw(f))?;
            let Some((event, alone)) = waiting.pop_front() else {
                if event::poll(Duration::from_millis(250))? {
                    let first = typing::read()?;
                    waiting.extend(typing::arrived_alone(first, &mut typing::right_behind));
                } else if self.still_to_save() && since.elapsed() > AGAIN {
                    return Ok(Asked::Again);
                }
                continue;
            };
            if let Event::Key(k) = event
                && k.kind == KeyEventKind::Press
                && let Some(asked) = self.key(&k, alone)
            {
                return Ok(asked);
            }
        }
    }

    /// `alone`: whether it came on its own, not as part of a paste.
    fn key(&mut self, k: &KeyEvent, alone: bool) -> Option<Asked> {
        if viewer::is_ctrl_c(k) {
            return Some(Asked::Quit);
        }
        if matches!(k.code, KeyCode::Char(_)) && (!alone || typing::held(k)) {
            return None;
        }
        if self.help {
            self.help = false;
            return None;
        }
        self.said = None;
        let last = self.made.len().saturating_sub(1);
        let some = !self.made.is_empty();
        if !matches!(
            k.code,
            KeyCode::Esc | KeyCode::Delete | KeyCode::Backspace | KeyCode::Char('x' | 'X')
        ) {
            self.warned = None;
        }
        match k.code {
            KeyCode::Esc => {
                let words = "History is off, so these words go when you leave. C copies them, \
                             Esc again leaves.";
                return self.sure(Loses::All, words).then_some(Asked::Back);
            }
            KeyCode::Up => self.at = self.at.saturating_sub(1),
            KeyCode::Down => self.at = (self.at + 1).min(last),
            KeyCode::Home => self.at = 0,
            KeyCode::Char('?') => self.help = true,
            KeyCode::End => self.at = last,
            KeyCode::Enter if some => return Some(Asked::Open(self.at)),
            KeyCode::Char('i' | 'I') if some => return Some(Asked::Info(self.at)),
            KeyCode::Char('c' | 'C') if !self.words().is_empty() => return Some(Asked::Copy),
            // It came with Esc, which was going back (see `typing::held`).
            KeyCode::Backspace if typing::held(k) => self.warned = None,
            KeyCode::Delete | KeyCode::Backspace | KeyCode::Char('x' | 'X') if some => {
                let words = "It isn't in History, so it couldn't be put back. Again deletes it.";
                let at = self.at;
                return self
                    .sure(Loses::One(at), words)
                    .then_some(Asked::Delete(at));
            }
            _ => {}
        }
        None
    }

    fn keys(&self) -> Vec<Hint<'static>> {
        if self.made.is_empty() {
            return Vec::new();
        }
        let mut keys = vec![(ENTER, "Open")];
        match self.words().len() {
            0 => {}
            1 => keys.push(("C", "Copy")),
            _ => keys.push(("C", "Copy all")),
        }
        keys.extend([DEL, MORE]);
        keys
    }

    /// What every key here does, in plain words.
    fn what_keys_do(&self) -> Vec<look::Keys<'static>> {
        let mut page = vec![
            (ENTER, "Open it"),
            ("I", "Its own page: its words, audio and files"),
            ("Del", "Put it in the bin"),
        ];
        if !self.words().is_empty() {
            page.push(("C", "Copy the words, of all of them if there are several"));
        }
        vec![
            ("On this page", page),
            ("Anywhere", vec![("Esc", "Back to the front page")]),
        ]
    }

    fn draw(&self, f: &mut Frame) {
        let whole = capped(f.area());
        if self.help {
            return look::more(f, whole, &self.what_keys_do());
        }
        let area = look::above_keys(whole);
        let width = area.width.saturating_sub(4) as usize;
        let room = area.height.saturating_sub(2) as usize;
        let (mut lines, chosen) = self.lines(width);
        if lines.len() > room {
            let skip = (chosen + 2).saturating_sub(room);
            lines.drain(..skip.min(lines.len()));
            lines.truncate(room);
        }
        let frame = look::boxed("Made", None);
        let frame = look::edges(f, area, frame, &self.keys(), ("Esc", "Back"));
        f.render_widget(Paragraph::new(lines).block(frame), area);
    }

    /// The page, and which line the one that's chosen is on.
    fn lines(&self, width: usize) -> (Vec<Line<'static>>, usize) {
        let muted = Style::new().fg(MUTED);
        let mut lines = vec![Line::default()];
        let mut chosen = 0;
        let end_w = if width < 30 { 0 } else { 14 };
        let name_w = width.saturating_sub(5 + end_w).max(4);
        for (strand, name) in SECTIONS {
            let mut some = (0..self.made.len())
                .filter(|i| self.made[*i].strand() == strand)
                .peekable();
            if some.peek().is_none() {
                continue;
            }
            if lines.len() > 1 {
                lines.push(Line::default());
            }
            lines.push(look::heading(format!("  {name}")));
            for i in some {
                let made = &self.made[i];
                let on = i == self.at;
                if on {
                    chosen = lines.len();
                }
                let style = match on {
                    true => Style::new().fg(green()).add_modifier(Modifier::BOLD),
                    false => look::text(),
                };
                let ending = if made.joined { ", joined" } else { "" };
                let title = look::cut(made.title(), name_w.saturating_sub(ending.len()));
                let title = title + ending;
                let pad = name_w.saturating_sub(Span::raw(title.as_str()).width());
                let end = match end_w {
                    0 => String::new(),
                    w => format!("{:>w$}", made.end()),
                };
                let spans = vec![
                    marker(on),
                    Span::raw(" "),
                    strand.mark(),
                    Span::raw(" "),
                    Span::styled(title + &" ".repeat(pad), style),
                    Span::styled(end, if on { style } else { muted }),
                    Span::raw(" "),
                ];
                lines.push(look::banded(spans, on));
            }
        }
        if self.made.is_empty() {
            lines.push(Line::styled("  Nothing left here.", muted));
        }
        lines.extend([Line::default(), look::rule(width)]);
        let mut under = |words: &str, style: Style| {
            for l in textwrap::wrap(words, width.saturating_sub(4).max(1)) {
                lines.push(Line::styled(format!("  {l}"), style));
            }
        };
        for (what, why) in &self.failed {
            under(&format!("✗ {what}: {why}"), Style::new().fg(RED));
        }
        for note in &self.notes {
            under(note, Style::new().fg(look::AMBER));
        }
        match &self.said {
            Some((said, true)) => under(said, Style::new().fg(RED)),
            Some((said, false)) => under(said, Style::new().fg(green())),
            None => under(&self.how_it_went(), look::text()),
        }
        (lines, chosen)
    }
}

/// How each is getting on, for the page that's there while they're made.
/// `paid`: something's been sent that's paid for. `history`: whether that's on.
pub fn making(
    jobs: &[Job],
    spin: &str,
    stopping: bool,
    paid: bool,
    history: bool,
    area: (usize, usize),
) -> Vec<Line<'static>> {
    let (width, room) = area;
    let muted = Style::new().fg(MUTED);
    let faint = Style::new().fg(look::faint());
    let mut rows = Vec::new();
    let mut now = 0;
    for (i, job) in jobs.iter().enumerate() {
        let (mark, name, end) = match &job.state {
            JobState::Waiting => (Span::styled("○", faint), faint, Vec::new()),
            JobState::Done(end) => (
                Span::styled("✓", Style::new().fg(look::GO)),
                look::text(),
                vec![Span::styled(end.clone(), muted)],
            ),
            JobState::Failed(_) => (
                Span::styled("✗", Style::new().fg(RED)),
                look::text(),
                vec![Span::styled("not made", Style::new().fg(RED))],
            ),
            JobState::Working { share, detail } => {
                now = i;
                let lit = Style::new().fg(green()).add_modifier(Modifier::BOLD);
                let end = match share {
                    Some(share) => {
                        let share = share.clamp(0.0, 1.0);
                        let bar = if width < 44 { 0 } else { 12 };
                        let full = (share * bar as f64).round() as usize;
                        vec![
                            Span::styled("█".repeat(full), Style::new().fg(job.strand.colour())),
                            Span::styled("░".repeat(bar - full), Style::new().fg(look::quiet())),
                            Span::styled(format!("{:>5}", format!("{:.0}%", share * 100.0)), muted),
                        ]
                    }
                    None => vec![Span::styled(look::cut(detail, width / 2), muted)],
                };
                (Span::styled(spin.to_string(), lit), lit, end)
            }
        };
        let end_w: usize = end.iter().map(Span::width).sum();
        let name_w = width.saturating_sub(6 + end_w).max(4);
        let what = look::cut(&job.what, name_w);
        let pad = name_w.saturating_sub(Span::raw(what.as_str()).width());
        let mut spans = vec![Span::raw("  "), mark, Span::raw(" ")];
        spans.push(Span::styled(what + &" ".repeat(pad + 1), name));
        spans.extend(end);
        rows.push(Line::from(spans));
    }
    let mut under = Vec::new();
    let mut say = |words: &str, style: Style| {
        for l in textwrap::wrap(words, width.saturating_sub(2).max(1)) {
            under.push(Line::styled(format!("  {l}"), style));
        }
    };
    if stopping {
        say("Stopping…", Style::new().fg(green()));
    } else {
        say(
            match history {
                true => {
                    "Each one is kept as soon as it's ready, so stopping loses nothing that's done."
                }
                false => {
                    "History is off, so the words are only here until you leave the next page."
                }
            },
            muted,
        );
        if paid {
            say(
                "What's been sent to ElevenLabs is paid for, so it carries on even if you stop.",
                muted,
            );
        }
    }
    // The one that's being made is in sight, on a short screen.
    let view = room.saturating_sub(under.len() + 3).max(1);
    // With the one after it, if there's room for that.
    let end = now + if view > 1 { 2 } else { 1 };
    let from = end
        .saturating_sub(view)
        .min(rows.len().saturating_sub(view));
    let mut lines = vec![Line::default()];
    lines.extend(rows.into_iter().skip(from).take(view));
    lines.extend([Line::default(), look::rule(width)]);
    lines.extend(under);
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Source;
    use crate::library::{Kind, Media};
    use crate::text::Block;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::KeyModifiers;

    fn words(title: &str, joined: bool) -> Made {
        let t = Transcript {
            title: title.into(),
            channel: None,
            url: String::new(),
            duration: Some(60.0),
            source: Source::Parakeet,
            blocks: vec![Block::Para {
                start: 0.0,
                text: "one two three".into(),
            }],
            spoken: Default::default(),
        };
        Made {
            what: What::Words(Box::new(t), Some(1)),
            joined,
            key: VideoKey::file("a"),
            text: None,
        }
    }

    fn kept(kind: Kind) -> Made {
        let item = Item {
            id: 4,
            added: crate::dates::When::read("2026-12-30 09:00").unwrap(),
            deleted: None,
            media: Media::known(kind, "Beach day", 2202.0),
        };
        Made {
            what: What::Kept(Box::new(item)),
            joined: true,
            key: VideoKey::file("a"),
            text: None,
        }
    }

    fn page() -> Page {
        let made = vec![
            words("Beach day 1", false),
            words("Beach day 2", false),
            kept(Kind::Video),
            words("Beach day", true),
            kept(Kind::Audio),
        ];
        Page::new(made, Vec::new(), true)
    }

    fn screen(page: &Page, w: u16, h: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        terminal.draw(|f| page.draw(f)).unwrap();
        let buf = terminal.backend().buffer();
        let row = |y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>();
        (0..h).map(row).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn it_is_in_sections_to_open_copy_or_delete() {
        let mut page = page();
        let shown = screen(&page, 59, 30);
        let at = |words: &str| {
            shown
                .find(words)
                .unwrap_or_else(|| panic!("{words}\n{shown}"))
        };
        assert!(at("  Words") < at("Beach day 2") && at("Beach day 2") < at("  Audio"));
        assert!(at("♫ Beach day, joined") < at("  Video") && at("36:42") > at("  Audio"));
        assert!(shown.contains("3 words") && shown.contains("All of it is kept."));
        // The one of all of them has the others in it.
        let copied: Vec<&str> = page.words().iter().map(|t| t.title.as_str()).collect();
        assert_eq!(copied, ["Beach day"]);
        let mut press = |code: KeyCode| page.key(&code.into(), true);
        press(KeyCode::Down);
        press(KeyCode::Down);
        assert_eq!(press(KeyCode::Enter), Some(Asked::Open(2)));
        assert_eq!(press(KeyCode::Delete), Some(Asked::Delete(2)));
        page.remove(2);
        assert_eq!(page.words().len(), 2);
        assert!(screen(&page, 59, 30).contains("Copy all"));
        page.key(&KeyCode::End.into(), true);
        for left in (0..4).rev() {
            page.remove(left);
        }
        assert!(screen(&page, 59, 30).contains("Nothing left here."));
        for code in [KeyCode::Enter, KeyCode::Delete, KeyCode::Char('c')] {
            assert_eq!(page.key(&code.into(), true), None);
        }
    }

    fn loose(title: &str) -> Made {
        let mut made = words(title, false);
        if let What::Words(_, id) = &mut made.what {
            *id = None;
        }
        made
    }

    /// It never says that what isn't kept is.
    #[test]
    fn it_says_what_is_kept_and_what_is_not() {
        let how = |first: Made, failed: bool, finished, history| {
            let failed = failed.then(|| ("Words of 2".to_string(), "No".to_string()));
            let failed = failed.into_iter().collect();
            let mut page = Page::new(vec![first, kept(Kind::Audio)], failed, finished);
            page.history = history;
            page.how_it_went()
        };
        let one = || words("Beach day 1", false);
        assert_eq!(how(one(), false, true, true), "All of it is kept.");
        assert_eq!(how(one(), true, true, true), "The rest is kept.");
        let stopped = "Stopped. What was ready is kept.";
        assert_eq!(how(one(), false, false, true), stopped);
        let off = "The rest is kept. History is off, so the words are only here until you go back.";
        assert_eq!(how(loose("1"), false, true, false), off);
        let later = how(loose("1"), false, false, true);
        assert!(later.starts_with("Stopped. Not all the words are in History yet."));
        let mut page = Page::new(vec![loose("1")], Vec::new(), true);
        page.history = false;
        assert!(page.how_it_went().starts_with("History is off"));
        // Saved since, by its number.
        page.history = true;
        page.number(|_, _| Some(3));
        assert_eq!(page.how_it_went(), "All of it is kept.");
        page.quiet = 2;
        assert!(
            page.how_it_went()
                .ends_with("The words of 2 files are in History.")
        );
    }

    /// They're to be there as well, so having a file isn't having it all.
    #[test]
    fn words_in_a_file_but_not_yet_in_history_are_still_waiting() {
        let mut one = loose("Beach day");
        one.text = Some("words.txt".into());
        let mut page = Page::new(vec![one], Vec::new(), true);
        assert!(page.history && page.still_to_save());
        let said = page.how_it_went();
        assert_eq!(
            said,
            "Not all the words are in History yet. They're saved as soon as they can be."
        );
        page.number(|_, _| Some(4));
        assert_eq!(page.how_it_went(), "All of it is kept.");
    }

    /// Where it all is, and with History off, that words in a file aren't lost.
    #[test]
    fn it_says_where_the_files_are() {
        let home = |name: &str| PathBuf::from("/Transclip/Joined").join(name);
        let mut page = Page::new(vec![words("Beach day", true)], Vec::new(), true);
        page.places = vec![home("Beach day (30 Dec 2026, 14.05)")];
        let said = page.how_it_went();
        assert!(
            said.ends_with("Its files are in /Transclip/Joined/Beach day (30 Dec 2026, 14.05).")
        );
        page.places.push(home("Walk"));
        assert!(
            page.how_it_went()
                .ends_with("Their files are in /Transclip/Joined.")
        );
        page.notes = vec!["There are no subtitles.".into()];
        assert!(screen(&page, 59, 30).contains("There are no subtitles."));
        let mut one = loose("Beach day");
        one.text = Some(home("words.txt"));
        let mut page = Page::new(vec![one], Vec::new(), true);
        page.history = false;
        assert!(page.how_it_went().contains("only in their text files"));
        page.since -= SETTLE;
        assert_eq!(page.key(&KeyCode::Esc.into(), true), Some(Asked::Back));
    }

    /// With History off, going back or deleting loses words for good, and they
    /// may have been paid for.
    #[test]
    fn words_that_are_only_here_are_never_lost_by_one_key() {
        let mut page = Page::new(
            vec![loose("1"), loose("2"), kept(Kind::Audio)],
            Vec::new(),
            false,
        );
        page.history = false;
        // Esc again, a moment after it stopped the work.
        assert_eq!(page.key(&KeyCode::Esc.into(), true), None);
        assert!(page.warned.is_none());
        page.since -= SETTLE;
        for (code, asks) in [
            (KeyCode::Esc, Asked::Back),
            (KeyCode::Backspace, Asked::Delete(0)),
        ] {
            assert_eq!(page.key(&code.into(), true), None);
            assert!(page.said.as_ref().is_some_and(|(_, warns)| *warns));
            // Another key, and it's told again.
            page.key(&KeyCode::Home.into(), true);
            page.tried = Last::default();
            assert_eq!(page.key(&code.into(), true), None);
            for _ in 0..5 {
                page.tried.sooner(Duration::from_millis(600));
                assert_eq!(page.key(&code.into(), true), None, "held down");
                assert!(page.said.as_ref().is_some_and(|(_, warns)| *warns));
            }
            page.tried.sooner(Last::ONE_PRESS);
            assert_eq!(page.key(&code.into(), true), Some(asks));
        }
        // It's gone, and the next has its place, but hasn't been told of.
        page.remove(0);
        page.tried = Last::default();
        assert_eq!(page.key(&KeyCode::Delete.into(), true), None);
        page.made.insert(0, loose("1"));
        page.key(&KeyCode::Home.into(), true);
        // Said of one, it isn't said of the next, or of all of them.
        page.key(&KeyCode::Delete.into(), true);
        assert_eq!(page.key(&KeyCode::Esc.into(), true), None);
        // What's kept isn't asked about.
        page.key(&KeyCode::End.into(), true);
        assert_eq!(
            page.key(&KeyCode::Delete.into(), true),
            Some(Asked::Delete(2))
        );
        page.history = true;
        assert_eq!(page.key(&KeyCode::Esc.into(), true), Some(Asked::Back));
    }

    /// Asked whether to delete words that are only here, Esc then Backspace (Alt
    /// and Backspace, over a slow link) isn't yes.
    #[test]
    fn a_backspace_that_came_with_esc_deletes_no_words() {
        let mut page = Page::new(vec![loose("1")], Vec::new(), true);
        page.history = false;
        page.since -= SETTLE;
        let both = KeyEvent::new(KeyCode::Backspace, KeyModifiers::ALT);
        assert_eq!(page.key(&KeyCode::Backspace.into(), true), None);
        page.tried.sooner(Last::ONE_PRESS);
        assert_eq!(page.key(&both, true), None);
        // So it's asked again, and only then is it yes.
        page.tried.sooner(Last::ONE_PRESS);
        assert_eq!(page.key(&KeyCode::Backspace.into(), true), None);
        page.tried.sooner(Last::ONE_PRESS);
        let yes = page.key(&KeyCode::Backspace.into(), true);
        assert_eq!(yes, Some(Asked::Delete(0)));
    }

    #[test]
    fn what_could_not_be_made_is_said_with_why() {
        let failed = vec![(
            "Words of Walk home".into(),
            "There's nothing said in it.".into(),
        )];
        let page = Page::new(vec![words("Beach day 1", false)], failed, true);
        let shown = screen(&page, 59, 20);
        assert!(
            shown.contains("✗ Words of Walk home: There's nothing said"),
            "{shown}"
        );
        for (w, h) in [(59, 8), (30, 9), (12, 5), (4, 2), (150, 60)] {
            screen(&page, w, h);
        }
    }

    #[test]
    fn the_one_being_made_is_in_sight_however_many_there_are() {
        let jobs: Vec<Job> = (0..40)
            .map(|n| Job {
                strand: Strand::Words,
                what: format!("Words of {n}"),
                state: match n {
                    0..30 => JobState::Done("9 words".into()),
                    30 => JobState::Working {
                        share: Some(0.5),
                        detail: String::new(),
                    },
                    _ => JobState::Waiting,
                },
            })
            .collect();
        for (w, h) in [(55, 40), (55, 12), (30, 9), (10, 3)] {
            let lines = making(&jobs, "⠋", false, true, true, (w, h));
            let shown: Vec<String> = lines
                .iter()
                .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
                .collect();
            let there = shown.iter().any(|l| l.contains("Words of 30"));
            assert!(there || w < 30, "{w}x{h} {shown:#?}");
            assert!(w < 30 || shown.iter().any(|l| l.contains("50%")));
        }
        let stopping = making(&jobs[..1], "⠋", true, false, true, (55, 20));
        assert!(format!("{stopping:?}").contains("Stopping…"));
    }
}
