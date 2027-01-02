//! The bin, from the front screen or History: what's been deleted and when each
//! goes, to put back, wipe or empty.

use std::collections::VecDeque;

use anyhow::Result;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::{DefaultTerminal, Frame};

use crate::dates::Day;
use crate::history::{Binned, History, Keeping, Trouble};
use crate::library::{Item, Kind, Library};
use crate::look::{self, ENTER, Hint, MORE, MUTED, RED, capped, green, marker};
use crate::saving::size;
use crate::shelf::{self, Tab};
use crate::typing::Last;
use crate::{cleanup, field, icons, text, typing, viewer};

/// Something in it.
enum Thing {
    Words(Binned),
    File(Box<Item>),
}

impl Thing {
    fn when(&self) -> crate::dates::When {
        match self {
            Thing::Words(b) => b.when,
            Thing::File(i) => i.deleted.unwrap_or(i.added),
        }
    }

    fn title(&self) -> &str {
        match self {
            Thing::Words(b) => &b.title,
            Thing::File(i) => &i.media.title,
        }
    }

    /// Where it goes back to.
    fn back_in(&self) -> &'static str {
        match self {
            Thing::Words(_) => "History",
            Thing::File(i) if i.media.kind == Kind::Audio => "Audio",
            Thing::File(_) => "Videos",
        }
    }

    fn bytes(&self) -> u64 {
        match self {
            Thing::Words(_) => 0,
            Thing::File(i) => i.media.bytes,
        }
    }
}

/// What goes within so many days is going soon.
const SOON: i64 = 7;

pub struct Bin<'a> {
    history: Option<&'a History>,
    library: Option<&'a Library>,
    keeping: Keeping,
    today: Day,
    all: Vec<Thing>,
    at: usize,
    /// What was just done, and whether it's a problem.
    said: Option<(String, bool)>,
    /// When Del was last pressed.
    wiped: Last,
    /// E has been pressed once, and when it last was.
    emptying: bool,
    asked: Last,
    help: bool,
}

/// How the page was left.
#[derive(Debug, PartialEq, Eq)]
pub enum Left {
    Done,
    /// The library's next tab.
    Next,
    /// The map of it all.
    Map,
    Quit,
}

impl<'a> Bin<'a> {
    pub fn new(
        history: Option<&'a History>,
        library: Option<&'a Library>,
        keeping: Keeping,
    ) -> Result<Bin<'a>, Trouble> {
        let mut bin = Bin {
            all: Vec::new(),
            today: Day::today(),
            history,
            library,
            keeping,
            at: 0,
            said: None,
            wiped: Last::default(),
            emptying: false,
            asked: Last::default(),
            help: false,
        };
        bin.all = bin.read()?;
        Ok(bin)
    }

    /// All there is: the next to go first, or if none do, the last deleted.
    fn read(&self) -> Result<Vec<Thing>, Trouble> {
        let mut all: Vec<Thing> = Vec::new();
        if let Some(history) = self.history {
            all.extend(history.binned()?.into_iter().map(Thing::Words));
        }
        if let Some(library) = self.library {
            all.extend(
                library
                    .binned()?
                    .into_iter()
                    .map(|i| Thing::File(Box::new(i))),
            );
        }
        all.sort_by_key(|t| (self.days_left(t), std::cmp::Reverse(t.when())));
        Ok(all)
    }

    /// How many days it has, if it goes by itself.
    fn days_left(&self, thing: &Thing) -> Option<i64> {
        let goes = self.keeping.goes(thing.when().day)?;
        Some(self.today.before(goes).max(0))
    }

    fn restore(&self, thing: &Thing) -> Result<(), Trouble> {
        match thing {
            Thing::Words(b) => self.history.map_or(Ok(()), |h| h.restore(&[b.id])),
            Thing::File(i) => self.library.map_or(Ok(()), |l| l.restore(i.id)),
        }
    }

    fn wipe(&self, thing: &Thing) -> Result<(), Trouble> {
        match thing {
            Thing::Words(b) => self.history.map_or(Ok(()), |h| h.wipe(&[b.id])),
            Thing::File(i) => self.library.map_or(Ok(()), |l| l.wipe(i.id)),
        }
    }

    pub fn ask(&mut self, terminal: &mut DefaultTerminal) -> Result<Left> {
        let mut waiting: VecDeque<(Event, bool)> = VecDeque::new();
        loop {
            cleanup::draw(terminal, |f| self.draw(f))?;
            let Some((event, alone)) = waiting.pop_front() else {
                if event::poll(field::stays_for(None))? {
                    let first = typing::read()?;
                    waiting.extend(typing::arrived_alone(first, &mut typing::right_behind));
                }
                continue;
            };
            if let Event::Key(k) = event
                && k.kind == KeyEventKind::Press
                && let Some(left) = self.key(&k, alone)
            {
                return Ok(left);
            }
        }
    }

    /// `alone`: whether it came on its own, not as part of a paste.
    fn key(&mut self, k: &KeyEvent, alone: bool) -> Option<Left> {
        if viewer::is_ctrl_c(k) {
            return Some(Left::Quit);
        }
        let letter = matches!(k.code, KeyCode::Char(_));
        if letter && (!alone || typing::held(k)) {
            return None;
        }
        if self.help {
            self.help = false;
            return (k.code == KeyCode::Char('?')).then_some(Left::Map);
        }
        self.said = None;
        let sure = std::mem::take(&mut self.emptying);
        let last = self.all.len().saturating_sub(1);
        match k.code {
            KeyCode::Esc => return Some(Left::Done),
            KeyCode::Tab => return Some(Left::Next),
            KeyCode::Char('?') => self.help = true,
            KeyCode::Up => self.at = self.at.saturating_sub(1),
            KeyCode::Down => self.at = (self.at + 1).min(last),
            KeyCode::Home => self.at = 0,
            KeyCode::End => self.at = last,
            KeyCode::Enter => {
                if let Some(one) = self.all.get(self.at) {
                    let done = self.restore(one);
                    let said = format!("Back in {}, as it was.", one.back_in());
                    self.changed(done, &said);
                }
            }
            // It came with Esc, which was going back (see `typing::held`).
            KeyCode::Backspace if typing::held(k) => {}
            KeyCode::Delete | KeyCode::Backspace | KeyCode::Char('x' | 'X') => {
                // Held down, it comes again and again. That's for one of them,
                // as nothing here can be put back.
                if self.wiped.within(Last::ONE_PRESS) {
                    self.said = Some((
                        "Gone for good. Let go, then again for the next.".into(),
                        true,
                    ));
                } else if let Some(one) = self.all.get(self.at) {
                    let done = self.wipe(one);
                    self.changed(done, "Gone for good.");
                }
            }
            // The same for this: it's asked again, and still not done.
            KeyCode::Char('e' | 'E')
                if self.asked.within(Last::ONE_PRESS) && !self.all.is_empty() =>
            {
                self.emptying = true;
                self.said = Some((
                    "Let go, then press E again to empty it for good.".into(),
                    true,
                ));
            }
            KeyCode::Char('e' | 'E') if sure => {
                let done = self.all.iter().try_for_each(|t| self.wipe(t));
                self.changed(done, "Emptied.");
            }
            // The only thing here that can't be put right for all of them.
            KeyCode::Char('e' | 'E') if !self.all.is_empty() => {
                self.emptying = true;
                self.said = Some(("Press E again to empty it for good.".into(), true));
            }
            _ => {}
        }
        None
    }

    fn changed(&mut self, done: std::result::Result<(), Trouble>, said: &str) {
        self.said = Some(match done {
            Ok(()) => (said.into(), false),
            Err(e) => (format!("That couldn't be done: {e}"), true),
        });
        // Some of it may have been, before the rest couldn't.
        if let Ok(all) = self.read() {
            self.all = all;
        }
        self.at = self.at.min(self.all.len().saturating_sub(1));
    }

    /// How much is in it, and when it goes.
    fn note(&self) -> String {
        let bytes: u64 = self.all.iter().map(Thing::bytes).sum();
        let things = match (self.all.len(), bytes) {
            (0, _) => return "Nothing in the bin.".into(),
            (1, 0) => "1 thing".into(),
            (n, 0) => format!("{} things", text::thousands(n)),
            (1, bytes) => format!("1 thing, {}", size(bytes)),
            (n, bytes) => format!("{} things, {}", text::thousands(n), size(bytes)),
        };
        match (self.keeping.goes(self.today), self.keeping.until) {
            (None, _) => format!("{things}. They stay until you delete them."),
            (Some(_), Some(day)) => format!("{things}. Each goes for good on {}.", day.full()),
            (Some(goes), None) => match self.today.before(goes) {
                1 => format!("{things}. Each goes for good after a day."),
                days => format!("{things}. Each goes for good after {days} days."),
            },
        }
    }

    /// What every key here does, in plain words.
    fn what_keys_do() -> Vec<look::Keys<'static>> {
        vec![
            (
                "On what's chosen",
                vec![
                    (ENTER, "Put it back where it was"),
                    ("Del", "Delete it for good, with its file"),
                ],
            ),
            (
                "On the bin",
                vec![("E", "Empty it for good. It's asked twice")],
            ),
            (
                "Anywhere",
                vec![
                    ("Tab", "History, Audio, Videos and the bin"),
                    ("?", "Again: a map of it all, to go anywhere"),
                    ("Esc", "Back"),
                ],
            ),
        ]
    }

    fn draw(&self, f: &mut Frame) {
        let whole = capped(f.area());
        if self.help {
            return look::more(f, whole, &Bin::what_keys_do());
        }
        let area = look::above_keys(whole);
        let width = area.width.saturating_sub(4) as usize;
        let room = area.height.saturating_sub(2) as usize;
        let muted = Style::new().fg(MUTED);
        let gap = usize::from(room > 10);
        let mut lines = vec![Line::default(); gap];
        let note = textwrap::wrap(&self.note(), width.saturating_sub(2).max(1))
            .into_iter()
            .map(|l| Line::styled(format!("  {l}"), muted))
            .collect::<Vec<_>>();
        if room > note.len() + 3 {
            lines.extend(note);
            lines.extend(vec![Line::default(); gap]);
        }
        // Without its size on a narrow screen, then without when it goes.
        let (size_w, goes_w) = match width {
            38.. => (9, 9),
            26.. => (0, 9),
            _ => (0, 0),
        };
        let name_w = width.saturating_sub(5 + size_w + goes_w).max(4);
        let row = |i: usize, one: &Thing| {
            let on = i == self.at;
            let style = if on {
                Style::new().fg(green()).add_modifier(Modifier::BOLD)
            } else {
                look::text()
            };
            let value = if on { style } else { muted };
            let title = look::cut(one.title(), name_w);
            let pad = name_w.saturating_sub(Span::raw(title.as_str()).width());
            let right = |s: String, w: usize| match w {
                0 => String::new(),
                w => format!("{s:>w$}"),
            };
            let bytes = match one.bytes() {
                0 => String::new(),
                bytes => size(bytes),
            };
            let goes = match self.days_left(one) {
                Some(0) => "Today".into(),
                Some(1) => "1 day".into(),
                Some(days @ ..=999) => format!("{days} days"),
                Some(days) => format!("{} years", days / 365),
                None => String::new(),
            };
            let mark = match one {
                Thing::Words(b) => icons::kept()
                    .mark_of(&b.site, b.own)
                    .unwrap_or_else(|| Span::raw(" ")),
                Thing::File(i) => shelf::mark(i),
            };
            let spans = vec![
                marker(on),
                Span::raw(" "),
                mark,
                Span::raw(" "),
                Span::styled(title + &" ".repeat(pad), style),
                Span::styled(right(bytes, size_w) + &right(goes, goes_w), value),
            ];
            look::banded(spans, on)
        };
        // Those going soon are said to be, over the rest.
        let soon = |t: &&Thing| self.days_left(t).is_some_and(|days| days <= SOON);
        let soon = self.all.iter().filter(soon).count();
        let mut list = Vec::new();
        let mut chosen = 0;
        for (i, one) in self.all.iter().enumerate() {
            if soon > 0 && (i == 0 || i == soon) {
                if i > 0 {
                    list.push(Line::default());
                }
                list.push(look::heading(if i == 0 { "Going soon" } else { "Later" }));
            }
            if i == self.at {
                chosen = list.len();
            }
            list.push(row(i, one));
        }
        // As many as there's room for, with the one chosen among them.
        let under = usize::from(self.said.is_some()) * (1 + gap);
        let view = room.saturating_sub(lines.len() + under).max(1);
        let from = (chosen + 1).saturating_sub(view);
        lines.extend(list.into_iter().skip(from).take(view));
        if let Some((said, wrong)) = &self.said {
            lines.resize(room.saturating_sub(1), Line::default());
            lines.push(Line::styled(
                format!("  {}", look::cut(said, width.saturating_sub(2))),
                Style::new().fg(if *wrong { RED } else { green() }),
            ));
        }
        let keys: &[Hint] = match self.all.is_empty() {
            true => &[MORE],
            false => &[(ENTER, "Put back"), ("Del", "For good"), MORE],
        };
        let frame = Tab::Bin.frame(area.width);
        let frame = look::edges(f, area, frame, keys, ("Esc", "Back"));
        f.render_widget(Paragraph::new(lines).block(frame), area);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::history::{Video, VideoKey};
    use crate::text::Block;
    use crate::{Source, Transcript};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::KeyModifiers;

    /// Three, of which this many are in the bin.
    fn some(binned: usize) -> (tempfile::TempDir, History) {
        let dir = tempfile::tempdir().unwrap();
        let history = History::open(&dir.path().join("transclip.db")).unwrap();
        history.turn(true, 1).unwrap();
        for (i, title) in ["Bridges", "Arches", "Ten things about gravel"]
            .into_iter()
            .enumerate()
        {
            let link = format!("https://youtu.be/video00000{i}");
            let t = Transcript {
                title: title.into(),
                channel: None,
                url: link.clone(),
                duration: None,
                source: Source::Parakeet,
                blocks: vec![Block::Para {
                    start: 0.0,
                    text: "some words".into(),
                }],
                spoken: Default::default(),
            };
            let video = Video {
                id: VideoKey::from_link(&link).unwrap(),
                link,
                channel_id: None,
                language: None,
                had_nothing: Vec::new(),
            };
            history.save(&t, &video).unwrap();
        }
        let mut ids: Vec<i64> = history.all().unwrap().iter().map(|l| l.id).collect();
        ids.sort_unstable();
        history.bin_ids(&ids[..binned]).unwrap();
        (dir, history)
    }

    fn press(bin: &mut Bin, code: KeyCode) -> Option<Left> {
        bin.key(&KeyEvent::new(code, KeyModifiers::NONE), true)
    }

    fn screen(bin: &Bin, w: u16, h: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| bin.draw(f)).unwrap();
        let buf = term.backend().buffer();
        let row = |y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>();
        (0..h).map(row).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn each_can_be_put_back_or_wiped() {
        let (_dir, history) = some(3);
        let mut bin = Bin::new(Some(&history), None, Keeping::default()).unwrap();
        let shown = screen(&bin, 59, 24);
        for word in [
            "Bin",
            "3 things. Each goes for good after 30 days.",
            "Ten things about gravel",
            "30 days",
        ] {
            assert!(shown.contains(word), "{word}\n{shown}");
        }
        // None of them soon, so nothing's said of that.
        assert!(!shown.contains("Later"), "{shown}");
        press(&mut bin, KeyCode::Char('?'));
        assert!(screen(&bin, 59, 24).contains("Put it back where it was"));
        assert_eq!(press(&mut bin, KeyCode::Char('?')), Some(Left::Map));
        press(&mut bin, KeyCode::Enter);
        assert!(screen(&bin, 59, 24).contains("Back in History, as it was."));
        assert_eq!(history.count().unwrap(), 1);
        press(&mut bin, KeyCode::Backspace);
        assert!(screen(&bin, 59, 24).contains("Gone for good."));
        assert_eq!((history.count().unwrap(), bin.all.len()), (1, 1));
        // A letter in a paste does nothing.
        bin.key(
            &KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
            false,
        );
        assert_eq!(bin.all.len(), 1);
        // Nor does the key still being held down.
        press(&mut bin, KeyCode::Delete);
        assert_eq!(bin.all.len(), 1);
        assert!(screen(&bin, 59, 24).contains("Let go"));
        bin.wiped = Last::default();
        press(&mut bin, KeyCode::Delete);
        assert!(screen(&bin, 59, 24).contains("Nothing in the bin."));
        // With nothing there they're no trouble.
        for key in [
            KeyCode::Enter,
            KeyCode::Delete,
            KeyCode::Char('e'),
            KeyCode::Down,
        ] {
            press(&mut bin, key);
        }
        assert_eq!(press(&mut bin, KeyCode::Esc), Some(Left::Done));
        assert_eq!(history.count().unwrap(), 1);
    }

    #[test]
    fn those_going_soon_are_first_and_it_says_when_each_goes() {
        let (_dir, history) = some(2);
        let says = |keeping: Keeping| {
            let bin = Bin::new(Some(&history), None, keeping).unwrap();
            screen(&bin, 59, 24)
        };
        let days = |days| Keeping {
            days,
            ..Keeping::default()
        };
        let soon = says(days(5));
        assert!(
            soon.contains("Going soon") && soon.contains("5 days"),
            "{soon}"
        );
        assert!(!soon.contains("Later"), "{soon}");
        assert!(says(days(1)).contains("Each goes for good after a day."));
        assert!(says(days(0)).contains("They stay until you delete them."));
        let day = Day::today().plus(3, 0, 0);
        let until = says(Keeping {
            until: Some(day),
            ..Keeping::default()
        });
        assert!(until.contains(&format!("on {}.", day.full())), "{until}");
        // One of each: the one that goes sooner is first, and the other later.
        let mut bin = Bin::new(Some(&history), None, days(30)).unwrap();
        if let Thing::Words(b) = &mut bin.all[1] {
            b.when.day = bin.today.plus(28, 0, 0);
        }
        bin.today = bin.today.plus(28, 0, 0);
        let soon = bin.days_left(&bin.all[0]);
        assert_eq!(soon, Some(2));
        let both = screen(&bin, 59, 24);
        let at = |words: &str| {
            both.find(words)
                .unwrap_or_else(|| panic!("{words}\n{both}"))
        };
        assert!(at("Going soon") < at("2 days") && at("2 days") < at("Later"));
        assert!(at("Later") < at(" 30 days "), "{both}");
    }

    /// Esc then Backspace, over a slow link, is Alt and Backspace: that's going
    /// back, and nothing wiped can be got back.
    #[test]
    fn a_backspace_that_came_with_esc_wipes_nothing() {
        let (_dir, history) = some(2);
        let mut bin = Bin::new(Some(&history), None, Keeping::default()).unwrap();
        let both = KeyEvent::new(KeyCode::Backspace, KeyModifiers::ALT);
        assert_eq!(bin.key(&both, true), None);
        assert_eq!(bin.all.len(), 2);
        press(&mut bin, KeyCode::Backspace);
        assert_eq!(bin.all.len(), 1);
    }

    #[test]
    fn emptying_it_takes_two_presses() {
        let (_dir, history) = some(2);
        let mut bin = Bin::new(Some(&history), None, Keeping::default()).unwrap();
        press(&mut bin, KeyCode::Char('e'));
        assert!(screen(&bin, 59, 24).contains("Press E again"));
        // Anything else between them isn't yes.
        press(&mut bin, KeyCode::Down);
        press(&mut bin, KeyCode::Char('e'));
        assert_eq!(bin.all.len(), 2);
        // Held down, that's one.
        for _ in 0..5 {
            bin.asked.sooner(Duration::from_millis(600));
            press(&mut bin, KeyCode::Char('E'));
            assert_eq!(bin.all.len(), 2);
        }
        assert!(screen(&bin, 59, 24).contains("Let go"));
        bin.asked.sooner(Last::ONE_PRESS);
        press(&mut bin, KeyCode::Char('E'));
        assert!(history.binned().unwrap().is_empty());
        assert_eq!(history.count().unwrap(), 1);
    }

    #[test]
    fn it_fits_any_screen() {
        for in_word in [false, true] {
            look::set_words(look::Words {
                in_word,
                ..look::words()
            });
            for binned in [0, 3] {
                let (_dir, history) = some(binned);
                let bin = Bin::new(Some(&history), None, Keeping::default()).unwrap();
                for (w, h) in [(59, 40), (59, 6), (30, 9), (12, 5), (3, 2), (150, 60)] {
                    let shown = screen(&bin, w, h);
                    assert!(w < 59 || h < 9 || shown.contains("Bin"), "{shown}");
                }
            }
        }
    }
}
