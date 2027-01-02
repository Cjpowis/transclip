//! Podcast sources, from Options: the podcasts that are remembered, to find,
//! sort and open, and whether each publishes transcripts.

use std::time::Duration;

use anyhow::Result;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, MouseEventKind};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::{DefaultTerminal, Frame};
use rusqlite::Connection;

use crate::addresses::{self, Added};
use crate::dates::{Day, When};
use crate::field::{self, Edit, Field, Look};
use crate::history::Search;
use crate::look::{
    self, AMBER, ENTER, MUTED, RED, banded, boxed, capped, cut, green, marker, sort_menu,
};
use crate::podcasts::{Podcast, Podcasts, Whose};
use crate::progress::CROSS;
use crate::question::{self, Answer};
use crate::settings::Settings;
use crate::source;
use crate::text;
use crate::typing::{self, Run, right_behind, typed};
use crate::{cleanup, viewer};

/// The ways the list can be sorted, and by what.
const SORTS: [(&str, &str); 4] = [
    ("Name A to Z", "▲ name"),
    ("Last used", "▼ used"),
    ("Most transcripts listed", "▼ listed"),
    ("Needs attention first", ""),
];

/// How a page here was left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Left {
    Done,
    Quit,
}

/// How things are with a podcast.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Turned off by a person.
    Off,
    /// Apple doesn't say where its feed is.
    NoFeed,
    /// Nowhere it's known to be answered the last time.
    CantReach,
    NotChecked,
    /// It lists no transcripts.
    None,
    /// It lists this many.
    Listed(usize),
}

impl State {
    pub fn of(podcast: &Podcast) -> State {
        if !podcast.on {
            State::Off
        } else if podcast.now.is_empty() {
            State::NoFeed
        } else if podcast.now.iter().all(|s| s.failures > 0) {
            State::CantReach
        } else {
            match podcast.listed {
                None => State::NotChecked,
                Some(0) => State::None,
                Some(n) => State::Listed(n),
            }
        }
    }

    pub fn said(self, narrow: bool) -> String {
        match (self, narrow) {
            (State::Off, false) => "Turned off".into(),
            (State::Off, true) => "Off".into(),
            (State::NoFeed, _) => "No feed".into(),
            (State::CantReach, _) => "Can't reach".into(),
            (State::NotChecked, _) => "Not checked".into(),
            (State::None, false) => "None listed".into(),
            (State::None, true) => "None".into(),
            (State::Listed(n), _) => format!("{} listed", text::thousands(n)),
        }
    }

    fn colour(self) -> Color {
        match self {
            State::Off => look::faint(),
            State::NoFeed | State::CantReach => AMBER,
            State::NotChecked | State::None => MUTED,
            State::Listed(_) => green(),
        }
    }
}

/// What it's called, or its number if nobody has said.
pub fn name_of(podcast: &Podcast) -> String {
    match podcast.name.trim() {
        "" => format!("Podcast {}", podcast.show),
        name => name.to_string(),
    }
}

/// Whether there's something for a person to look at: the most first.
fn attention(podcast: &Podcast) -> u8 {
    let first_fails = podcast.now.first().is_some_and(|s| s.failures >= 2);
    match State::of(podcast) {
        State::CantReach => 0,
        State::NoFeed => 1,
        _ if first_fails => 2,
        _ => 3,
    }
}

/// When any of its addresses was last tried.
fn checked(podcast: &Podcast) -> Option<When> {
    podcast.now.iter().filter_map(|s| s.tried).max()
}

/// The names, to look in as History does.
pub struct Names(Connection);

impl Names {
    pub fn of(podcasts: &[Podcast]) -> rusqlite::Result<Names> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(
            "CREATE VIRTUAL TABLE names USING fts5(
               name, tokenize='unicode61 remove_diacritics 2')",
        )?;
        for (i, podcast) in podcasts.iter().enumerate() {
            db.execute(
                "INSERT INTO names (rowid, name) VALUES (?1, ?2)",
                rusqlite::params![i as i64, name_of(podcast)],
            )?;
        }
        Ok(Names(db))
    }

    /// Which have what's typed in their name. None: there's nothing to look
    /// for in it.
    pub fn with(&self, typed: &str) -> Option<Vec<usize>> {
        let look = |search: Search| -> rusqlite::Result<Vec<usize>> {
            self.0
                .prepare("SELECT rowid FROM names WHERE names MATCH ?1")?
                .query_map([search.query(" AND ")], |r| r.get::<_, i64>(0))?
                .map(|id| id.map(|id| id as usize))
                .collect()
        };
        let found = look(Search::phrase(typed)?).unwrap_or_default();
        match Search::words(typed) {
            Some(words) if found.is_empty() => look(words).ok(),
            _ => Some(found),
        }
    }
}

/// What a key asks for.
#[derive(Debug, PartialEq, Eq)]
enum Act {
    Nothing,
    Open,
    Add,
    Back,
    Quit,
}

pub struct Page {
    all: Vec<Podcast>,
    names: Option<Names>,
    /// Which of them are listed, in order.
    listed: Vec<usize>,
    today: Option<Day>,
    /// Why they couldn't be read.
    problem: Option<String>,
    /// Why one couldn't be added.
    trouble: Option<String>,
    /// Whether they're being remembered.
    remembering: bool,
    field: Field,
    /// Whether keys are for the list, rather than typing in the box.
    in_list: bool,
    /// Which row is chosen, and the first one shown.
    chosen: usize,
    top: usize,
    /// How many rows are shown.
    page: usize,
    sort: usize,
    sorting: Option<usize>,
    help: bool,
}

impl Page {
    pub fn new(podcasts: &Podcasts) -> Page {
        let mut page = Page {
            all: Vec::new(),
            names: None,
            listed: Vec::new(),
            today: podcasts.today(),
            problem: None,
            trouble: None,
            remembering: false,
            field: Field::new(),
            in_list: true,
            chosen: 0,
            top: 0,
            page: 1,
            sort: 0,
            sorting: None,
            help: false,
        };
        page.read(podcasts);
        page
    }

    /// Read them again, and stay on the one that's chosen.
    fn read(&mut self, podcasts: &Podcasts) {
        let was = self.podcast().map(|p| p.show);
        let read = podcasts.kept();
        self.problem = read.as_ref().err().map(ToString::to_string);
        self.all = read.unwrap_or_default();
        self.names = Names::of(&self.all).ok();
        self.remembering = Settings::kept().remember == Some(true);
        self.list();
        let is_it = |i: &usize| Some(self.all[*i].show) == was;
        if let Some(at) = self.listed.iter().position(is_it) {
            self.chosen = at;
        }
    }

    /// Go to this one, whatever's being searched for.
    fn choose(&mut self, show: u64) {
        self.field.clear();
        self.in_list = true;
        self.list();
        let mut listed = self.listed.iter();
        self.chosen = listed.position(|&i| self.all[i].show == show).unwrap_or(0);
    }

    fn podcast(&self) -> Option<&Podcast> {
        self.all.get(*self.listed.get(self.chosen)?)
    }

    /// List those with what's typed in their name, as sorted.
    fn list(&mut self) {
        let found = self.names.as_ref().and_then(|n| n.with(self.field.text()));
        self.listed = found.unwrap_or_else(|| (0..self.all.len()).collect());
        let all = &self.all;
        let name = |i: usize| (name_of(&all[i]).to_lowercase(), all[i].show);
        self.listed.sort_by(|&a, &b| {
            let (one, other) = (&all[a], &all[b]);
            let used = |p: &Podcast| p.last.as_ref().map(|(when, _)| *when);
            match self.sort {
                1 => used(other).cmp(&used(one)),
                2 => other.listed.cmp(&one.listed),
                3 => attention(one).cmp(&attention(other)),
                _ => std::cmp::Ordering::Equal,
            }
            .then_with(|| name(a).cmp(&name(b)))
        });
        self.chosen = self.chosen.min(self.listed.len().saturating_sub(1));
    }

    /// Show them until it's left. The first time, it asks whether to remember
    /// any.
    pub fn ask(&mut self, terminal: &mut DefaultTerminal, podcasts: &mut Podcasts) -> Result<Left> {
        if Settings::kept().remember.is_none() {
            let on = match question::remember_podcasts().ask(terminal, None)? {
                Answer::Picked(answer) => answer == 0,
                Answer::Quit => return Ok(Left::Quit),
                // It's asked again the next time.
                Answer::Back => return self.show(terminal, podcasts),
            };
            podcasts.said_to_remember(on);
            if let Err(e) = cleanup::deliver(|| Settings::keep_remember(on)) {
                self.problem = Some(format!("Couldn't keep that for next time: {e:#}"));
            } else {
                self.remembering = on;
            }
        }
        self.show(terminal, podcasts)
    }

    fn show(&mut self, terminal: &mut DefaultTerminal, podcasts: &mut Podcasts) -> Result<Left> {
        let mut next: Option<Event> = None;
        loop {
            let cursor = self.field.blink();
            cleanup::draw(terminal, |f| self.draw(f, cursor))?;
            let typing = (!self.in_list).then_some(&self.field);
            let event = match next.take() {
                Some(event) => event,
                None if event::poll(field::stays_for(typing))? => typing::read()?,
                None => continue,
            };
            let (act, behind) = self.take(event, &mut right_behind);
            next = behind;
            match act {
                Act::Nothing => {}
                Act::Open => {
                    if let Some(podcast) = self.podcast() {
                        let mut page = source::Page::new(podcast.clone(), self.today);
                        if page.ask(terminal, podcasts)? == Left::Quit {
                            return Ok(Left::Quit);
                        }
                        self.read(podcasts);
                    }
                }
                Act::Add => {
                    let (show, open) = match addresses::add(terminal, podcasts)? {
                        Added::Quit => return Ok(Left::Quit),
                        Added::Not => (None, false),
                        Added::New(show) => (Some(show), false),
                        Added::There(show) => (Some(show), true),
                        Added::Trouble(why) => {
                            self.trouble = Some(why);
                            (None, false)
                        }
                    };
                    self.read(podcasts);
                    if let Some(show) = show {
                        self.choose(show);
                    }
                    if open {
                        // As if it was opened from the list.
                        next = Some(Event::Key(KeyCode::Enter.into()));
                    }
                }
                Act::Back => return Ok(Left::Done),
                Act::Quit => return Ok(Left::Quit),
            }
        }
    }

    /// Returns what's asked for, and an event that came behind it that isn't
    /// part of it.
    fn take(
        &mut self,
        event: Event,
        behind: &mut impl FnMut(Duration) -> Option<Event>,
    ) -> (Act, Option<Event>) {
        let k = match event {
            Event::Paste(pasted) => {
                self.type_in(pasted.trim());
                return (Act::Nothing, None);
            }
            Event::Mouse(m) => {
                match m.kind {
                    MouseEventKind::ScrollDown => self.move_by(1),
                    MouseEventKind::ScrollUp => self.move_by(-1),
                    _ => {}
                }
                return (Act::Nothing, None);
            }
            Event::Key(k) if k.kind == KeyEventKind::Press => k,
            _ => return (Act::Nothing, None),
        };
        if viewer::is_ctrl_c(&k) {
            return (Act::Quit, None);
        }
        if self.help {
            self.help = false;
            return (Act::Nothing, None);
        }
        if let Some(at) = self.sorting {
            self.sort_key(&k, at);
            return (Act::Nothing, None);
        }
        let letter = matches!(k.code, KeyCode::Char(_)) && !typing::held(&k);
        match typed(&k).filter(|_| letter) {
            Some(first) => {
                self.trouble = None;
                let run = Run::from(first, behind);
                let alone = run.words.chars().count() == 1 && !run.enter;
                match first {
                    'a' if self.in_list && alone => return (Act::Add, run.next),
                    '/' if self.in_list && alone => self.in_list = false,
                    's' if self.in_list && alone => self.sorting = Some(self.sort),
                    '?' if self.in_list && alone => self.help = true,
                    _ => self.type_in(&run.words),
                }
                (Act::Nothing, run.next)
            }
            None => (self.key(&k), None),
        }
    }

    fn type_in(&mut self, words: &str) {
        self.in_list = false;
        if self.field.insert(words) {
            (self.chosen, self.top) = (0, 0);
            self.list();
        }
    }

    fn key(&mut self, k: &KeyEvent) -> Act {
        match k.code {
            KeyCode::Esc if !self.field.is_empty() => {
                self.field.clear();
                (self.chosen, self.top) = (0, 0);
                self.list();
            }
            KeyCode::Esc if !self.in_list => self.in_list = true,
            KeyCode::Esc => return Act::Back,
            KeyCode::Enter => return Act::Open,
            KeyCode::Up => self.move_by(-1),
            KeyCode::Down if self.in_list => self.move_by(1),
            KeyCode::Down => self.in_list = true,
            KeyCode::PageUp => self.move_by(-(self.page as isize)),
            KeyCode::PageDown => self.move_by(self.page as isize),
            KeyCode::Home if self.in_list => self.chosen = 0,
            KeyCode::End if self.in_list => self.chosen = self.listed.len().saturating_sub(1),
            _ if !self.in_list && self.field.key(k) == Edit::Changed => {
                (self.chosen, self.top) = (0, 0);
                self.list();
            }
            _ => {}
        }
        Act::Nothing
    }

    fn sort_key(&mut self, k: &KeyEvent, at: usize) {
        match k.code {
            KeyCode::Up => self.sorting = Some(at.saturating_sub(1)),
            KeyCode::Down => self.sorting = Some((at + 1).min(SORTS.len() - 1)),
            KeyCode::Enter => {
                (self.sort, self.sorting) = (at, None);
                (self.chosen, self.top) = (0, 0);
                self.list();
            }
            _ => self.sorting = None,
        }
    }

    fn move_by(&mut self, by: isize) {
        let last = self.listed.len().saturating_sub(1);
        self.chosen = self.chosen.saturating_add_signed(by).min(last);
    }

    fn draw(&mut self, f: &mut Frame, cursor: bool) {
        if self.help {
            let list = vec![
                (ENTER, "Open the podcast chosen"),
                ("/", "Search"),
                ("S", "Sort it another way"),
                ("A", "Add a podcast"),
            ];
            let anywhere = vec![("Esc", "Back")];
            return look::more(
                f,
                capped(f.area()),
                &[("On the list", list), ("Anywhere", anywhere)],
            );
        }
        let area = look::above_keys(capped(f.area()));
        let width = area.width.saturating_sub(4).max(10) as usize;
        let room = (area.height as usize).saturating_sub(2);
        let field = Look {
            label: "Search",
            placeholder: "Search your podcasts",
            key: None,
            glow: Default::default(),
            focus: (!self.in_list).then_some(cursor),
            ..Look::default()
        };
        let mut lines = self.field.lines(width, &field).to_vec();
        if room > lines.len() + 8 {
            lines.push(Line::default());
        }
        let faint = Style::new().fg(look::faint());
        let wrap = |words: &str, style: Style| -> Vec<Line<'static>> {
            textwrap::wrap(words, width.saturating_sub(4).max(8))
                .into_iter()
                .map(|l| Line::styled(format!("  {l}"), style))
                .collect()
        };
        if let Some(problem) = &self.problem {
            let said = format!("{CROSS} Couldn't read your podcasts: {problem}.");
            lines.extend(wrap(&said, Style::new().fg(RED)));
            lines.push(Line::default());
        }
        if let Some(trouble) = &self.trouble {
            lines.extend(wrap(&format!("{CROSS} {trouble}"), Style::new().fg(RED)));
            lines.push(Line::default());
        }
        let mut list_from = 0;
        let mut view = 0;
        let count = text::thousands(self.all.len());
        let mut foot = String::new();
        if self.all.is_empty() {
            if self.problem.is_none() {
                lines.extend(wrap("No podcasts yet.", look::text().bold()));
                lines.push(Line::default());
                let how = match self.remembering {
                    true => "They'll be listed here as you use them.",
                    false => {
                        "To list the ones you use, turn on \"Remember podcasts I've used\" in Options, under What's kept."
                    }
                };
                lines.extend(wrap(how, faint));
            }
        } else if self.listed.is_empty() {
            let typed = cut(&text::strip_controls(self.field.text()), 60);
            lines.extend(wrap(
                &format!("No podcast is called \"{typed}\"."),
                look::text(),
            ));
        } else {
            let cols = Cols::of(width);
            lines.push(cols.names(self.sort));
            lines.push(rule(width));
            list_from = lines.len();
            view = room
                .saturating_sub(lines.len() + 2)
                .max(1)
                .min(self.listed.len());
            // Keep the one that's chosen in sight.
            self.top = self
                .top
                .min(self.chosen)
                .max((self.chosen + 1).saturating_sub(view));
            self.top = self.top.min(self.listed.len() - view);
            self.page = view;
            for (at, &i) in self.listed.iter().enumerate().skip(self.top).take(view) {
                lines.push(cols.row(&self.all[i], self.today, at == self.chosen));
            }
            foot = match (self.field.is_empty(), self.listed.len()) {
                (true, 1) => "1 podcast".into(),
                (true, n) if n > view => format!("{count} podcasts, {view} shown"),
                (true, _) => format!("{count} podcasts"),
                (false, n) => format!("{} of {count} podcasts", text::thousands(n)),
            };
        }
        lines.truncate(room.saturating_sub(1).max(1));
        while lines.len() + 1 < room {
            lines.push(Line::default());
        }
        lines.push(Line::styled(format!("  {foot}"), faint));
        let note = (!self.all.is_empty()).then_some(count);
        let (left, right) = self.keys();
        let frame = look::edges(f, area, boxed("Podcast sources", note), &left, right);
        f.render_widget(Paragraph::new(lines).block(frame), area);
        let y = area.y + 1 + list_from as u16;
        look::scroll_bar(f, area, y, view, self.top, self.listed.len());
        if let Some(at) = self.sorting {
            sort_menu(f, area, &SORTS, at, self.sort);
        }
    }

    /// The keys at the bottom: on the left, and on the right.
    fn keys(
        &self,
    ) -> (
        Vec<(&'static str, &'static str)>,
        (&'static str, &'static str),
    ) {
        if self.sorting.is_some() {
            return (vec![("↑↓", "Choose"), (ENTER, "Sort")], ("Esc", "Close"));
        }
        let esc = match (self.field.is_empty(), self.in_list) {
            (false, _) => ("Esc", "Clear"),
            (true, false) => ("Esc", "List"),
            (true, true) => ("Esc", "Done"),
        };
        if self.all.is_empty() {
            (vec![("a", "Add a podcast")], esc)
        } else if self.in_list {
            let keys = [
                (ENTER, "Open"),
                ("/", "Search"),
                ("s", "Sort"),
                ("a", "Add"),
            ];
            (keys.to_vec(), esc)
        } else {
            (vec![(ENTER, "Open"), ("↓", "List")], esc)
        }
    }
}

fn rule(width: usize) -> Line<'static> {
    let line = "─".repeat(width.saturating_sub(3));
    Line::styled(format!("  {line}"), Style::new().fg(look::quiet()))
}

/// The columns, by how wide it is.
struct Cols {
    name: usize,
    narrow: bool,
}

impl Cols {
    /// For "2,953 listed", and "CHECKED".
    const STATE: usize = 12;
    const CHECKED: usize = 7;

    fn of(width: usize) -> Cols {
        Cols {
            name: width
                .saturating_sub(3 + Cols::STATE + 1 + Cols::CHECKED + 2)
                .max(4),
            narrow: width < 70,
        }
    }

    fn names(&self, sort: usize) -> Line<'static> {
        let faint = Style::new().fg(look::faint());
        let lit = Style::new().fg(MUTED);
        let name = if sort == 0 { "PODCAST  ▲" } else { "PODCAST" };
        let pad = " ".repeat(
            self.name
                .saturating_sub(textwrap::core::display_width(name)),
        );
        Line::from(vec![
            Span::raw("   "),
            Span::styled(format!("{name}{pad}"), if sort == 0 { lit } else { faint }),
            Span::styled(
                format!(" {:>1$}", "TRANSCRIPTS", Cols::STATE),
                if sort == 2 { lit } else { faint },
            ),
            Span::styled(format!(" {:>1$}", "CHECKED", Cols::CHECKED), faint),
        ])
    }

    fn row(&self, podcast: &Podcast, today: Option<Day>, chosen: bool) -> Line<'static> {
        let state = State::of(podcast);
        let name = cut(&name_of(podcast), self.name);
        let yours = podcast.now.first().is_some_and(|s| s.whose == Whose::You);
        let wide = textwrap::core::display_width;
        let mut left = self.name.saturating_sub(wide(&name));
        const YOURS: &str = " · set by you";
        let yours = if yours && left >= wide(YOURS) {
            YOURS
        } else {
            ""
        };
        left -= wide(yours);
        let style = match (chosen, state) {
            (true, _) => Style::new().fg(green()).bold(),
            (false, State::Off) => Style::new().fg(look::faint()),
            (false, _) => look::text(),
        };
        let checked = checked(podcast)
            .zip(today)
            .map_or("—".into(), |(when, today)| when.day.short(today));
        let said = state.said(self.narrow);
        banded(
            vec![
                marker(chosen),
                Span::raw("  "),
                Span::styled(name, style),
                Span::styled(yours, Style::new().fg(MUTED)),
                Span::raw(" ".repeat(left)),
                Span::styled(
                    format!(" {said:>0$}", Cols::STATE),
                    Style::new().fg(state.colour()),
                ),
                Span::styled(
                    format!(" {checked:>0$} ", Cols::CHECKED),
                    Style::new().fg(MUTED),
                ),
            ],
            chosen,
        )
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::podcasts::{Change, Facts, Heard, now};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use tempfile::TempDir;

    /// A podcast that was looked in `ago` days ago: `listed` of 185, or its
    /// feed couldn't be read, `failures` times.
    pub fn put(
        podcasts: &Podcasts,
        show: u64,
        name: &str,
        ago: i64,
        listed: Option<usize>,
        failures: usize,
    ) {
        let feed = format!("https://feeds.good{show}.com/{show}.xml");
        let when = now() - ago * 86_400;
        let mut heard = Heard {
            country: "gb".into(),
            name: Some(name.into()),
            apple: Some(feed.clone()),
            feeds: Vec::new(),
            sure: None,
            last: Some(match listed {
                Some(1..) => "passed",
                Some(0) => "none",
                None => "couldn't check",
            }),
        };
        if let Some(listed) = listed {
            let facts = Facts {
                episodes: 185,
                listed,
                language: Some("en-GB".into()),
                name: None,
            };
            heard.feeds = vec![(feed.clone(), Some(facts))];
        }
        podcasts.note_at(show, &heard, when);
        heard.feeds = vec![(feed, None)];
        for _ in 0..failures {
            podcasts.note_at(show, &heard, when);
        }
    }

    fn some() -> (TempDir, Podcasts) {
        let dir = tempfile::tempdir().unwrap();
        let podcasts = Podcasts::fixed(Some(dir.path().join("podcasts.db")), true);
        put(&podcasts, 1, "Darknet Diaries", 0, Some(179), 0);
        put(&podcasts, 2, "Stuff You Should Know", 2, Some(2953), 0);
        put(&podcasts, 3, "Huberman Lab", 3, Some(0), 0);
        put(&podcasts, 4, "Harbour Lights Radio", 40, Some(96), 2);
        put(&podcasts, 5, "Évening Café Club", 50, Some(12), 0);
        podcasts.change(5, Change::Use(false)).unwrap();
        // Apple was asked, and nothing's been read.
        put(&podcasts, 6, "the Rest Is History", 9, None, 0);
        (dir, podcasts)
    }

    fn rows(page: &mut Page, w: u16, h: u16) -> Vec<String> {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| page.draw(f, true)).unwrap();
        let buf = term.backend().buffer();
        (0..h)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect())
            .collect()
    }

    fn press(page: &mut Page, code: KeyCode) -> Act {
        page.take(Event::Key(code.into()), &mut |_| None).0
    }

    fn type_in(page: &mut Page, words: &str) {
        for c in words.chars() {
            press(page, KeyCode::Char(c));
        }
    }

    fn listed(page: &Page) -> Vec<u64> {
        page.listed.iter().map(|i| page.all[*i].show).collect()
    }

    #[test]
    fn each_state_is_told_apart() {
        let (_dir, podcasts) = some();
        let mut page = Page::new(&podcasts);
        for (w, off, none) in [(100, "Turned off", "None listed"), (59, "Off", "None")] {
            let shown = rows(&mut page, w, 30);
            let row = |name: &str| {
                let row = shown.iter().find(|r| r.contains(name)).unwrap();
                let after = row.split_once(name).unwrap().1;
                let words: Vec<&str> = after.trim_matches([' ', '│']).split("  ").collect();
                let words = words.into_iter().map(str::trim).filter(|w| !w.is_empty());
                words.collect::<Vec<_>>().join("|")
            };
            assert!(
                row("Darknet Diaries").starts_with("179 listed"),
                "{shown:#?}"
            );
            assert!(row("Darknet Diaries").ends_with("today"), "{shown:#?}");
            assert!(row("Stuff You Should Know").starts_with("2,953 listed"));
            assert!(row("Huberman Lab").starts_with(none));
            assert!(row("Harbour Lights Radio").starts_with("Can't reach"));
            assert!(row("Évening Café Club").starts_with(off));
            assert!(row("the Rest Is History").starts_with("Not checked"));
            assert!(shown[0].contains("Podcast sources  6 "), "{}", shown[0]);
            assert!(shown.iter().any(|r| r.contains("6 podcasts")));
            assert!(shown[29].contains("⏎  Open   /  Search   s  Sort") || cfg!(windows));
            assert!(shown[29].contains("Esc  Done"));
        }
        let mut none = podcasts.one(1).unwrap();
        none.now.clear();
        assert_eq!(State::of(&none), State::NoFeed);
    }

    #[test]
    fn searching_ignores_capitals_and_accents() {
        let (_dir, podcasts) = some();
        let mut page = Page::new(&podcasts);
        type_in(&mut page, "/cafe");
        assert_eq!(listed(&page), [5]);
        assert!(
            rows(&mut page, 59, 24)
                .iter()
                .any(|r| r.contains("1 of 6 podcasts"))
        );
        // Esc clears it, goes to the list, and then leaves.
        assert_eq!(press(&mut page, KeyCode::Esc), Act::Nothing);
        assert_eq!(listed(&page).len(), 6);
        assert_eq!(press(&mut page, KeyCode::Esc), Act::Nothing);
        assert!(page.in_list);
        assert_eq!(press(&mut page, KeyCode::Esc), Act::Back);
        // A letter that isn't a key goes in the box, from the list too.
        type_in(&mut page, "RADIO light");
        assert_eq!(listed(&page), [4]);
        type_in(&mut page, "zz");
        assert!(
            rows(&mut page, 59, 24)
                .iter()
                .any(|r| r.contains("No podcast is called \"RADIO lightzz\"."))
        );
        assert_eq!(press(&mut page, KeyCode::Enter), Act::Open);
        assert_eq!(page.podcast(), None);
        // What's typed isn't taken for instructions.
        press(&mut page, KeyCode::Esc);
        type_in(&mut page, "\" OR name:*");
        assert!(listed(&page).is_empty());
        let (act, _) = page.take(Event::Paste("huberman".into()), &mut |_| None);
        assert_eq!(act, Act::Nothing);
    }

    #[test]
    fn each_sort_orders_as_it_says() {
        let (_dir, podcasts) = some();
        let mut page = Page::new(&podcasts);
        let mut sorted = |sort| {
            page.sort = sort;
            page.list();
            listed(&page)
        };
        // Harbour before Huberman, whatever the capitals.
        assert_eq!(sorted(0), [1, 4, 3, 2, 6, 5]);
        assert_eq!(sorted(1), [1, 2, 3, 6, 4, 5]);
        assert_eq!(sorted(2), [2, 1, 4, 5, 3, 6]);
        assert_eq!(sorted(3), [4, 1, 3, 2, 6, 5]);
        // From the menu.
        page.sort = 0;
        press(&mut page, KeyCode::Char('s'));
        assert!(
            rows(&mut page, 59, 24)
                .iter()
                .any(|r| r.contains("Needs attention first"))
        );
        press(&mut page, KeyCode::Down);
        press(&mut page, KeyCode::Down);
        press(&mut page, KeyCode::Enter);
        assert_eq!((page.sort, page.podcast().unwrap().show), (2, 2));
        press(&mut page, KeyCode::Char('s'));
        assert_eq!(press(&mut page, KeyCode::Esc), Act::Nothing);
        assert_eq!((page.sort, page.sorting), (2, None));
    }

    /// Anyone can write one.
    #[test]
    fn a_strange_name_is_shown_safely() {
        let dir = tempfile::tempdir().unwrap();
        let podcasts = Podcasts::fixed(Some(dir.path().join("podcasts.db")), true);
        put(&podcasts, 123_456, " ", 0, Some(1), 0);
        put(&podcasts, 2, &"Long ".repeat(200), 0, Some(1), 0);
        put(&podcasts, 3, "Red\x1b[31m\nalert\u{7}", 0, Some(1), 0);
        put(
            &podcasts,
            4,
            "灯台守のラジオ番組と海の物語とそのほかのたくさんの話",
            0,
            Some(1),
            0,
        );
        let mut page = Page::new(&podcasts);
        for (w, h) in [(59, 24), (100, 30)] {
            let shown = rows(&mut page, w, h).join("\n");
            assert!(shown.contains("Podcast 123456"), "{shown}");
            assert!(shown.contains("Long Long"), "{shown}");
            assert!(shown.contains('…') || w > 59, "{shown}");
            assert!(shown.contains("Red[31m alert"), "{shown}");
            assert!(!shown.contains(['\x1b', '\u{7}']));
            // Nothing's pushed off its column.
            let ends = shown.lines().filter(|r| r.contains("1 listed"));
            assert!(
                ends.clone().all(|r| r.trim_end().ends_with("today  │")),
                "{shown}"
            );
            assert_eq!(ends.count(), 4);
        }
    }

    #[test]
    fn a_long_list_scrolls_with_the_one_that_is_chosen() {
        let dir = tempfile::tempdir().unwrap();
        let podcasts = Podcasts::fixed(Some(dir.path().join("podcasts.db")), true);
        for show in 1..=60 {
            put(&podcasts, show, &format!("Show {show:02}"), 1, Some(3), 0);
        }
        let mut page = Page::new(&podcasts);
        let shown = rows(&mut page, 59, 24).join("\n");
        assert!(shown.contains("60 podcasts, 14 shown"), "{shown}");
        assert!(shown.contains('┃'), "{shown}");
        for _ in 0..30 {
            press(&mut page, KeyCode::Down);
        }
        let shown = rows(&mut page, 59, 24).join("\n");
        assert!(
            shown.contains("Show 31") && !shown.contains("Show 01"),
            "{shown}"
        );
        press(&mut page, KeyCode::PageDown);
        press(&mut page, KeyCode::End);
        assert!(rows(&mut page, 59, 24).join("\n").contains("Show 60"));
        assert_eq!(page.podcast().unwrap().show, 60);
        press(&mut page, KeyCode::Home);
        assert!(rows(&mut page, 59, 24).join("\n").contains("Show 01"));
    }

    #[test]
    fn with_none_it_says_how_to_have_some() {
        let mut page = Page::new(&Podcasts::fixed(None, false));
        page.remembering = false;
        let shown = rows(&mut page, 100, 20).join("\n");
        assert!(shown.contains("No podcasts yet."), "{shown}");
        assert!(
            shown.contains("To list the ones you use, turn on"),
            "{shown}"
        );
        page.remembering = true;
        let shown = rows(&mut page, 100, 20).join("\n");
        assert!(
            shown.contains("They'll be listed here as you use them."),
            "{shown}"
        );
        // One that can't be read isn't none.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("podcasts.db");
        std::fs::write(&path, [b'?'; 100]).unwrap();
        let mut page = Page::new(&Podcasts::fixed(Some(path), true));
        let shown = rows(&mut page, 100, 20).join("\n");
        assert!(
            shown.contains("Couldn't read your podcasts: its file is damaged."),
            "{shown}"
        );
        assert!(!shown.contains("No podcasts yet."), "{shown}");
    }

    #[test]
    fn any_size_of_screen_will_do() {
        let (_dir, podcasts) = some();
        let mut page = Page::new(&podcasts);
        for w in [1, 5, 20, 40, 59, 61, 100, 200] {
            for h in [1, 2, 5, 8, 12, 24, 60] {
                for keys in ["", "s", "?", "/", "x"] {
                    type_in(&mut page, keys);
                    rows(&mut page, w, h);
                    press(&mut page, KeyCode::Esc);
                    press(&mut page, KeyCode::Esc);
                }
            }
        }
    }
}
