//! A podcast's addresses, from its page: setting one, the order they're tried
//! in, and those it had before. Nothing here changes one until it's been
//! checked and a person has said yes.

use std::collections::VecDeque;
use std::time::Duration;

use anyhow::Result;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::{DefaultTerminal, Frame};

use crate::checking::{self, Checking, Closed, Ending, Verdict};
use crate::dates::Day;
use crate::field::{self, Field, Look};
use crate::look::{
    self, AMBER, ENTER, LINK, MUTED, RED, banded, boxed, capped, cut, green, marker,
};
use crate::podcasts::{Change, Heard, Podcast, Podcasts, Source, Whose};
use crate::progress::{CROSS, TICK};
use crate::publisher::{self, Why};
use crate::same::{self, Compared};
use crate::sources::{Left, name_of};
use crate::typing::{self, Run, typed};
use crate::web::Address;
use crate::{cleanup, links, podcasts, viewer};

/// What an address is being given for.
#[derive(Clone, Debug, PartialEq)]
pub enum For {
    /// To be tried first.
    First,
    /// To be tried after the others of theirs.
    Another,
    /// An earlier one, to be tried first again.
    Again(Source),
}

impl For {
    fn label(&self) -> &'static str {
        match self {
            For::First => "Change address",
            For::Another => "Add an address",
            For::Again(_) => "Restore address",
        }
    }

    fn change(&self, at: &Address, confirmed: bool) -> Change {
        let url = at.url();
        match self {
            For::First => Change::First { url, confirmed },
            For::Another => Change::Another { url, confirmed },
            For::Again(earlier) => Change::Restore {
                id: earlier.id,
                confirmed,
            },
        }
    }
}

/// What came of it.
#[derive(Debug, PartialEq, Eq)]
pub enum Set {
    Changed,
    Kept,
    Quit,
    /// It couldn't be, and why.
    Trouble(String),
}

/// Ask for an address, or take the earlier one, check it, and use it if that's
/// what's wanted.
///
/// `new`: what's known of the podcast, if it isn't kept yet. It is once there's
/// an address to keep with it.
pub fn set(
    terminal: &mut DefaultTerminal,
    podcasts: &Podcasts,
    podcast: &Podcast,
    what: &For,
    new: Option<&Heard>,
) -> Result<Set> {
    let mut asking = Asking::for_address(podcast, what);
    loop {
        let at = match what {
            For::Again(earlier) => match Address::read(&earlier.url) {
                Some(at) => at,
                None => return Ok(Set::Trouble(links::NOT_PUBLIC.into())),
            },
            _ => match asking.ask(terminal)? {
                Asked::For(at) => at,
                Asked::Back => return Ok(Set::Kept),
                Asked::Quit => return Ok(Set::Quit),
            },
        };
        let above = |width| match what {
            For::Again(earlier) => {
                let shown = links::shown(&earlier.url, true);
                checking::titled(name_of(podcast), shown)(width)
            }
            _ => asking.above(width, None),
        };
        let checking = Checking {
            label: what.label(),
            above: &above,
            headings: None,
            steps: publisher::CHECK,
            note: "Nothing changes until you say yes.",
        };
        let (compared, closed) = checking.run(
            terminal,
            |say, ask| publisher::check_address(&at, podcast, say, ask),
            |compared| ending(compared, what),
        )?;
        let again = matches!(what, For::Again(_));
        match closed {
            Closed::Quit => return Ok(Set::Quit),
            // Stopped before it was over: there's still what was typed.
            Closed::Back if compared.is_none() && !again => {}
            Closed::Back => return Ok(Set::Kept),
            Closed::With(KeyCode::Char('e')) => {}
            Closed::With(_) => {
                let Some(Ok(compared)) = compared else {
                    return Ok(Set::Kept);
                };
                let sure = compared.verdict() == same::Verdict::Confirmed;
                let change = what.change(&at, sure);
                let changed = cleanup::deliver(|| {
                    if let Some(new) = new {
                        podcasts.add(podcast.show, new)?;
                    }
                    podcasts.change(podcast.show, change)
                });
                return Ok(match changed {
                    Ok(()) => Set::Changed,
                    Err(e) => Set::Trouble(format!("Couldn't change that: {e}.")),
                });
            }
        }
    }
}

const EDIT: (KeyCode, &str) = (KeyCode::Char('e'), "Edit it");

/// What's said of an address that's been checked, and what can be done.
fn ending(compared: &Result<Compared, Why>, what: &For) -> Ending {
    use same::Verdict::{Confirmed, Different, NameOnly, Same};
    let typed = !matches!(what, For::Again(_));
    let esc = if *what == For::Another {
        "Don't add"
    } else {
        "Keep old"
    };
    let yes: &[(KeyCode, &str)] = match what {
        For::Another => &[(KeyCode::Enter, "Add it")],
        _ => &[(KeyCode::Enter, "Use it")],
    };
    let anyway: &[(KeyCode, &str)] = match what {
        For::Another => &[EDIT, (KeyCode::Char('u'), "Add anyway")],
        For::First => &[EDIT, (KeyCode::Char('u'), "Use anyway")],
        For::Again(_) => &[(KeyCode::Char('u'), "Use anyway")],
    };
    let (verdict, more, keys) = match compared.as_ref().map(Compared::verdict) {
        Ok(Confirmed) => (
            Verdict::Good("This is the podcast's own feed.".into()),
            "",
            yes,
        ),
        Ok(Same) => (
            Verdict::Good("This looks like the same podcast.".into()),
            "Apple and the podcast's own feed don't mention this address, so Transclip can't be certain. It will show as not confirmed.",
            yes,
        ),
        Ok(NameOnly) => (
            Verdict::Look("This may be the same podcast.".into()),
            "It has the same name, but the podcast's other feed can't be read to compare them. It will show as not confirmed.",
            yes,
        ),
        Ok(Different) => (
            Verdict::Look("This looks like a different podcast.".into()),
            "Check the address. Transclip would only use a transcript from it if the audio file, time and title all match your episode.",
            anyway,
        ),
        Err(why) => (
            Verdict::Bad(match why {
                Why::Proxy => why.line(),
                _ => "No podcast feed can be read there just now.".into(),
            }),
            "",
            if typed { &[EDIT][..] } else { &[] },
        ),
    };
    Ending {
        verdict,
        more,
        keys,
        esc,
        page: None,
    }
}

/// What came of adding a podcast.
#[derive(Debug, PartialEq, Eq)]
pub enum Added {
    New(u64),
    /// It's there already.
    There(u64),
    Not,
    Quit,
    Trouble(String),
}

/// Ask for a podcast by its link, look it up, and keep it if that's what's
/// wanted.
pub fn add(terminal: &mut DefaultTerminal, podcasts: &Podcasts) -> Result<Added> {
    const LABEL: &str = "Add a podcast";
    let mut asking = Asking {
        label: LABEL,
        name: String::new(),
        how: "Paste the podcast's link from Apple Podcasts. A link to one of its episodes will do.",
        placeholder: "https://podcasts.apple.com/",
        does: "Look it up",
        esc: "Back",
        read: Box::new(links::podcast),
        field: Field::new(),
        wrong: None,
    };
    loop {
        let (show, country) = match asking.ask(terminal)? {
            Asked::For(podcast) => podcast,
            Asked::Back => return Ok(Added::Not),
            Asked::Quit => return Ok(Added::Quit),
        };
        match podcasts.kept() {
            Ok(kept) if kept.iter().any(|p| p.show == show) => return Ok(Added::There(show)),
            Ok(_) => {}
            Err(e) => return Ok(Added::Trouble(format!("Couldn't add it: {e}."))),
        }
        let above = |width| asking.above(width, None);
        let checking = Checking {
            label: LABEL,
            above: &above,
            headings: None,
            steps: publisher::LOOK_UP,
            note: "Nothing is added until you say yes.",
        };
        let (looked, closed) = checking.run(
            terminal,
            |say, ask| publisher::look_up(show, &country, say, ask),
            |(looked, heard)| add_ending(looked, heard),
        )?;
        let heard = match (closed, looked) {
            (Closed::Quit, _) => return Ok(Added::Quit),
            (Closed::Back, Some(_)) => return Ok(Added::Not),
            (Closed::With(KeyCode::Enter), Some((looked, heard))) => match looked {
                Err(Why::NoFeed) => return add_with_an_address(terminal, podcasts, show, &heard),
                _ => heard,
            },
            // Stopped, or something else is to be looked up.
            _ => continue,
        };
        return Ok(match cleanup::deliver(|| podcasts.add(show, &heard)) {
            Ok(()) => Added::New(show),
            Err(e) => Added::Trouble(format!("Couldn't add it: {e}.")),
        });
    }
}

/// One whose feed Apple doesn't say where to find, if its address is known.
fn add_with_an_address(
    terminal: &mut DefaultTerminal,
    podcasts: &Podcasts,
    show: u64,
    heard: &Heard,
) -> Result<Added> {
    let podcast = Podcast::new(show, heard);
    Ok(
        match set(terminal, podcasts, &podcast, &For::First, Some(heard))? {
            Set::Changed => Added::New(show),
            Set::Kept => Added::Not,
            Set::Quit => Added::Quit,
            Set::Trouble(why) => Added::Trouble(why),
        },
    )
}

/// What's said of a podcast that's been looked up, and what can be done.
fn add_ending(looked: &Result<(), Why>, heard: &Heard) -> Ending {
    const ADD: &[(KeyCode, &str)] = &[(KeyCode::Enter, "Add it")];
    let name = podcasts::clean_name(heard.name.as_deref().unwrap_or_default());
    let name = match name.trim() {
        "" => "This podcast".to_string(),
        name => name.to_string(),
    };
    let (verdict, more, keys) = match looked {
        Ok(()) => (
            Verdict::Good(name),
            "It stays in this list whether or not podcasts are remembered.",
            ADD,
        ),
        Err(Why::FeedUnread) => (
            Verdict::Look(name),
            "Its feed can't be read just now. You can still add it, and Transclip looks again when you use it.",
            ADD,
        ),
        Err(Why::NoFeed) => (
            Verdict::Look(name),
            "Apple doesn't say where this podcast's feed is. If you know its address, you can paste it.",
            &[(KeyCode::Enter, "Paste its address")][..],
        ),
        Err(why) => (Verdict::Bad(why.line()), "", &[][..]),
    };
    Ending {
        verdict,
        more,
        keys,
        esc: if keys.is_empty() { "Back" } else { "Don't add" },
        page: None,
    }
}

/// Reads what's typed, or says why it won't do.
type Read<'a, T> = Box<dyn Fn(&str) -> Result<T, &'static str> + 'a>;

/// The page an address or a link is typed or pasted in.
struct Asking<'a, T> {
    label: &'static str,
    /// The podcast's, if it's known.
    name: String,
    how: &'static str,
    placeholder: &'static str,
    /// What Enter does, and Esc.
    does: &'static str,
    esc: &'static str,
    /// What's in it, or why it won't do.
    read: Read<'a, T>,
    field: Field,
    wrong: Option<&'static str>,
}

/// What was answered.
#[derive(Debug, PartialEq, Eq)]
enum Asked<T> {
    For(T),
    Back,
    Quit,
}

impl<'a> Asking<'a, Address> {
    fn for_address(podcast: &'a Podcast, what: &'a For) -> Asking<'a, Address> {
        let another = *what == For::Another;
        let read = move |typed: &str| {
            let at = links::feed_address(typed)?;
            let is_at = |s: &Source| Address::read(&s.url).as_ref() == Some(&at);
            match podcast.now.iter().position(is_at) {
                Some(0) => Err("That's the address it uses now."),
                Some(_) if another => Err("That's one of its addresses already."),
                _ => Ok(at),
            }
        };
        Asking {
            label: what.label(),
            name: name_of(podcast),
            how: "Paste the new feed address. Nothing changes until you say yes.",
            placeholder: "https://",
            does: "Check it",
            esc: match another || podcast.now.is_empty() {
                true => "Back",
                false => "Keep old",
            },
            read: Box::new(read),
            field: Field::new(),
            wrong: None,
        }
    }
}

impl<T> Asking<'_, T> {
    fn ask(&mut self, terminal: &mut DefaultTerminal) -> Result<Asked<T>> {
        let mut next: Option<Event> = None;
        loop {
            let cursor = self.field.blink();
            cleanup::draw(terminal, |f| self.draw(f, cursor))?;
            let event = match next.take() {
                Some(event) => event,
                None if event::poll(field::stays_for(Some(&self.field)))? => typing::read()?,
                None => continue,
            };
            let (asked, behind) = self.take(event, &mut typing::right_behind);
            next = behind;
            if let Some(asked) = asked {
                return Ok(asked);
            }
        }
    }

    /// Returns what's answered, and an event that came behind it that isn't
    /// part of it.
    fn take(
        &mut self,
        event: Event,
        behind: &mut impl FnMut(Duration) -> Option<Event>,
    ) -> (Option<Asked<T>>, Option<Event>) {
        let k = match event {
            Event::Paste(pasted) => {
                self.paste(pasted.trim());
                return (None, None);
            }
            Event::Key(k) if k.kind == KeyEventKind::Press => k,
            _ => return (None, None),
        };
        if viewer::is_ctrl_c(&k) {
            return (Some(Asked::Quit), None);
        }
        if let Some(first) = typed(&k).filter(|c| *c != '\n') {
            let run = Run::from(first, behind);
            // A paste that comes as so many keys, and not typing in a bunch.
            match run.words.contains("://") || run.is_a_link() {
                true => self.paste(&run.words),
                false => self.put(&run.words),
            }
            let entered = run.enter.then(|| self.enter()).flatten();
            return (entered, run.next);
        }
        let asked = match k.code {
            KeyCode::Esc => Some(Asked::Back),
            KeyCode::Enter => self.enter(),
            _ => {
                self.field.key(&k);
                None
            }
        };
        (asked, None)
    }

    /// One that's whole takes the place of what was there. After it, it could
    /// be sent, with whatever code is in it, to the site that was.
    fn paste(&mut self, words: &str) {
        // "feed.xml?a=1" looks like a site's address, but no site's name ends
        // so: after a "/" it's a file's.
        const FILES: [&str; 8] = ["xml", "rss", "atom", "json", "php", "html", "aspx", "cgi"];
        let site = links::feed_address(words) != Err(links::NOT_A_FEED);
        let name = words.split(['?', '#']).next().unwrap_or_default();
        let ending = name.rsplit('.').next().unwrap_or_default();
        let file = !name.contains('/') && FILES.contains(&ending.to_ascii_lowercase().as_str());
        let part = file && self.field.text().ends_with('/');
        if (site && !part) || links::podcast(words).is_ok() {
            self.field.clear();
        }
        self.put(words);
    }

    fn put(&mut self, words: &str) {
        self.wrong = None;
        self.field.insert(words);
    }

    fn enter(&mut self) -> Option<Asked<T>> {
        if self.field.is_empty() {
            return None;
        }
        match (self.read)(self.field.text()) {
            Ok(it) => Some(Asked::For(it)),
            Err(wrong) => {
                self.wrong = Some(wrong);
                None
            }
        }
    }

    /// The podcast, and what's in the box, with the cursor if it's being typed.
    fn above(&self, width: usize, typing: Option<bool>) -> Vec<Line<'static>> {
        let mut lines = Vec::new();
        if !self.name.is_empty() {
            lines.push(Line::styled(cut(&self.name, width), look::text().bold()));
            lines.push(Line::default());
        }
        if typing.is_some() {
            lines.extend(wrap(self.how, width, Style::new().fg(look::faint())));
            lines.push(Line::default());
        }
        let field = Look {
            label: "",
            placeholder: self.placeholder,
            key: Some(ENTER),
            glow: Default::default(),
            focus: typing,
            ..Look::default()
        };
        lines.extend(self.field.lines(width, &field));
        lines
    }

    fn draw(&self, f: &mut Frame, cursor: bool) {
        let area = look::above_keys(capped(f.area()));
        let width = area.width.saturating_sub(4).max(10) as usize;
        let mut lines = self.above(width, Some(cursor));
        if let Some(wrong) = self.wrong {
            lines.push(Line::default());
            lines.extend(wrap(wrong, width, Style::new().fg(AMBER)));
        }
        let room = (area.height as usize).saturating_sub(2);
        lines.drain(..lines.len().saturating_sub(room));
        let frame = boxed(self.label, None);
        let frame = look::edges(
            f,
            look::fitting(area, lines.len()),
            frame,
            &[(ENTER, self.does)],
            ("Esc", self.esc),
        );
        look::fitted(f, area, frame, lines);
    }
}

fn wrap(words: &str, width: usize, style: Style) -> Vec<Line<'static>> {
    let lines = textwrap::wrap(words, width.max(8)).into_iter();
    lines.map(|l| Line::styled(l.into_owned(), style)).collect()
}

/// Which of its addresses a page is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Which {
    /// Those in use, in the order they're tried.
    Now,
    Earlier,
}

/// Something on one of those pages that can be chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    Address(usize),
    Add,
    Automatic,
}

/// What a key asks for that needs the screen.
#[derive(Clone, Debug, PartialEq)]
enum Act {
    Nothing,
    Back,
    Quit,
    Test(Source),
    Set(For),
}

pub struct Page {
    podcast: Podcast,
    today: Option<Day>,
    which: Which,
    chosen: usize,
    /// While one is being moved, how they were.
    moving: Option<Vec<Source>>,
    /// Asking whether to forget this one, by its id.
    forgetting: Option<i64>,
    /// Something done, or what went wrong.
    said: Option<(String, bool)>,
}

impl Page {
    pub fn new(podcast: Podcast, today: Option<Day>, which: Which) -> Page {
        Page {
            podcast,
            today,
            which,
            chosen: 0,
            moving: None,
            forgetting: None,
            said: None,
        }
    }

    /// Show it until it's left.
    pub fn ask(&mut self, terminal: &mut DefaultTerminal, podcasts: &Podcasts) -> Result<Left> {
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
            let Event::Key(k) = event else { continue };
            if k.kind != KeyEventKind::Press || (!alone && typed(&k).is_some()) {
                continue;
            }
            match self.key(&k, podcasts) {
                Act::Nothing => {}
                Act::Back => return Ok(Left::Done),
                Act::Quit => return Ok(Left::Quit),
                Act::Test(source) => {
                    let tested = crate::source::test(terminal, podcasts, &self.podcast, &source);
                    if tested? == Left::Quit {
                        return Ok(Left::Quit);
                    }
                }
                Act::Set(what) => match set(terminal, podcasts, &self.podcast, &what, None)? {
                    Set::Quit => return Ok(Left::Quit),
                    Set::Kept => {}
                    Set::Changed if self.which == Which::Earlier => {
                        let said = "It's tried first from now on.";
                        self.said = Some((said.into(), true));
                    }
                    Set::Changed => {}
                    Set::Trouble(why) => self.said = Some((why, false)),
                },
            }
            self.read(podcasts);
        }
    }

    /// How it is now, but for one that's half moved.
    fn read(&mut self, podcasts: &Podcasts) {
        let chosen = self.source().map(|s| s.id);
        if self.moving.is_none()
            && let Some(podcast) = podcasts.listed(self.podcast.show)
        {
            self.podcast = podcast;
        }
        // On the same one, wherever it is now: another Transclip can have
        // changed them.
        let mut sources = self.sources().iter();
        if let Some(at) = sources.position(|s| Some(s.id) == chosen) {
            self.chosen = at;
        }
        let there = |id: &i64| self.sources().iter().any(|s| s.id == *id);
        self.forgetting = self.forgetting.filter(there);
        self.chosen = self.chosen.min(self.rows().len().saturating_sub(1));
    }

    fn sources(&self) -> &[Source] {
        match self.which {
            Which::Now => &self.podcast.now,
            Which::Earlier => &self.podcast.earlier,
        }
    }

    fn rows(&self) -> Vec<Row> {
        let mut rows: Vec<Row> = (0..self.sources().len()).map(Row::Address).collect();
        if self.which == Which::Now {
            rows.push(Row::Add);
            if self.sources().iter().any(|s| s.whose == Whose::You) {
                rows.push(Row::Automatic);
            }
        }
        rows
    }

    /// The one that's chosen, if that's an address.
    fn source(&self) -> Option<&Source> {
        self.sources().get(self.chosen)
    }

    fn change(&mut self, podcasts: &Podcasts, change: Change, done: &str) {
        let show = self.podcast.show;
        self.said = match cleanup::deliver(|| podcasts.change(show, change)) {
            Ok(()) if done.is_empty() => None,
            Ok(()) => Some((done.into(), true)),
            Err(e) => Some((format!("Couldn't change that: {e}."), false)),
        };
        self.read(podcasts);
    }

    fn key(&mut self, k: &KeyEvent, podcasts: &Podcasts) -> Act {
        if viewer::is_ctrl_c(k) {
            return Act::Quit;
        }
        self.said = None;
        if self.moving.is_some() {
            self.move_key(k, podcasts);
            return Act::Nothing;
        }
        if let Some(id) = self.forgetting {
            if matches!(k.code, KeyCode::Esc | KeyCode::Enter) {
                self.forgetting = None;
            }
            if k.code == KeyCode::Enter {
                self.change(podcasts, Change::DropEarlier(id), "");
            }
            return Act::Nothing;
        }
        let last = self.rows().len().saturating_sub(1);
        let row = self.rows().get(self.chosen).copied();
        let source = self.source().cloned();
        match (k.code, row, source) {
            (KeyCode::Esc | KeyCode::Backspace, ..) => return Act::Back,
            (KeyCode::Up, ..) => self.chosen = self.chosen.saturating_sub(1),
            (KeyCode::Down, ..) => self.chosen = (self.chosen + 1).min(last),
            (KeyCode::Home, ..) => self.chosen = 0,
            (KeyCode::End, ..) => self.chosen = last,
            // Esc and a key right behind it can arrive as Alt and that key.
            _ if typing::held(k) => {}
            (KeyCode::Enter, _, Some(source)) => {
                return match self.which {
                    Which::Now => Act::Test(source),
                    Which::Earlier => Act::Set(For::Again(source)),
                };
            }
            (KeyCode::Enter, Some(Row::Add), _) => return Act::Set(For::Another),
            (KeyCode::Enter, Some(Row::Automatic), _) => {
                let done = "Yours are in Earlier addresses, if you want them back.";
                self.change(podcasts, Change::Automatic, done);
                self.chosen = 0;
            }
            (KeyCode::Char('m' | 'M'), _, Some(_))
                if self.which == Which::Now && self.sources().len() > 1 =>
            {
                self.moving = Some(self.podcast.now.clone());
            }
            (KeyCode::Char('r' | 'R' | 'x' | 'X'), _, Some(source)) => match self.which {
                Which::Earlier => self.forgetting = Some(source.id),
                Which::Now if source.whose == Whose::You => {
                    let done = "It's in Earlier addresses, if you want it back.";
                    self.change(podcasts, Change::Remove(source.id), done);
                }
                Which::Now => {}
            },
            _ => {}
        }
        Act::Nothing
    }

    fn move_key(&mut self, k: &KeyEvent, podcasts: &Podcasts) {
        let last = self.podcast.now.len() - 1;
        let to = match k.code {
            KeyCode::Up => self.chosen.saturating_sub(1),
            KeyCode::Down => (self.chosen + 1).min(last),
            KeyCode::Home => 0,
            KeyCode::End => last,
            KeyCode::Enter if !typing::held(k) => {
                self.moving = None;
                let id = self.podcast.now[self.chosen].id;
                let to = self.chosen;
                self.change(podcasts, Change::Move { id, to }, "");
                return;
            }
            KeyCode::Esc => {
                let id = self.podcast.now[self.chosen].id;
                if let Some(was) = self.moving.take() {
                    self.chosen = was.iter().position(|s| s.id == id).unwrap_or(0);
                    self.podcast.now = was;
                }
                return;
            }
            _ => return,
        };
        let moved = self.podcast.now.remove(self.chosen);
        self.podcast.now.insert(to, moved);
        self.chosen = to;
    }

    fn draw(&self, f: &mut Frame) {
        let area = look::above_keys(capped(f.area()));
        let width = area.width.saturating_sub(4).max(10) as usize;
        let (label, about) = match self.which {
            Which::Now => (
                "Other addresses",
                "Tried in this order, until one has the episode.",
            ),
            Which::Earlier => (
                "Earlier addresses",
                "Addresses this podcast used before. Restoring one checks it first, like a new one.",
            ),
        };
        let mut lines = vec![Line::styled(
            format!(" {}", cut(&name_of(&self.podcast), width.saturating_sub(1))),
            look::text().bold(),
        )];
        lines.push(Line::default());
        let set_in = |lines: Vec<Line<'static>>| {
            lines.into_iter().map(|mut l| {
                l.spans.insert(0, Span::raw(" "));
                l
            })
        };
        lines.extend(set_in(wrap(about, width.saturating_sub(2), look::text())));
        if let Some((said, well)) = &self.said {
            let style = Style::new().fg(if *well { green() } else { RED });
            lines.push(Line::default());
            lines.extend(set_in(wrap(said, width.saturating_sub(2), style)));
        }
        lines.push(Line::default());
        if self.which == Which::Earlier && self.sources().is_empty() {
            lines.push(Line::styled(" None yet.", Style::new().fg(MUTED)));
        }
        let mut lit = 0;
        for (at, row) in self.rows().into_iter().enumerate() {
            let chosen = at == self.chosen;
            if chosen {
                lit = lines.len();
            }
            match row {
                Row::Address(i) => {
                    lines.extend(self.address(i, chosen, width));
                    lines.push(Line::default());
                }
                Row::Add => lines.push(link("Add another address", chosen, width)),
                Row::Automatic => {
                    lines.push(link("Go back to the automatic address", chosen, width));
                }
            }
        }
        // As much as there's room for, with what's chosen in it.
        let room = (area.height as usize).saturating_sub(2).max(1);
        let from = match lit + 2 > room {
            true => (lit + 2 - room).min(lines.len().saturating_sub(room)),
            false => 0,
        };
        let frame = boxed(label, None);
        let (left, esc) = self.keys();
        let frame = look::edges(f, area, frame, &left, ("Esc", esc));
        let shown: Vec<_> = lines.into_iter().skip(from).collect();
        f.render_widget(Paragraph::new(shown).block(frame), area);
    }

    fn keys(&self) -> (Vec<(&'static str, &'static str)>, &'static str) {
        let row = self.rows().get(self.chosen).copied();
        if self.moving.is_some() {
            return (
                vec![("↑↓", "Move it"), (ENTER, "Put it here")],
                "Put it back",
            );
        }
        if self.forgetting.is_some() {
            return (vec![(ENTER, "Remove it")], "Keep it");
        }
        let keys = match (self.which, row) {
            (_, None) => vec![],
            (Which::Earlier, _) => vec![(ENTER, "Restore"), ("r", "Remove")],
            (_, Some(Row::Add)) => vec![(ENTER, "Add")],
            (_, Some(Row::Automatic)) => vec![(ENTER, "Go back")],
            (_, Some(Row::Address(i))) => {
                let mut keys = vec![(ENTER, "Test")];
                if self.sources().len() > 1 {
                    keys.push(("m", "Move"));
                }
                if self.sources()[i].whose == Whose::You {
                    keys.push(("r", "Remove"));
                }
                keys
            }
        };
        (keys, "Back")
    }

    /// An address, and under it whose it is.
    fn address(&self, i: usize, chosen: bool, width: usize) -> [Line<'static>; 2] {
        let wide = textwrap::core::display_width;
        let source = &self.sources()[i];
        let yours = source.whose == Whose::You;
        let day = |when: Option<crate::dates::When>| {
            let day = when?.day;
            Some(
                self.today
                    .map_or_else(|| day.written(), |today| day.short(today)),
            )
        };
        let (number, under, right, colour) = match self.which {
            Which::Now => {
                let sure = if source.confirmed || !yours {
                    "confirmed"
                } else {
                    "not confirmed"
                };
                let whose = match (yours, day(source.since)) {
                    (true, Some(day)) => format!("Set by you, {day}"),
                    (true, None) => "Set by you".into(),
                    (false, _) => "From Apple Podcasts".into(),
                };
                let (right, colour) = match (source.failures, source.tried) {
                    (1.., _) => (format!("{CROSS} can't reach"), AMBER),
                    (0, Some(_)) => (format!("{TICK} working"), green()),
                    (0, None) => ("not checked".into(), MUTED),
                };
                let number = format!("{:>2}  ", i + 1);
                (number, format!("{whose} · {sure}"), right, colour)
            }
            Which::Earlier => {
                let whose = if yours {
                    "set by you"
                } else {
                    "from Apple Podcasts"
                };
                let until = day(source.until);
                let until = until.map_or(String::new(), |day| format!("Until {day} · "));
                let right = if chosen {
                    format!("{ENTER} Restore")
                } else {
                    String::new()
                };
                (" ".into(), format!("{until}{whose}"), right, green())
            }
        };
        let (under, under_style) = match self.forgetting == Some(source.id) {
            true => (
                "Remove it for good? It can't be restored after that.".to_string(),
                Style::new().fg(AMBER),
            ),
            false => (under, Style::new().fg(look::faint())),
        };
        let lead = 1 + wide(&number);
        let room = width.saturating_sub(lead + wide(&right) + 3).max(4);
        let url = cut(&links::shown(&source.url, yours), room);
        let gap = width.saturating_sub(lead + wide(&url) + wide(&right) + 2);
        let style = match chosen {
            true => Style::new().fg(green()).bold(),
            false => look::text(),
        };
        let spans = vec![
            marker(chosen),
            Span::styled(number, look::text()),
            Span::styled(url, style),
            Span::raw(" ".repeat(gap.max(1))),
            Span::styled(right, Style::new().fg(colour)),
            Span::raw(" "),
        ];
        let under = cut(&under, width.saturating_sub(lead));
        [
            banded(spans, chosen),
            Line::styled(format!("{}{under}", " ".repeat(lead)), under_style),
        ]
    }
}

fn link(words: &str, chosen: bool, width: usize) -> Line<'static> {
    let style = match chosen {
        true => Style::new().fg(green()).bold(),
        false => Style::new().fg(LINK),
    };
    let words = format!("› {words}");
    let gap = width.saturating_sub(4 + textwrap::core::display_width(&words));
    let spans = vec![
        marker(chosen),
        Span::raw("  "),
        Span::styled(words, style),
        Span::raw(" ".repeat(gap)),
    ];
    banded(spans, chosen)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::tests::put;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use tempfile::TempDir;

    const PRIVATE: &str = "https://mine.com/private/8f3k2j5h6g7d/feed.xml?token=SECRETCODE";

    /// A podcast with Apple's address, which doesn't answer, after two of
    /// yours; and an earlier one of each.
    fn some() -> (TempDir, Podcasts) {
        let dir = tempfile::tempdir().unwrap();
        let podcasts = Podcasts::fixed(Some(dir.path().join("podcasts.db")), true);
        put(&podcasts, 1, "Harbour Lights Radio", 3, Some(96), 0);
        let apples = |url: &str, failures| {
            let heard = Heard {
                country: "gb".into(),
                apple: Some(url.into()),
                feeds: vec![(url.into(), None); failures],
                ..Heard::default()
            };
            podcasts.note_at(1, &heard, crate::podcasts::now());
        };
        apples("https://apples.com/hlr.rss", 1);
        for (url, confirmed) in [
            ("https://old.com/feed", false),
            (PRIVATE, false),
            ("https://mirror.com/hlr", true),
        ] {
            let (url, first) = (url.to_string(), url != "https://mirror.com/hlr");
            let change = match first {
                true => Change::First { url, confirmed },
                false => Change::Another { url, confirmed },
            };
            podcasts.change(1, change).unwrap();
        }
        (dir, podcasts)
    }

    fn page(podcasts: &Podcasts, which: Which) -> Page {
        Page::new(podcasts.one(1).unwrap(), podcasts.today(), which)
    }

    fn drawn(w: u16, h: u16, draw: impl Fn(&mut Frame)) -> String {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| draw(f)).unwrap();
        let buf = term.backend().buffer();
        let row = |y| -> String { (0..w).map(|x| buf[(x, y)].symbol()).collect() };
        (0..h).map(row).collect::<Vec<_>>().join("\n")
    }

    fn shown(page: &Page, w: u16, h: u16) -> String {
        drawn(w, h, |f| page.draw(f))
    }

    fn sites(podcasts: &Podcasts) -> (String, String) {
        let one = podcasts.one(1).unwrap();
        let said = |all: &[Source]| {
            let site = |s: &Source| Address::read(&s.url).unwrap().site.replace(".com", "");
            all.iter().map(site).collect::<Vec<_>>().join(" ")
        };
        (said(&one.now), said(&one.earlier))
    }

    fn press(page: &mut Page, podcasts: &Podcasts, code: KeyCode) -> Act {
        page.key(&code.into(), podcasts)
    }

    #[test]
    fn each_address_is_shown_with_whose_it_is_and_how_it_is() {
        let (_dir, podcasts) = some();
        assert_eq!(
            sites(&podcasts),
            ("mine mirror apples".into(), "old feeds.good1".into())
        );
        for w in [59, 100] {
            let now = shown(&page(&podcasts, Which::Now), w, 34);
            for words in [
                "Other addresses",
                "Tried in this order, until one has the episode.",
                "▌ 1  mine.com/private/…/feed.xml?…",
                "Set by you, today · not confirmed",
                " 2  mirror.com/hlr",
                "Set by you, today · confirmed",
                "not checked",
                " 3  apples.com/hlr.rss",
                "can't reach",
                "From Apple Podcasts · confirmed",
                "› Add another address",
                "› Go back to the automatic address",
                "m  Move   r  Remove",
                "Esc  Back",
            ] {
                assert!(now.contains(words), "{words}: {now}");
            }
            let earlier = shown(&page(&podcasts, Which::Earlier), w, 34);
            for words in [
                "Earlier addresses",
                "Restoring one",
                "▌ old.com/feed",
                "Until today · set by you",
                "  feeds.good1.com/1.xml",
                "Until today · from Apple Podcasts",
                "r  Remove",
            ] {
                assert!(earlier.contains(words), "{words}: {earlier}");
            }
            for page in [now, earlier] {
                assert!(!page.contains("SECRETCODE") && !page.contains("8f3k2j5h6g7d"));
            }
        }
    }

    #[test]
    fn moving_works_with_plain_keys() {
        let (_dir, podcasts) = some();
        let mut page = page(&podcasts, Which::Now);
        press(&mut page, &podcasts, KeyCode::Char('m'));
        assert!(shown(&page, 59, 34).contains("Put it here"));
        press(&mut page, &podcasts, KeyCode::Down);
        assert!(shown(&page, 59, 34).contains("▌ 2  mine.com"));
        // Not until it's put there, and Esc puts it back.
        assert_eq!(sites(&podcasts).0, "mine mirror apples");
        assert_eq!(press(&mut page, &podcasts, KeyCode::Esc), Act::Nothing);
        assert!(shown(&page, 59, 34).contains("▌ 1  mine.com"));
        press(&mut page, &podcasts, KeyCode::Char('m'));
        for _ in 0..5 {
            press(&mut page, &podcasts, KeyCode::Down);
        }
        assert_eq!(press(&mut page, &podcasts, KeyCode::Enter), Act::Nothing);
        assert_eq!(sites(&podcasts).0, "mirror apples mine");
        assert!(shown(&page, 59, 34).contains("▌ 3  mine.com"));
        press(&mut page, &podcasts, KeyCode::Char('m'));
        press(&mut page, &podcasts, KeyCode::Up);
        press(&mut page, &podcasts, KeyCode::Enter);
        assert_eq!(sites(&podcasts).0, "mirror mine apples");
    }

    #[test]
    fn taking_one_away_keeps_it_as_an_earlier_one() {
        let (_dir, podcasts) = some();
        let mut page = page(&podcasts, Which::Now);
        // Apple's stays, whatever's pressed.
        page.chosen = 2;
        assert!(!shown(&page, 59, 34).contains("Remove"));
        press(&mut page, &podcasts, KeyCode::Char('x'));
        assert_eq!(sites(&podcasts).0, "mine mirror apples");
        page.chosen = 0;
        press(&mut page, &podcasts, KeyCode::Char('x'));
        assert_eq!(
            sites(&podcasts),
            ("mirror apples".into(), "mine old feeds.good1".into())
        );
        assert!(shown(&page, 100, 34).contains("It's in Earlier addresses, if you want it back."));
        page.chosen = 3;
        press(&mut page, &podcasts, KeyCode::Enter);
        assert_eq!(sites(&podcasts).0, "apples");
        let now = shown(&page, 100, 34);
        assert!(now.contains("Yours are in Earlier addresses"), "{now}");
        // Nothing of yours is left to go back from, and nothing to move.
        assert!(
            !now.contains("automatic address") && !now.contains("Move"),
            "{now}"
        );
        assert_eq!(page.chosen, 0);
    }

    #[test]
    fn each_row_opens_what_it_says() {
        let (_dir, podcasts) = some();
        let mut now = page(&podcasts, Which::Now);
        let source = now.source().unwrap().clone();
        assert_eq!(
            press(&mut now, &podcasts, KeyCode::Enter),
            Act::Test(source)
        );
        now.chosen = 3;
        assert_eq!(
            press(&mut now, &podcasts, KeyCode::Enter),
            Act::Set(For::Another)
        );
        assert_eq!(press(&mut now, &podcasts, KeyCode::Esc), Act::Back);
        let mut earlier = page(&podcasts, Which::Earlier);
        let source = earlier.source().unwrap().clone();
        assert_eq!(
            press(&mut earlier, &podcasts, KeyCode::Enter),
            Act::Set(For::Again(source))
        );
    }

    /// It can't be got back, so it asks.
    #[test]
    fn forgetting_an_earlier_one_asks_first() {
        let (_dir, podcasts) = some();
        let mut page = page(&podcasts, Which::Earlier);
        press(&mut page, &podcasts, KeyCode::Char('x'));
        let asks = shown(&page, 59, 34);
        assert!(
            asks.contains("Remove it for good?") && asks.contains("Keep it"),
            "{asks}"
        );
        press(&mut page, &podcasts, KeyCode::Char('x'));
        press(&mut page, &podcasts, KeyCode::Esc);
        assert_eq!(sites(&podcasts).1, "old feeds.good1");
        press(&mut page, &podcasts, KeyCode::Char('x'));
        press(&mut page, &podcasts, KeyCode::Enter);
        assert_eq!(sites(&podcasts).1, "feeds.good1");
        press(&mut page, &podcasts, KeyCode::Char('x'));
        press(&mut page, &podcasts, KeyCode::Enter);
        assert!(shown(&page, 59, 34).contains("None yet."));
        assert_eq!(press(&mut page, &podcasts, KeyCode::Enter), Act::Nothing);
    }

    /// Whatever's happened to the list since, it's the one that was pressed on.
    #[test]
    fn what_is_forgotten_is_what_was_asked_about() {
        let (_dir, podcasts) = some();
        let mut page = page(&podcasts, Which::Earlier);
        page.chosen = 1;
        assert!(shown(&page, 59, 34).contains("▌ feeds.good1.com"));
        let mine = podcasts.one(1).unwrap().now[0].id;
        podcasts.change(1, Change::Remove(mine)).unwrap();
        press(&mut page, &podcasts, KeyCode::Char('x'));
        page.read(&podcasts);
        let asks = shown(&page, 59, 34);
        assert!(asks.contains("▌ feeds.good1.com"), "{asks}");
        press(&mut page, &podcasts, KeyCode::Enter);
        assert_eq!(sites(&podcasts).1, "mine old");
        // If it has gone, there's nothing to ask.
        press(&mut page, &podcasts, KeyCode::Char('x'));
        let id = page.forgetting.unwrap();
        podcasts.change(1, Change::DropEarlier(id)).unwrap();
        page.read(&podcasts);
        assert_eq!(page.forgetting, None);
    }

    /// Another Transclip can have changed them meanwhile.
    #[test]
    fn a_change_that_cannot_be_made_is_said() {
        let (_dir, podcasts) = some();
        let mut page = page(&podcasts, Which::Now);
        let id = page.source().unwrap().id;
        podcasts.change(1, Change::Remove(id)).unwrap();
        press(&mut page, &podcasts, KeyCode::Char('x'));
        let shown = shown(&page, 100, 34);
        assert!(
            shown.contains("Couldn't change that: its addresses have been changed since."),
            "{shown}"
        );
        assert!(shown.contains("▌ 1  mirror.com"), "{shown}");
    }

    #[test]
    fn a_long_list_and_a_short_screen_keep_the_chosen_one_in_sight() {
        let (_dir, podcasts) = some();
        for n in 0..12 {
            let change = Change::Another {
                url: format!("https://more{n}.com/"),
                confirmed: true,
            };
            podcasts.change(1, change).unwrap();
        }
        let mut page = page(&podcasts, Which::Now);
        for h in [6, 10, 24, 40] {
            for chosen in 0..page.rows().len() {
                page.chosen = chosen;
                let shown = shown(&page, 59, h);
                assert!(shown.contains('▌'), "{h} {chosen}: {shown}");
            }
        }
        for w in [1, 5, 20, 200] {
            for h in [1, 2, 5, 60] {
                shown(&page, w, h);
            }
        }
    }

    fn asking<'a>(
        podcast: &'a Podcast,
        what: &'a For,
        pasted: &str,
    ) -> (Asking<'a, Address>, Option<Asked<Address>>) {
        let mut asking = Asking::for_address(podcast, what);
        let mut behind = |_| None;
        asking.take(Event::Paste(pasted.into()), &mut behind);
        let asked = asking
            .take(Event::Key(KeyCode::Enter.into()), &mut behind)
            .0;
        (asking, asked)
    }

    #[test]
    fn what_is_wrong_with_an_address_is_said_and_it_can_be_put_right() {
        let (_dir, podcasts) = some();
        let bare = Change::Another {
            url: "https://bare.com/".into(),
            confirmed: false,
        };
        podcasts.change(1, bare).unwrap();
        let podcast = podcasts.one(1).unwrap();
        for (what, pasted, wrong) in [
            (For::First, "Harbour Lights", links::NOT_A_FEED),
            (For::First, "https://192.168.1.1/feed", links::NOT_PUBLIC),
            (For::First, PRIVATE, "That's the address it uses now."),
            (For::Another, PRIVATE, "That's the address it uses now."),
            (
                For::Another,
                "https://bare.com",
                "That's one of its addresses already.",
            ),
            (
                For::Another,
                "http://MIRROR.com/hlr",
                "That's one of its addresses already.",
            ),
        ] {
            let (mut page, asked) = asking(&podcast, &what, pasted);
            assert_eq!((asked, page.wrong), (None, Some(wrong)));
            let shown = drawn(100, 24, |f| page.draw(f, true));
            assert!(shown.contains(wrong), "{shown}");
            // It goes once something's changed.
            page.take(Event::Key(KeyCode::Char('x').into()), &mut |_| None);
            assert_eq!(page.wrong, None);
        }
        // The second can be put first.
        let (_, asked) = asking(&podcast, &For::First, " feed://mirror.com/hlr\n");
        assert_eq!(
            asked,
            Some(Asked::For(Address::read("https://mirror.com/hlr").unwrap()))
        );
        // Nothing typed is nothing asked, and Esc keeps what there is.
        let (mut page, asked) = asking(&podcast, &For::First, "");
        assert_eq!((asked, page.wrong), (None, None));
        let left = page.take(Event::Key(KeyCode::Esc.into()), &mut |_| None).0;
        assert_eq!(left, Some(Asked::Back));
        for (what, words) in [
            (For::First, ["Change address", "Esc  Keep old"]),
            (For::Another, ["Add an address", "Esc  Back"]),
        ] {
            let page = Asking::for_address(&podcast, &what);
            let shown = drawn(59, 24, |f| page.draw(f, true));
            for words in words {
                assert!(shown.contains(words), "{shown}");
            }
        }
    }

    /// The first one's site would be sent the second's code.
    #[test]
    fn a_whole_address_pasted_takes_the_place_of_what_was_there() {
        let (_dir, podcasts) = some();
        let podcast = podcasts.one(1).unwrap();
        let what = For::First;
        let keys = |words: &str| {
            let events = words.chars().map(|c| Event::Key(KeyCode::Char(c).into()));
            events.collect::<VecDeque<_>>()
        };
        let second = "https://other.com/feed?token=CODE";
        for as_keys in [false, true] {
            let mut asking = Asking::for_address(&podcast, &what);
            asking.take(Event::Paste("https://wrong.com/feed".into()), &mut |_| None);
            if as_keys {
                let mut behind = keys(second);
                let first = behind.pop_front().unwrap();
                asking.take(first, &mut |_| behind.pop_front());
            } else {
                asking.take(Event::Paste(format!(" {second}\n")), &mut |_| None);
            }
            assert_eq!(asking.field.text(), second, "{as_keys}");
        }
        // Part of one goes where the cursor is, and so does typing, however it
        // comes.
        let mut asking = Asking::for_address(&podcast, &what);
        asking.take(Event::Paste("https://good.com".into()), &mut |_| None);
        asking.take(Event::Paste("/feed?token=CODE".into()), &mut |_| None);
        let mut behind = keys("&ample.org=1");
        let first = behind.pop_front().unwrap();
        asking.take(first, &mut |_| behind.pop_front());
        let all = "https://good.com/feed?token=CODE&ample.org=1";
        assert_eq!(asking.field.text(), all);
        // A file's name looks like a site's, but not where it's put.
        let pasted = |there: &str, then: &str| {
            let mut asking = Asking::for_address(&podcast, &what);
            for words in [there, then] {
                asking.take(Event::Paste(words.into()), &mut |_| None);
            }
            asking.field.text().to_string()
        };
        assert_eq!(
            pasted("https://good.com/", "feed.xml?token=CODE"),
            "https://good.com/feed.xml?token=CODE"
        );
        for whole in [
            "mine.com/feed?token=CODE",
            "mine.com?token=CODE",
            "feed:mine.com/a",
        ] {
            assert_eq!(pasted("https://wrong.com/feed", whole), whole);
        }
        for whole in ["mine.com/a?b", "mine.com?token=CODE", "xml.com?token=CODE"] {
            assert_eq!(pasted("https://wrong.com/", whole), whole);
        }
    }

    #[test]
    fn a_different_podcast_is_not_used_with_return() {
        let compared = |same_name, same_files, confirmed| {
            Ok(Compared {
                episodes: 88,
                listed: 3,
                name: Some("Harbour News".into()),
                same_name,
                same_files,
                confirmed,
            })
        };
        let earlier = Source {
            id: 1,
            url: "https://old.com/".into(),
            whose: Whose::You,
            confirmed: false,
            since: None,
            until: None,
            asked: None,
            tried: None,
            tried_at: None,
            worked: None,
            failures: 0,
        };
        let enter = KeyCode::Enter;
        let (e, u) = (KeyCode::Char('e'), KeyCode::Char('u'));
        for (result, says, keys) in [
            (
                compared(true, None, true),
                "This is the podcast's own feed.",
                vec![enter],
            ),
            (
                compared(true, Some((48, 50)), false),
                "This looks like the same podcast.",
                vec![enter],
            ),
            (
                compared(true, None, false),
                "This may be the same podcast.",
                vec![enter],
            ),
            (
                compared(false, Some((0, 50)), false),
                "This looks like a different podcast.",
                vec![e, u],
            ),
            (
                Err(Why::FeedUnread),
                "No podcast feed can be read there just now.",
                vec![e],
            ),
        ] {
            for what in [For::First, For::Another, For::Again(earlier.clone())] {
                let ending = ending(&result, &what);
                let (Verdict::Good(said) | Verdict::Look(said) | Verdict::Bad(said)) =
                    &ending.verdict;
                assert_eq!(said, says);
                // There's nothing typed to edit in an earlier one.
                let mut keys = keys.clone();
                keys.retain(|k| *k != e || !matches!(what, For::Again(_)));
                let there: Vec<_> = ending.keys.iter().map(|(k, _)| *k).collect();
                assert_eq!(there, keys, "{what:?}");
                assert_eq!(ending.esc == "Don't add", what == For::Another);
            }
        }
    }

    #[test]
    fn a_podcast_is_offered_to_be_added_by_its_name() {
        let named = |name: &str| Heard {
            name: Some(name.into()),
            ..Heard::default()
        };
        let enter = |does| vec![(KeyCode::Enter, does)];
        for (looked, name, says, keys) in [
            (
                Ok(()),
                "Harbour\x1b[31m Lights",
                "Harbour[31m Lights",
                enter("Add it"),
            ),
            (Ok(()), " ", "This podcast", enter("Add it")),
            (Err(Why::FeedUnread), "Harbour", "Harbour", enter("Add it")),
            (
                Err(Why::NoFeed),
                "Harbour",
                "Harbour",
                enter("Paste its address"),
            ),
            (
                Err(Why::Unasked),
                "",
                "Apple's podcast directory didn't answer.",
                vec![],
            ),
        ] {
            let ending = add_ending(&looked, &named(name));
            let (Verdict::Good(said) | Verdict::Look(said) | Verdict::Bad(said)) = &ending.verdict;
            assert_eq!(said, says);
            assert_eq!(ending.keys, keys);
        }
    }
}
