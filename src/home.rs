//! The home screen: one frame with a box to paste a link in, what there is to
//! say about the last thing that was pasted, and the newest transcripts.

use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use anyhow::Result;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::{DefaultTerminal, Frame};

use crate::dates::{Day, When};
use crate::field::{self, Edit, Field, Glow, Look};
use crate::history::Listed;
use crate::icons::Icons;
use crate::look::{self, ENTER, MUTED, RED, Strand, capped, green};
use crate::map::Stop;
use crate::progress::CROSS;
use crate::settings::{Copied, Get, Settings};
use crate::typing::{Run, right_behind, typed};
use crate::{Plain, cleanup, text, viewer};

pub const PLACEHOLDER: &str = "Paste a link…";
/// In its place when the box is for files of their own.
const CHOOSE: &str = "Choose files, or drop them here";

/// How many of the newest transcripts are read, at most: more than a
/// screen holds.
pub const RECENT: usize = 100;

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
    /// A row of the list, by its place in it.
    Open(usize),
    /// Clear the list of their own files, or put it back.
    Clear,
    PutBack,
    /// Its list, where letters are keys.
    HistoryList,
    Bin,
    Audio,
    Videos,
    /// Choose a file, in place of a link.
    Files,
    /// The map of it all.
    Map,
    /// The link that's on this Mac's clipboard, for the box.
    CopiedLink,
    Options,
    Quit,
}

/// What was asked for.
#[derive(Debug, PartialEq, Eq)]
pub enum Asked {
    /// Nothing: something that was with ElevenLabs is done, and is to be saved.
    Done,
    /// What's in the box.
    Link(String),
    /// The same, only to keep its audio.
    AudioOf(String),
    /// To choose a file of their own, or the one that was dropped here.
    Files(Vec<std::path::PathBuf>),
    Audio,
    Videos,
    /// A transcript from Recent.
    Open(i64),
    /// The page of a file of their own, by what History knows it by.
    Own(String),
    /// Clear the list of their own files, or put back what was.
    Clear,
    PutBack,
    /// Its search.
    History,
    /// Its list, where letters are keys.
    HistoryList,
    Bin,
    Options,
    Quit,
    /// The map, from what the box is for now.
    Map(Stop),
}

/// What can go in the box.
const EXAMPLE: &str = "YouTube, Facebook or podcasts";

/// What the box is for. Tab goes from one to the other.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Link,
    Files,
}

impl Tab {
    const NAMES: [&str; 2] = ["Link", "My files"];
}

/// A person's own file, or one that's made from theirs.
#[derive(Clone, Debug, PartialEq)]
pub struct Yours {
    /// What History knows it by.
    pub key: String,
    pub title: String,
    pub strand: Strand,
    pub length: Option<f64>,
}

/// The newest transcripts, and how many there are altogether.
#[derive(Clone, Default)]
pub struct Recent {
    /// Pinned to the top, the last pinned first.
    pub pinned: Vec<Listed>,
    /// The rest, newest first.
    pub rows: Vec<Listed>,
    /// How many there are altogether, and the words in them.
    pub count: usize,
    pub words: usize,
    /// How much room they take, and when the last was made.
    pub bytes: u64,
    pub last: Option<crate::dates::When>,
    pub today: Option<Day>,
    /// Their own files, newest first, and whether that list has been cleared, so
    /// that there's something to put back.
    pub files: Vec<Yours>,
    pub cleared: bool,
    /// How many copies there are of each one's video, by its id.
    pub copies: std::collections::HashMap<i64, usize>,
}

impl Recent {
    /// Made up, for Options to show something with before there's anything.
    pub fn sample() -> Recent {
        let at = |s: &str| When::read(s).unwrap_or(When::read("2026-01-01 12:00").expect("a date"));
        let site = crate::platform::Site::Known(crate::platform::Platform::YouTube);
        let row = |id, title: &str, words, when: &str| Listed {
            id,
            title: title.into(),
            words,
            when: at(when),
            site: site.clone(),
            own: None,
        };
        Recent {
            pinned: vec![row(1, "One you've pinned", 2410, "2026-01-01 09:00")],
            rows: vec![
                row(2, "Your newest video", 1820, "2026-01-01 11:00"),
                row(3, "One from yesterday", 960, "2025-12-31 18:00"),
                row(4, "An older one", 3105, "2025-12-29 10:00"),
                row(5, "And another", 512, "2025-12-28 10:00"),
            ],
            count: 5,
            bytes: 240_000,
            last: Some(at("2026-01-01 11:00")),
            words: 8807,
            today: Some(at("2026-01-01 12:00").day),
            files: Vec::new(),
            cleared: false,
            copies: Default::default(),
        }
    }
}

pub struct Home {
    tab: Tab,
    field: Field,
    under: Under,
    /// Read while looking for the rest of a paste, but not part of it.
    next: Option<Event>,
    recent: Recent,
    /// What's chosen in the list. None while typing goes in the box.
    chosen: Option<usize>,
    /// How many rows there was room to show, pinned ones included.
    shown: usize,
    /// How many of those are pinned ones.
    pins_shown: usize,
    /// What Options says.
    settings: Settings,
    /// Every key, shown over the screen.
    help: bool,
    /// A copied link shown in the empty box, and since when.
    offer: Option<(String, Instant)>,
    /// The last link started, which isn't offered again.
    used: Option<String>,
    /// A look at the clipboard that's under way, and when the last one ended.
    looking: Option<Receiver<Option<String>>>,
    looked: Option<Instant>,
    /// How many are with ElevenLabs, and when that was last looked at.
    going: Option<(usize, Instant)>,
    /// When something was last pressed.
    pressed: Instant,
}

impl Home {
    pub fn new() -> Home {
        Home {
            tab: Tab::default(),
            field: Field::new(),
            under: Under::Nothing,
            next: None,
            recent: Recent::default(),
            chosen: None,
            shown: 0,
            pins_shown: 0,
            settings: Settings::default(),
            help: false,
            offer: None,
            used: None,
            looking: None,
            looked: None,
            going: None,
            pressed: Instant::now(),
        }
    }

    /// The first in Recent chosen, as a preview shows it.
    pub fn choose_first(&mut self) {
        self.chosen = Some(0);
    }

    /// What to get of a link, as it was last changed here.
    pub fn get(&self) -> Get {
        self.settings.get
    }

    /// What Options says, from now on.
    pub fn set_settings(&mut self, settings: Settings) {
        self.settings = settings;
        if !self.settings.auto_fill {
            self.offer = None;
        }
        self.recent = folded(std::mem::take(&mut self.recent), self.settings.pins_most);
    }

    /// A quiet note under the box, leaving what's in it and what's chosen.
    pub fn tell(&mut self, note: &str) {
        self.under = Under::Note(note.to_string());
    }

    /// Their own files have been cleared from the list, or put back.
    pub fn cleared(&mut self, is: bool) {
        self.chosen = None;
        self.tell(match is {
            true => "Cleared. No files were deleted. U puts the list back.",
            false => "The list is back.",
        });
    }

    /// How many there are to list, whether there's room for them or not.
    fn listed(&self) -> usize {
        match self.tab {
            Tab::Link => self.recent.pinned.len() + self.recent.rows.len(),
            Tab::Files => self.recent.files.len(),
        }
    }

    /// The transcript at a place in Recent: the pinned ones first.
    fn at(&self, i: usize) -> Option<&Listed> {
        if i < self.pins_shown {
            self.recent.pinned.get(i)
        } else {
            self.recent.rows.get(i - self.pins_shown)
        }
    }

    /// How many pinned ones Recent shows, of those there are.
    fn pins_wanted(&self, recent: &Recent) -> usize {
        recent.pinned.len().min(self.settings.pins_most)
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
        let recent = folded(recent, self.settings.pins_most);
        // It may not be where it was, if another has been saved elsewhere,
        // or it's been pinned.
        if self.tab == Tab::Link
            && let Some(at) = self.chosen
            && let Some(was) = self.at(at).map(|r| r.id)
        {
            let pins = self.pins_wanted(&recent);
            let now = match recent.pinned[..pins].iter().position(|r| r.id == was) {
                Some(i) => Some(i),
                None => recent
                    .rows
                    .iter()
                    .position(|r| r.id == was)
                    .map(|i| pins + i),
            };
            if let Some(now) = now {
                self.chosen = Some(now);
            }
        }
        self.recent = recent;
        if self.listed() == 0 {
            self.chosen = None;
        }
    }

    /// So many are with ElevenLabs, so it's to say when one's done.
    pub fn watch(&mut self, going: usize) {
        self.going = (going > 0).then(|| (going, Instant::now()));
    }

    /// Whether one that was with ElevenLabs is done.
    fn one_is_done(&mut self) -> bool {
        let Some((going, looked)) = &mut self.going else {
            return false;
        };
        if looked.elapsed() < WATCHES {
            return false;
        }
        *looked = Instant::now();
        crate::paid::going() < *going
    }

    /// Show the home screen until something's asked for.
    pub fn ask(&mut self, terminal: &mut DefaultTerminal) -> Result<Asked> {
        self.field.touch();
        self.drop_what_was_for_a_video();
        loop {
            if self.one_is_done() {
                return Ok(Asked::Done);
            }
            self.look_for_a_link();
            let cursor = self.field.blink();
            cleanup::draw(terminal, |f| self.draw(f, cursor))?;
            let mut wait = field::stays_for(self.chosen.is_none().then_some(&self.field));
            if self.moving() {
                wait = wait.min(Duration::from_millis(100));
            }
            if self.going.is_some() {
                wait = wait.min(WATCHES);
            }
            let event = match self.next.take() {
                Some(event) => event,
                None if event::poll(wait)? => crate::typing::read()?,
                None => continue,
            };
            self.pressed = Instant::now();
            let get = self.settings.get;
            let act = self.take(event, &mut right_behind);
            if self.settings.get != get {
                // For next time, if it can be. It's as it was changed here anyway.
                let _ = cleanup::deliver(|| Settings::keep_get(self.settings.get));
            }
            match act {
                Act::Nothing => {}
                Act::Go => return Ok(self.go()),
                // Ctrl-C came right behind, so that's what's wanted.
                Act::Open(_)
                | Act::Clear
                | Act::PutBack
                | Act::HistoryList
                | Act::Bin
                | Act::Audio
                | Act::Videos
                | Act::Files
                | Act::Map
                | Act::Options
                    if self.quitting() =>
                {
                    return Ok(Asked::Quit);
                }
                Act::Open(at) if self.tab == Tab::Files => {
                    if let Some(file) = self.recent.files.get(at) {
                        return Ok(Asked::Own(file.key.clone()));
                    }
                }
                Act::Open(at) => {
                    if let Some(row) = self.at(at) {
                        return Ok(Asked::Open(row.id));
                    }
                }
                Act::Clear => return Ok(Asked::Clear),
                Act::PutBack => return Ok(Asked::PutBack),
                Act::CopiedLink => {
                    self.note("Getting the copied link…");
                    cleanup::draw(terminal, |f| self.draw(f, false))?;
                    self.fill_in(crate::clipboard::link_here());
                    // Enter pressed again before the link could be seen
                    // doesn't start it.
                    while event::poll(Duration::ZERO)? {
                        match crate::typing::read()? {
                            Event::Key(k) if k.code == KeyCode::Enter => {}
                            other => {
                                self.next = Some(other);
                                break;
                            }
                        }
                    }
                    // The one last started isn't started again so: that's
                    // likelier to be a press too many.
                    let link = self.field.text();
                    let new = !link.is_empty() && self.used.as_deref() != Some(link);
                    if self.settings.starts_in_one() && new {
                        return Ok(self.go());
                    }
                }
                Act::HistoryList => return Ok(Asked::HistoryList),
                Act::Bin => return Ok(Asked::Bin),
                Act::Audio => return Ok(Asked::Audio),
                Act::Videos => return Ok(Asked::Videos),
                Act::Files => return Ok(Asked::Files(Vec::new())),
                Act::Map => {
                    return Ok(Asked::Map(match self.tab {
                        Tab::Link => Stop::Link,
                        Tab::Files => Stop::MyFiles,
                    }));
                }
                Act::Options => return Ok(Asked::Options),
                Act::Quit => return Ok(Asked::Quit),
            }
        }
    }

    /// Change what the box is for, as from the map.
    pub fn go_to(&mut self, stop: Stop) {
        self.clear();
        self.tab = match stop {
            Stop::MyFiles => Tab::Files,
            _ => Tab::Link,
        };
    }

    /// What's in the box is to be started.
    fn go(&mut self) -> Asked {
        let link = self.field.text().to_string();
        // Files dropped on the window, or where they are, pasted.
        let files = crate::picker::pasted_paths(&link);
        if !files.is_empty() {
            return Asked::Files(files);
        }
        self.offer = None;
        self.used = Some(link.clone());
        match self.settings.get {
            Get::Audio => Asked::AudioOf(link),
            Get::Words | Get::Both => Asked::Link(link),
        }
    }

    /// With "Auto-fill copied links" on and the box empty, look now and then at
    /// what's been copied. On a thread, as Apple can take a while to fetch it
    /// from another device, and typing never waits for it.
    fn look_for_a_link(&mut self) {
        let wanted = self.settings.auto_fill && self.field.is_empty() && self.chosen.is_none();
        if !crate::clipboard::CAN_READ || !wanted {
            return;
        }
        if let Some(looking) = &self.looking {
            let found = match looking.try_recv() {
                Ok(found) => found,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => None,
            };
            self.looking = None;
            // If that took a while, it isn't asked again straight away.
            if self.looked.is_some_and(|at| at.elapsed() >= LOOKS) {
                self.looked = Some(Instant::now());
            }
            self.offer(found);
            return;
        }
        // Less often once it's been left alone.
        let every = match self.pressed.elapsed() < LEFT_ALONE {
            true => LOOKS,
            false => Duration::from_secs(10),
        };
        if self.looked.is_none_or(|at| at.elapsed() >= every) {
            let (tell, told) = std::sync::mpsc::channel();
            std::thread::spawn(move || tell.send(crate::clipboard::link_here()));
            self.looking = Some(told);
            self.looked = Some(Instant::now());
        }
    }

    /// Show the link that's on the clipboard, if it isn't the one last started.
    fn offer(&mut self, link: Option<String>) {
        if self.used != link {
            self.used = None;
        }
        let link = link.filter(|link| self.used.as_ref() != Some(link));
        if link.as_ref() != self.offer.as_ref().map(|(shown, _)| shown) {
            self.offer = link.map(|link| (link, Instant::now()));
        }
    }

    /// Whether something about the box is moving, to say there's a link. It's
    /// still once it's been left alone, rather than drawing all night.
    fn moving(&self) -> bool {
        self.offer.as_ref().is_some_and(|(_, since)| {
            let since = since.elapsed();
            match self.settings.copied {
                Copied::Flashes | Copied::Link => since < FLASHES,
                _ => since < LEFT_ALONE || self.pressed.elapsed() < LEFT_ALONE,
            }
        })
    }

    /// The box, as it is with a copied link waiting since `since`, for Options.
    pub fn sample_box(settings: &Settings, since: Instant, width: usize) -> [Line<'static>; 3] {
        let mut home = Home::new();
        home.set_settings(settings.clone());
        if settings.auto_fill {
            home.offer = Some(("https://youtu.be/kX3nB9aQ2Zw".into(), since));
        }
        home.the_box(width, Some(false))
    }

    /// The box for a link. Its key says what Enter would do: Go, with a link
    /// that can be started in it, and with a copied one waiting, as Options says.
    fn the_box(&self, width: usize, focus: Option<bool>) -> [Line<'static>; 3] {
        let mut look = Look {
            label: "",
            placeholder: match self.tab {
                Tab::Link => PLACEHOLDER,
                Tab::Files => CHOOSE,
            },
            mark: match self.tab {
                Tab::Link => self.settings.icons.link_mark(),
                Tab::Files => None,
            },
            hint: match self.tab {
                Tab::Link => EXAMPLE,
                Tab::Files => "",
            },
            key: Some(ENTER),
            glow: Glow::default(),
            focus,
        };
        let key = |word: &str| format!("{ENTER} {word}");
        let (go, paste, both) = (key("Go"), key("Paste"), key("Paste & go"));
        let waiting = self
            .offer
            .as_ref()
            .filter(|_| focus.is_some() && self.tab != Tab::Files);
        if !self.field.is_empty() {
            if crate::links::read(self.field.text()).is_ok() {
                look.key = Some(&go);
            }
        } else if let Some((link, since)) = waiting {
            let ms = since.elapsed().as_millis() as f32;
            let moving = self.moving();
            // Up and down, once every `every` thousandths of a second.
            let wave = |every: f32| match moving {
                true => (1.0 - (ms / every * std::f32::consts::TAU).cos()) / 2.0,
                false => 1.0,
            };
            let accent = look::green();
            let lit = |part: f32| {
                let low = look::mix(look::INK, accent, 0.5);
                Some(look::label_style().bg(look::mix(low, accent, part)))
            };
            match self.settings.copied {
                Copied::Button => {
                    let one = self.settings.one_press;
                    look.key = Some(if one { &both } else { &paste });
                    look.glow.key = lit(wave(1800.0));
                }
                Copied::Pulse => look.glow.key = lit(wave(1800.0)),
                Copied::Edge => {
                    look.glow.edge = Some(look::mix(look::quiet(), accent, wave(2200.0)));
                }
                Copied::Sweep => look.glow.words = sweep(moving.then_some(ms)),
                Copied::Flashes => {
                    look.key = Some(&paste);
                    look.glow.key = lit(wave(700.0));
                }
                Copied::Link => {
                    look.placeholder = link;
                    look.key = Some(&go);
                    look.glow.key = lit(wave(700.0));
                }
            }
        } else if self.tab == Tab::Link && self.settings.auto_fill && crate::clipboard::CAN_READ {
            // Nothing to paste, so nothing for it to do.
            look.glow.key = Some(field::unlit());
        }
        self.field.lines(width, &look)
    }

    /// Put a copied link in the box, for Enter to start.
    fn fill_in(&mut self, link: Option<String>) {
        match link {
            Some(link) => self.paste(&link),
            None => self.answer(NO_LINK),
        }
    }

    fn quitting(&self) -> bool {
        matches!(&self.next, Some(Event::Key(k)) if viewer::is_ctrl_c(k))
    }

    /// `behind` gives the event that follows within a time, if one does.
    fn take(&mut self, event: Event, behind: &mut impl FnMut(Duration) -> Option<Event>) -> Act {
        if self.help
            && let Event::Key(k) = &event
            && k.kind == KeyEventKind::Press
        {
            self.help = false;
            return match k.code {
                KeyCode::Char('?') => Act::Map,
                _ if viewer::is_ctrl_c(k) => Act::Quit,
                _ => Act::Nothing,
            };
        }
        match event {
            Event::Paste(pasted) => {
                self.paste(&pasted);
                Act::Nothing
            }
            Event::Key(k) if k.kind == KeyEventKind::Press && k.code == KeyCode::Tab => {
                self.tab = match self.tab {
                    Tab::Link => Tab::Files,
                    Tab::Files => Tab::Link,
                };
                (self.under, self.chosen) = (Under::Nothing, None);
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
        // A letter on its own, where it wouldn't go in the box, is a key. Not a
        // word typed too fast for a person: that's a paste without its markers;
        // and H knows the rest of a link when one follows.
        if self.letters_are_keys() && !run.enter {
            match run.words.as_str() {
                "o" | "O" => return Act::Options,
                "/" | "h" | "H" => return Act::HistoryList,
                "c" | "C" if self.clears() => return Act::Clear,
                "u" | "U" if self.puts_back() => return Act::PutBack,
                "a" | "A" => return Act::Audio,
                "v" | "V" => return Act::Videos,
                "b" | "B" => return Act::Bin,
                "?" => {
                    self.help = true;
                    return Act::Nothing;
                }
                _ => {}
            }
        }
        if run.enter
            && run.words.is_empty()
            && self.tab == Tab::Files
            && self.chosen.is_none()
            && self.field.is_empty()
        {
            return Act::Files;
        }
        if run.is_a_link() {
            self.paste(&run.words);
        } else if let Some(at) = self.chosen {
            return if !run.words.is_empty() && run.words.chars().all(|c| c == 'q') {
                Act::Quit
            } else if !run.enter {
                Act::Nothing
            } else {
                Act::Open(at)
            };
        } else {
            self.insert(&run.words);
        }
        if run.enter && !self.field.text().trim().is_empty() {
            Act::Go
        } else if run.enter
            && self.field.is_empty()
            && let Some((link, since)) = self.offer.take()
        {
            self.paste(&link);
            // It goes in the box, for the next Enter to start, unless it was
            // there to be read (not just as it appeared), or Options says to.
            let read = self.settings.copied == Copied::Link && since.elapsed() >= SEEN;
            if read || self.settings.starts_in_one() {
                Act::Go
            } else {
                Act::Nothing
            }
        } else if run.enter && self.field.is_empty() && crate::clipboard::CAN_READ {
            Act::CopiedLink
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
            self.chosen = match k.code {
                KeyCode::Up if at == 0 => None,
                KeyCode::Up => Some(at - 1),
                KeyCode::Down => Some(last.min(at + 1)),
                KeyCode::End => Some(last),
                KeyCode::Home => Some(0),
                KeyCode::Esc => None,
                _ => Some(at),
            };
            self.field.touch();
            return Act::Nothing;
        }
        match k.code {
            KeyCode::Esc if self.field.is_empty() => return Act::Quit,
            KeyCode::Esc => self.clear(),
            KeyCode::Down if self.shown > 0 => self.chosen = Some(0),
            KeyCode::Left if self.tab == Tab::Link && self.field.is_empty() => {
                self.settings.get = self.settings.get.next(false);
            }
            // At the end of a link, where it has nowhere to go, as well.
            KeyCode::Right if self.tab == Tab::Link && self.field.at_end() => {
                self.settings.get = self.settings.get.next(true);
            }
            _ => {
                if self.field.key(k) == Edit::Changed {
                    self.under = Under::Nothing;
                }
            }
        }
        Act::Nothing
    }

    /// Whether a letter on its own is a key: not once it would go in the box.
    fn letters_are_keys(&self) -> bool {
        self.chosen.is_some() || self.field.is_empty()
    }

    /// Whether C clears the list that's showing: only that of their own files.
    /// What's in Recent is as it is in History.
    fn clears(&self) -> bool {
        self.tab == Tab::Files && !self.recent.files.is_empty()
    }

    /// Whether U puts back what C cleared.
    fn puts_back(&self) -> bool {
        self.tab == Tab::Files && self.recent.cleared
    }

    /// A whole paste, which is for the box wherever it lands. What's in there
    /// has been answered if something's said under it, so then a paste takes
    /// its place: joined on, it would only be answered the same way again.
    pub fn paste(&mut self, pasted: &str) {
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
        let whole = capped(f.area());
        if self.help {
            return look::more(f, whole, &self.what_keys_do());
        }
        let area = look::above_keys(whole);
        let width = area.width.saturating_sub(4).max(10) as usize;
        let height = area.height.saturating_sub(2) as usize;
        let lines = self.page(width, height, Some(cursor), false);
        // The whole window, whatever's in it.
        let frame = look::tabbed(&Tab::NAMES, self.tab as usize, area.width);
        let way_out = match self.chosen {
            Some(_) => ("Esc", "Back"),
            None => ("Esc", "Quit"),
        };
        let frame = look::edges(f, area, frame, &self.hints(), way_out);
        f.render_widget(ratatui::widgets::Paragraph::new(lines).block(frame), area);
    }

    /// The keys said under the page. The box's own button says what Enter does
    /// there, and what else can be done with a transcript is for History.
    fn hints(&self) -> Vec<look::Hint<'static>> {
        if self.chosen.is_some() {
            vec![(ENTER, "Open"), look::MORE]
        } else if self.letters_are_keys() {
            vec![("/", "History"), ("O", "Options"), look::MORE]
        } else {
            Vec::new()
        }
    }

    /// What every key here does, in plain words.
    fn what_keys_do(&self) -> Vec<look::Keys<'static>> {
        let mut page = vec![("Tab", "Change between Link and My files")];
        match self.tab {
            Tab::Link => {
                page.push(("←→", "Change what to get"));
                page.push((ENTER, "Start with the link in the box"));
                if crate::clipboard::CAN_READ {
                    page.push((ENTER, "With an empty box: paste the link you copied"));
                }
            }
            Tab::Files => page.push((ENTER, "Choose files")),
        }
        let mut list = vec![("↓", "Go into the list"), (ENTER, "Open the one chosen")];
        if self.tab == Tab::Files {
            list.push(("C", "Clear the list. No files are deleted"));
        }
        if self.puts_back() {
            list.push(("U", "Put back all that was cleared"));
        }
        let library = vec![
            ("/", "History: search, sort, pin and delete"),
            ("A", "Audio"),
            ("V", "Videos"),
            ("B", "The bin"),
        ];
        let anywhere = vec![
            ("O", "Options"),
            ("?", "Again: a map of it all, to go anywhere"),
            ("Esc", "Back, or quit"),
        ];
        vec![
            ("On this page", page),
            ("In the list", list),
            ("In the library", library),
            ("Anywhere", anywhere),
        ]
    }

    /// What's in the frame, `width` by `height`. `focus`: whether the box has
    /// it, and if so whether its cursor is showing. A preview, for Options, has
    /// no message.
    pub fn page(
        &mut self,
        width: usize,
        height: usize,
        focus: Option<bool>,
        preview: bool,
    ) -> Vec<Line<'static>> {
        let field = self.the_box(width, focus.filter(|_| self.chosen.is_none()));
        // The box always shows. On a short screen what goes first is the list,
        // from its end, then what to get, then the end of a long message.
        let mut room = height.saturating_sub(field.len());
        let mut under = if preview {
            Vec::new()
        } else {
            self.under_lines(width)
        };
        under.truncate(room);
        room -= under.len();
        let mut spare = |lines: usize| {
            let fits = room >= lines;
            room -= if fits { lines } else { 0 };
            fits
        };
        let under_gap = !under.is_empty() && spare(1);
        let choice = self.tab == Tab::Link && spare(2);
        let mut lines = Vec::new();
        // A gap over it too, on all but a short screen.
        if room >= ROOMY {
            room -= 1;
            // What it takes, at the right, over the end of the box.
            let marks = match self.tab {
                Tab::Link => self.settings.icons.spans(),
                Tab::Files => self.settings.icons.own(),
            };
            let used: usize = marks.iter().map(Span::width).sum();
            let gap = width.saturating_sub(used + 1);
            lines.push(Line::from(
                [vec![Span::raw(" ".repeat(gap))], marks].concat(),
            ));
        }
        lines.extend(field);
        if under_gap {
            lines.push(Line::default());
        }
        lines.extend(under);
        if choice {
            lines.extend([Line::default(), self.what_to_get(width)]);
        }
        lines.extend(match self.tab {
            Tab::Link => self.recent_lines(width, room),
            Tab::Files => self.file_lines(width, room),
        });
        lines
    }

    /// What to get of a link, the one that's chosen lit.
    fn what_to_get(&self, width: usize) -> Line<'static> {
        let quiet = Style::new().fg(MUTED);
        let line = |gap: usize, names: usize, label: &str| {
            let mut spans = vec![Span::raw("  ")];
            if !label.is_empty() {
                spans.push(Span::styled(format!("{label}{}", " ".repeat(gap)), quiet));
            }
            for (i, get) in Get::ALL.into_iter().enumerate() {
                let on = get == self.settings.get;
                if i > 0 {
                    spans.push(Span::raw(" ".repeat(gap)));
                }
                spans.push(match on {
                    true => Span::styled("● ", Style::new().fg(green())),
                    false => Span::styled("○ ", quiet),
                });
                let style = if on { look::text() } else { quiet };
                spans.push(Span::styled(get.names()[names], style));
            }
            Line::from(spans)
        };
        [(3, 0, "Get"), (2, 0, "Get"), (2, 0, ""), (1, 1, "")]
            .into_iter()
            .map(|(gap, names, label)| line(gap, names, label))
            .find(|line| line.width() <= width)
            .unwrap_or_else(|| line(1, 1, ""))
    }

    /// Recent: the pinned ones, then the newest, as many as there's room for,
    /// and the totals at the bottom if there's room for those too.
    /// Remembers how many were shown.
    fn recent_lines(&mut self, width: usize, room: usize) -> Vec<Line<'static>> {
        let pins_all = self.pins_wanted(&self.recent);
        let rest_all = match self.settings.shown {
            0 => self.recent.rows.len(),
            n => n.min(self.recent.rows.len()),
        };
        (self.pins_shown, self.shown) = (0, 0);
        let Some(today) = self.recent.today.filter(|_| self.recent.count > 0) else {
            self.keep_chosen();
            return Vec::new();
        };
        let gap = usize::from(self.settings.spaced);
        let list = |p: usize, r: usize| {
            let each = |n: usize| if n == 0 { 0 } else { n + gap * (n - 1) };
            each(p) + each(r) + usize::from(p > 0 && r > 0)
        };
        let totals = self.totals(width);
        let fit = |over: usize| {
            let rows = room.saturating_sub(over);
            let (mut p, mut r) = (0, 0);
            while p < pins_all && list(p + 1, 0) <= rows {
                p += 1;
            }
            while r < rest_all && list(p, r + 1) <= rows {
                r += 1;
            }
            (p, r)
        };
        // A gap, its name, the columns' names, and a line over and under it. The
        // totals go first, then the columns' names and the lines.
        let enough = (pins_all + rest_all).min(FEW);
        let (full, (p, r)) = match fit(5) {
            (p, r) if p + r >= enough => (true, (p, r)),
            _ => (false, fit(2)),
        };
        (self.pins_shown, self.shown) = (p, p + r);
        self.keep_chosen();
        let mut lines = vec![Line::default()];
        if self.shown > 0 {
            lines.push(section("Recent", None, width));
            let rows: Vec<&Listed> = (0..self.shown).filter_map(|i| self.at(i)).collect();
            let when: Vec<String> = rows.iter().map(|r| r.when.day.short(today)).collect();
            let table = Table::new(&rows, &when, width);
            if full {
                let (mark, label) = match p {
                    0 => (None, ""),
                    _ => (
                        self.settings.icons.pin_mark(),
                        self.settings.pin_label.as_str(),
                    ),
                };
                lines.extend([table.names("NAME OF VIDEO"), bar(mark, label, width)]);
            }
            for (i, (row, when)) in rows.iter().zip(&when).enumerate() {
                if i > 0 && i == p {
                    lines.push(rule(ratatui::style::Color::Rgb(48, 54, 74), width));
                } else if i > 0 && gap > 0 {
                    lines.push(Line::default());
                }
                let mark = self.settings.icons.mark_of(&row.site, row.own);
                let title = match mark {
                    Some(_) => row.title.clone(),
                    None => shown_title(row),
                };
                let copies = self.recent.copies.get(&row.id).copied().unwrap_or(1);
                let words = text::thousands(row.words);
                let chosen = self.chosen == Some(i);
                lines.push(table.row(mark, &title, copies, &words, when, chosen));
            }
            if full {
                lines.push(rule(look::quiet(), width));
            }
        }
        let left = room.saturating_sub(lines.len());
        if left > totals.len() {
            lines.extend(vec![Line::default(); left - totals.len()]);
            lines.extend(totals);
        }
        lines
    }

    /// How much there is altogether.
    fn totals(&self, width: usize) -> Vec<Line<'static>> {
        let last = match (self.recent.last, self.recent.today) {
            (Some(last), Some(today)) => format!("{} {}", last.day.short(today), last.clock()),
            _ => "—".into(),
        };
        let faint = Style::new().fg(look::faint());
        let stat = |a: &str, av: String, b: &str, bv: String| {
            Line::from(vec![
                Span::raw("    "),
                Span::styled(format!("{a:<13}"), faint),
                Span::styled(format!("{av:<12}"), look::text()),
                Span::styled(format!("{b:<10}"), faint),
                Span::styled(bv, look::text()),
            ])
        };
        let (count, words) = (self.recent.count, self.recent.words);
        vec![
            section("Overview", None, width),
            stat(
                "Transcripts",
                text::thousands(count),
                "Words",
                text::thousands(words),
            ),
            stat("Storage", size(self.recent.bytes), "Last one", last),
            Line::default(),
        ]
    }

    /// The same, of a person's own files.
    fn file_lines(&mut self, width: usize, room: usize) -> Vec<Line<'static>> {
        let gap = usize::from(self.settings.spaced);
        let all = self.recent.files.len();
        let all = match self.settings.shown {
            0 => all,
            n => n.min(all),
        };
        let full = room >= 5 + all.min(FEW) * (1 + gap);
        let over = if full { 5 } else { 2 };
        self.pins_shown = 0;
        self.shown = all.min((room + gap).saturating_sub(over) / (1 + gap));
        self.keep_chosen();
        if self.shown == 0 {
            return Vec::new();
        }
        let mut lines = vec![
            Line::default(),
            section("Recent files", Some(("C", "Clear")), width),
        ];
        let files = &self.recent.files[..self.shown];
        let lengths: Vec<String> = files
            .iter()
            .map(|f| f.length.map(text::clock).unwrap_or_default())
            .collect();
        let table = Table::of_files(&lengths, width);
        if full {
            lines.extend([table.names("NAME OF FILE"), rule(look::quiet(), width)]);
        }
        for (i, (file, length)) in files.iter().zip(&lengths).enumerate() {
            if i > 0 && gap > 0 {
                lines.push(Line::default());
            }
            let mark = (self.settings.icons != Icons::Off)
                .then(|| file.strand.mark_in(self.settings.icons.logos()));
            let chosen = self.chosen == Some(i);
            lines.push(table.row(mark, &file.title, 1, "", length, chosen));
        }
        if full {
            lines.push(rule(look::quiet(), width));
        }
        lines
    }

    /// The row that's chosen is one that's shown.
    fn keep_chosen(&mut self) {
        self.chosen = match (self.chosen, self.shown) {
            (Some(at), shown @ 1..) => Some(at.min(shown - 1)),
            _ => None,
        };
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

/// Words that say there's a copied link, with a light running along them,
/// `ms` thousandths of a second in; None is without it.
fn sweep(ms: Option<f32>) -> Vec<Span<'static>> {
    let words = format!("Link copied. Press {ENTER} to paste");
    let long = words.chars().count() as f32;
    let words_colour = look::mix(MUTED, look::green(), 0.45);
    let bright = Color::Rgb(255, 255, 255);
    // Off the end for a while between one time and the next.
    let at = ms.map(|ms| (ms / 45.0) % (long + 22.0) - 4.0);
    let letter = |(i, c): (usize, char)| {
        let near = at.map_or(0.0, |at| (1.0 - (i as f32 - at).abs() / 4.0).max(0.0));
        let colour = look::mix(words_colour, bright, near);
        Span::styled(c.to_string(), Style::new().fg(colour).bold())
    };
    words.chars().enumerate().map(letter).collect()
}

/// How often what's with ElevenLabs is looked at.
const WATCHES: Duration = Duration::from_secs(2);
/// How often the clipboard is looked at: every other time the cursor shows or
/// goes, which is when the page is drawn again. It's a bit under a second so as
/// not to miss one that comes a moment early.
const LOOKS: Duration = Duration::from_millis(900);

/// A copied link's button flashes twice, and then stays lit.
const FLASHES: Duration = Duration::from_millis(1400);
/// How long a link is there before Enter starts it: time to see what it is.
const SEEN: Duration = Duration::from_millis(700);
const LEFT_ALONE: Duration = Duration::from_secs(600);

/// Lines under the box, at least, for a gap over it.
const ROOMY: usize = 8;

/// As many as this are listed before there's a name over them.
const FEW: usize = 5;

const NO_LINK: &str = "There's no link Transclip can use on this Mac's clipboard. If you copied \
     it on your iPhone, give it a moment and press Return again, or paste it.";

/// The row that's chosen: green and bold.
fn picked() -> Style {
    Style::new().fg(green()).add_modifier(Modifier::BOLD)
}

/// Pinned ones past as many as may be pinned (all of them, with pinning
/// off) go back among the rest, where they'd be if they weren't pinned.
fn folded(mut recent: Recent, most: usize) -> Recent {
    if recent.pinned.len() <= most {
        return recent;
    }
    let time = |l: &Listed| {
        let d = l.when.day;
        (d.year, d.month, d.day, l.when.hour, l.when.minute)
    };
    for extra in recent.pinned.split_off(most) {
        let at = recent
            .rows
            .iter()
            .position(|r| time(r) < time(&extra))
            .unwrap_or(recent.rows.len());
        recent.rows.insert(at, extra);
    }
    recent
}

fn size(bytes: u64) -> String {
    if bytes >= 1_000_000 {
        format!("{:.1} MB", bytes as f64 / 1_000_000.0)
    } else {
        format!("{} KB", bytes.div_ceil(1000))
    }
}

/// A section's name, and a line from it to the end, or to a key if it has one
/// and there's room.
fn section(name: &str, key: Option<look::Hint>, width: usize) -> Line<'static> {
    let line = Style::new().fg(look::quiet());
    let mut spans = vec![
        Span::raw("  "),
        Span::styled("─ ", line),
        Span::styled(name.to_string(), look::text()),
        Span::raw(" "),
    ];
    let long = |spans: &[Span]| spans.iter().map(Span::width).sum::<usize>();
    let left = width.saturating_sub(long(&spans) + 1);
    let key = key.map(look::key).unwrap_or_default();
    // One that's in its word has no space of its own before it.
    let gap = look::in_word().then(|| Span::raw(" "));
    let used = long(&key) + gap.as_ref().map_or(0, Span::width);
    match left.checked_sub(used) {
        Some(left) if left >= 3 && !key.is_empty() => {
            spans.push(Span::styled("─".repeat(left), line));
            spans.extend(gap);
            spans.extend(key);
        }
        _ => spans.push(Span::styled("─".repeat(left), line)),
    }
    Line::from(spans)
}

/// A line right across, in `colour`.
fn rule(colour: ratatui::style::Color, width: usize) -> Line<'static> {
    let line = "─".repeat(width.saturating_sub(3));
    Line::styled(format!("  {line}"), Style::new().fg(colour))
}

/// The line under the names of the columns: with the pin and its label at the
/// left, over pinned ones.
fn bar(mark: Option<Span<'static>>, label: &str, width: usize) -> Line<'static> {
    let faint = Style::new().fg(look::faint());
    let mut spans = vec![Span::raw("  ")];
    if let Some(mark) = mark {
        spans.extend([mark.patch_style(faint), Span::raw(" ")]);
    }
    if !label.is_empty() {
        spans.push(Span::styled(format!("{label} "), faint));
    }
    let used: usize = spans.iter().map(Span::width).sum();
    let line = "─".repeat(width.saturating_sub(1 + used));
    spans.push(Span::styled(line, Style::new().fg(look::quiet())));
    Line::from(spans)
}

/// A list in columns. A title takes the same width in every row, so each "…"
/// is in the same place, with a gap before what's on its right.
struct Table {
    title: usize,
    /// How wide the middle column is, if there's one, and the last.
    middle: Option<usize>,
    last: usize,
    names: [&'static str; 2],
}

/// Between the titles and what's on the right of them, and between columns.
const GUTTER: usize = 3;

impl Table {
    fn new(rows: &[&Listed], when: &[String], width: usize) -> Table {
        let words: Vec<String> = rows.iter().map(|r| text::thousands(r.words)).collect();
        // A narrow screen leaves out how many words.
        let words = (width >= 45).then_some(&words[..]);
        Table::of(words, when, ["WORDS", "DATE"], width)
    }

    fn of_files(lengths: &[String], width: usize) -> Table {
        Table::of(None, lengths, ["", "LENGTH"], width)
    }

    fn of(
        middle: Option<&[String]>,
        last: &[String],
        names: [&'static str; 2],
        width: usize,
    ) -> Table {
        let widest = |all: &[String], name: &str| {
            let wide = all.iter().map(|w| Span::raw(w.as_str()).width());
            wide.chain([name.len()]).max().unwrap_or(0)
        };
        let last = widest(last, names[1]);
        let middle = middle.map(|m| widest(m, names[0]));
        let right = last + middle.map_or(0, |m| m + GUTTER);
        Table {
            title: width.saturating_sub(5 + GUTTER + right),
            middle,
            last,
            names,
        }
    }

    /// The names of the columns, faint.
    fn names(&self, title: &str) -> Line<'static> {
        let right = self.right(self.names[0], self.names[1]);
        let names = format!("    {}{right}", fit(title, self.title));
        Line::styled(names, Style::new().fg(look::faint()))
    }

    fn right(&self, middle: &str, last: &str) -> String {
        let gap = " ".repeat(GUTTER);
        let last = format!("{last:>w$}", w = self.last);
        match self.middle {
            Some(w) => format!("{gap}{middle:<w$}{gap}{last}"),
            None => format!("{gap}{last}"),
        }
    }

    fn row(
        &self,
        mark: Option<Span<'static>>,
        title: &str,
        copies: usize,
        middle: &str,
        last: &str,
        chosen: bool,
    ) -> Line<'static> {
        let style = if chosen { picked() } else { look::text() };
        let count = match copies {
            0 | 1 => String::new(),
            n => format!(" ×{n}"),
        };
        let wide = |s: &str| Span::raw(s).width();
        let title = fit(title, self.title.saturating_sub(wide(&count)));
        let words = title.trim_end();
        let pad = " ".repeat(wide(&title) - wide(words));
        let mut spans = vec![
            look::marker(chosen),
            Span::raw(" "),
            mark.unwrap_or_else(|| Span::raw(" ")),
            Span::raw(" "),
            Span::styled(words.to_string(), style),
            Span::styled(count, if chosen { style } else { look::soft() }),
            Span::styled(format!("{pad}{} ", self.right(middle, last)), style),
        ];
        if chosen {
            // A soft band right across, behind it.
            let band = Style::new().bg(look::band());
            spans = spans.into_iter().map(|s| s.patch_style(band)).collect();
        }
        Line::from(spans)
    }
}

/// `s` in exactly `width` columns: padded, or cut with "…" in the last.
/// Measured as it's drawn, so an emoji made wide by the mark after it
/// ("❤️") counts as two.
fn fit(s: &str, width: usize) -> String {
    let wide = |s: &str| Span::raw(s).width();
    if wide(s) <= width {
        return format!("{s}{}", " ".repeat(width - wide(s)));
    }
    let mut out = String::new();
    for ch in s.chars() {
        let mut longer = out.clone();
        longer.push(ch);
        if wide(&longer) + 1 > width {
            break;
        }
        out = longer;
    }
    let pad = width.saturating_sub(wide(&out) + 1);
    format!("{out}{}…", " ".repeat(pad))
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
    /// The frame's rows, without the empty ones that fill it to the bottom
    /// of the window (see `the_home_screen_fills_the_window`).
    fn frame(home: &mut Home, w: u16, h: u16) -> Vec<String> {
        let mut rows = rows(home, w, h);
        let last = rows.iter().rposition(|r| r.contains('╰')).unwrap();
        assert!(rows[last + 1..].iter().all(|r| r.trim().is_empty()));
        rows.truncate(last + 1);
        let empty = |r: &str| {
            let r = r.trim();
            r.starts_with('│') && r.trim_matches('│').trim().is_empty()
        };
        while rows.len() > 2 && empty(&rows[rows.len() - 2]) {
            rows.remove(rows.len() - 2);
        }
        rows
    }

    #[test]
    fn the_home_screen_fills_the_window() {
        for h in [12, 30, 53] {
            let rows = rows(&mut Home::new(), 59, h);
            assert!(rows[h as usize - 1].starts_with('╰'), "{rows:#?}");
        }
        let mut home = Home::new();
        home.show_recent(five());
        let rows = rows(&mut home, 59, 40);
        assert!(rows[39].starts_with('╰'), "{rows:#?}");
    }

    #[cfg(not(windows))]
    #[test]
    fn the_home_screen_at_phone_width() {
        let want = [
            "╭─ Link   My files ─────── Mon 23rd November 2026  16:02 ─╮",
            "│                                             ▶   f   ♪   │",
            "│ ╭─────────────────────────────────────────────────────╮ │",
            "│ │  🔗  Paste a link…  YouTube, Facebook or podcasts  ⏎ │ │",
            "│ ╰─────────────────────────────────────────────────────╯ │",
            "│                                                         │",
            "│   Get   ● Transcript   ○ Audio only   ○ Both            │",
            "╰─ /  History   O  Options   ?  More ───────── Esc  Quit ─╯",
        ];
        assert_eq!(frame(&mut Home::new(), 59, 30), want);
    }

    #[test]
    fn the_icons_chosen_in_options_are_under_the_time_if_there_is_room() {
        let shown = |icons: Icons, tab: Tab, width, height| {
            let mut home = Home::new();
            home.tab = tab;
            home.set_settings(Settings {
                icons,
                ..Settings::default()
            });
            frame(&mut home, width, height)
        };
        for (icons, links, files) in [
            (Icons::Off, "   ", "   "),
            (
                Icons::Small,
                " \u{f05c3} \u{f020c} \u{f0994}",
                " \u{f0fce} \u{f0ea2}",
            ),
            (
                Icons::Spaced,
                " \u{f05c3}  \u{f020c}  \u{f0994}",
                " \u{f0fce}  \u{f0ea2}",
            ),
            (Icons::Badges, "  ▶   f   ♪ ", " ▷  ♫"),
        ] {
            for (tab, marks) in [(Tab::Link, links), (Tab::Files, files)] {
                let rows = shown(icons, tab, 59, 30);
                assert!(
                    rows[0].ends_with(" Mon 23rd November 2026  16:02 ─╮"),
                    "{}",
                    rows[0]
                );
                assert!(rows[1].ends_with(&format!("{marks}  │")), "{}", rows[1]);
                assert!(rows[2].contains('╭'));
            }
        }
        // A short screen has no row for them.
        assert!(shown(Icons::Badges, Tab::Link, 59, 9)[1].contains('╭'));
    }

    /// As much of it as there's room for, after the tabs.
    #[test]
    fn the_time_is_at_the_top_right_and_shorter_on_a_narrow_screen() {
        let top = |width| frame(&mut Home::new(), width, 30)[0].clone();
        for (width, time) in [
            (100, " Mon 23rd November 2026  16:02 ─╮"),
            (45, "─ Mon 23 Nov  16:02 ─╮"),
            (35, "─ 16:02 ─╮"),
        ] {
            assert!(top(width).ends_with(time), "{}", top(width));
            assert!(top(width).contains("My files"));
        }
        assert!(!top(24).contains("16:02") && top(24).contains("My files"));
    }

    #[test]
    fn o_opens_options_while_the_box_is_empty() {
        for c in ['o', 'O'] {
            let mut home = Home::new();
            assert_eq!(
                home.take(press(KeyCode::Char(c)), &mut nothing_behind),
                Act::Options
            );
        }
        // In Recent too, where letters don't go in the box.
        let mut home = Home::new();
        home.show_recent(five());
        frame(&mut home, 59, 30);
        home.key(&KeyCode::Down.into());
        assert_eq!(
            home.take(press(KeyCode::Char('o')), &mut nothing_behind),
            Act::Options
        );
    }

    #[test]
    fn o_is_only_a_letter_once_something_is_in_the_box_or_pasted() {
        let mut home = with("https://youtu.be/");
        keys(&mut home, "o");
        assert_eq!(home.field.text(), "https://youtu.be/o");
        let mut home = Home::new();
        let act = home.take(Event::Paste("open".into()), &mut nothing_behind);
        assert_eq!((act, home.field.text()), (Act::Nothing, "open"));
        // Typed too fast for a person: a paste without its markers.
        let mut home = Home::new();
        let mut behind: std::collections::VecDeque<Event> =
            "pen".chars().map(|c| press(KeyCode::Char(c))).collect();
        let act = home.take(press(KeyCode::Char('o')), &mut |_| behind.pop_front());
        assert_eq!((act, home.field.text()), (Act::Nothing, "open"));
    }

    /// Another / there searches it. H does the same, as it always has.
    #[test]
    fn slash_opens_history_on_its_list_while_the_box_is_empty() {
        for c in ['/', 'h', 'H'] {
            let mut home = Home::new();
            home.show_recent(five());
            let key = press(KeyCode::Char(c));
            assert_eq!(
                home.take(key.clone(), &mut nothing_behind),
                Act::HistoryList
            );
            // In Recent too.
            frame(&mut home, 59, 30);
            home.key(&KeyCode::Down.into());
            assert_eq!(
                home.take(key.clone(), &mut nothing_behind),
                Act::HistoryList
            );
            // With something in the box, it goes in there.
            let mut home = with("https://youtu.be/");
            home.take(key, &mut nothing_behind);
            assert_eq!(home.field.text(), format!("https://youtu.be/{c}"));
        }
    }

    #[test]
    fn enter_on_an_empty_box_pastes_the_copied_link_and_the_next_starts_it() {
        let enter = || press(KeyCode::Enter);
        let link = "https://youtu.be/jNQXAC9IVRw";
        let mut home = Home::new();
        assert_eq!(home.take(enter(), &mut nothing_behind), Act::CopiedLink);
        home.note("Getting the copied link…");
        home.fill_in(Some(link.into()));
        assert_eq!((home.field.text(), &home.under), (link, &Under::Nothing));
        assert_eq!(home.take(enter(), &mut nothing_behind), Act::Go);
        // Nothing to use: it says so, and Enter looks again.
        let mut home = Home::new();
        home.fill_in(None);
        assert!(frame(&mut home, 59, 40).join("").contains("no link"));
        assert_eq!(home.take(enter(), &mut nothing_behind), Act::CopiedLink);
        // In Recent it still opens the one chosen.
        let mut home = Home::new();
        home.show_recent(five());
        frame(&mut home, 59, 30);
        home.key(&KeyCode::Down.into());
        assert_eq!(home.take(enter(), &mut nothing_behind), Act::Open(0));
    }

    /// A link waiting, with Options as given.
    fn waiting(copied: Copied, one_press: bool, link: &str) -> Home {
        let mut home = Home::new();
        home.set_settings(Settings {
            auto_fill: true,
            copied,
            one_press,
            ..Settings::default()
        });
        home.offer(Some(link.into()));
        home
    }

    const A: &str = "https://youtu.be/jNQXAC9IVRw";
    const B: &str = "https://youtu.be/aaaaaaaaaaa";

    #[test]
    fn enter_pastes_a_waiting_link_and_the_next_starts_it() {
        let enter = || press(KeyCode::Enter);
        for (copied, says) in [
            (Copied::Button, format!("{ENTER} Paste ")),
            (Copied::Pulse, "Paste a link".into()),
            (Copied::Edge, "Paste a link".into()),
            (
                Copied::Sweep,
                format!("Link copied. Press {ENTER} to paste"),
            ),
            (Copied::Flashes, format!("{ENTER} Paste ")),
        ] {
            // Turning on "Start in one press" is only for the Paste button.
            let one_press = copied != Copied::Button;
            let mut home = waiting(copied, one_press, A);
            let shown = frame(&mut home, 59, 30).join("\n");
            assert!(shown.contains(&says) && !shown.contains(A), "{shown}");
            assert_eq!(home.take(enter(), &mut nothing_behind), Act::Nothing);
            assert_eq!(home.field.text(), A);
            let shown = frame(&mut home, 59, 30).join("\n");
            assert!(shown.contains(&format!("{ENTER} Go │")), "{shown}");
            assert_eq!(home.take(enter(), &mut nothing_behind), Act::Go);
        }
    }

    #[test]
    fn one_press_pastes_and_starts_it_if_that_is_chosen_and_the_button_says_so() {
        let mut home = waiting(Copied::Button, true, A);
        let shown = frame(&mut home, 59, 30).join("\n");
        assert!(shown.contains(&format!("{ENTER} Paste & go")), "{shown}");
        assert_eq!(
            home.take(press(KeyCode::Enter), &mut nothing_behind),
            Act::Go
        );
        assert_eq!(home.field.text(), A);
        assert_eq!(home.go(), Asked::Link(A.into()));
        // Off, it does nothing by itself.
        let mut off = waiting(Copied::Button, true, A).settings;
        assert!(off.starts_in_one());
        off.auto_fill = false;
        assert!(!off.starts_in_one());
    }

    #[test]
    fn a_link_that_is_shown_starts_once_it_can_be_seen() {
        let enter = || press(KeyCode::Enter);
        let seen = |home: &mut Home| home.offer.as_mut().unwrap().1 -= SEEN;
        let mut home = waiting(Copied::Link, false, A);
        assert!(frame(&mut home, 59, 30).join("").contains(A) && home.field.is_empty());
        // Pressed just as it came: it's put in, not started.
        assert_eq!(home.take(enter(), &mut nothing_behind), Act::Nothing);
        assert_eq!(home.field.text(), A);
        let mut home = waiting(Copied::Link, false, A);
        seen(&mut home);
        // The same one again changes nothing; another starts afresh.
        home.offer(Some(A.into()));
        assert_eq!(home.take(enter(), &mut nothing_behind), Act::Go);
        let mut home = waiting(Copied::Link, false, A);
        seen(&mut home);
        home.offer(Some(B.into()));
        assert_eq!(home.take(enter(), &mut nothing_behind), Act::Nothing);
    }

    #[test]
    fn a_link_that_was_started_is_not_offered_again() {
        let mut home = waiting(Copied::Button, false, A);
        home.take(press(KeyCode::Enter), &mut nothing_behind);
        home.go();
        home.clear();
        home.offer(Some(A.into()));
        assert_eq!(home.offer, None);
        // Until something else has been copied.
        home.offer(Some(B.into()));
        assert!(home.offer.is_some());
        home.offer(None);
        assert_eq!(home.offer, None);
        home.offer(Some(A.into()));
        assert!(home.offer.is_some());
    }

    #[test]
    fn the_key_says_go_only_with_a_link_it_can_start() {
        let shown = |words: &str| frame(&mut with(words), 59, 30).join("\n");
        let go = format!("{ENTER} Go │");
        assert!(shown(A).contains(&go), "{}", shown(A));
        for no in ["", "hello", "https://example.com/a"] {
            assert!(!shown(no).contains(&go), "{}", shown(no));
        }
    }

    #[test]
    fn a_waiting_link_never_makes_the_box_wider_and_stops_moving_when_left() {
        let long_ago = Instant::now().checked_sub(LEFT_ALONE);
        for copied in Copied::ALL {
            for one_press in [false, true] {
                let mut home = waiting(copied, one_press, A);
                for width in 6..120 {
                    for line in home.the_box(width, Some(true)) {
                        assert_eq!(line.width(), width, "{copied:?} {width}: {line}");
                    }
                }
                assert!(home.moving());
                let Some(long_ago) = long_ago else { continue };
                home.pressed = long_ago;
                home.offer.as_mut().unwrap().1 = long_ago;
                assert!(!home.moving());
                assert_eq!(home.the_box(59, Some(true))[1].width(), 59);
            }
        }
    }

    #[test]
    fn a_copied_link_never_gets_in_the_way_of_typing_or_other_keys() {
        let offered = || {
            let mut home = Home::new();
            home.offer(Some("https://youtu.be/jNQXAC9IVRw".into()));
            home
        };
        for (key, does) in [
            ('h', Act::HistoryList),
            ('o', Act::Options),
            ('/', Act::HistoryList),
        ] {
            let act = offered().take(press(KeyCode::Char(key)), &mut nothing_behind);
            assert_eq!(act, does);
        }
        assert_eq!(
            offered().take(press(KeyCode::Esc), &mut nothing_behind),
            Act::Quit
        );
        let mut home = offered();
        keys(&mut home, "you");
        assert_eq!(home.field.text(), "you");
        assert!(!frame(&mut home, 59, 30).join("").contains("jNQXAC9IVRw"));
        let mut home = offered();
        home.take(
            Event::Paste("https://youtu.be/bbbbbbbbbbb".into()),
            &mut nothing_behind,
        );
        assert_eq!(home.field.text(), "https://youtu.be/bbbbbbbbbbb");
        // Off, it isn't looked for, and one that was there goes.
        let mut home = offered();
        home.set_settings(Settings::default());
        home.look_for_a_link();
        assert!(home.offer.is_none() && home.looking.is_none());
    }

    #[test]
    fn as_many_keys_are_said_as_there_is_room_for_and_the_way_out_always() {
        let edge = |home: &mut Home, w| frame(home, w, 30).last().unwrap().clone();
        let mut home = Home::new();
        home.show_recent(five());
        let all = edge(&mut home, 59);
        for word in ["History", "Options", "More", "Quit"] {
            assert!(all.contains(word), "{word}: {all}");
        }
        for w in 28..=100 {
            let edge = edge(&mut home, w);
            assert!(edge.ends_with('╯') && edge.contains("Quit"), "{edge}");
            assert_eq!(edge.contains("More"), w >= 51, "{w}: {edge}");
            assert_eq!(edge.contains("Options"), w >= 41, "{w}: {edge}");
            assert!(edge.contains("History"), "{w}: {edge}");
        }
        // Not once they'd go in the box.
        for word in ["History", "Options", "More"] {
            assert!(!edge(&mut with("https://youtu.be/"), 100).contains(word));
        }
    }

    #[test]
    fn the_home_screen_fits_its_contents_at_any_width() {
        for w in [100, 59, 45, 30, 22] {
            let rows = frame(&mut Home::new(), w, 30);
            assert_eq!(rows.len(), 8, "{rows:#?}");
            for want in ["Link", "Paste a link", "● ", "Both"] {
                let there = rows.iter().any(|r| r.contains(want));
                assert!(there || w < 30, "missing {want:?} in:\n{rows:#?}");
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
            "╭─ Link   My files ─────── Mon 23rd November 2026  16:02 ─╮",
            "│                                             ▶   f   ♪   │",
            "│ ╭─────────────────────────────────────────────────────╮ │",
            "│ │ https://www.youtube.com/results?search_query=a    ⏎ │ │",
            "│ ╰─────────────────────────────────────────────────────╯ │",
            "│                                                         │",
            "│ ✗ That's a hashtag page, not a video.                   │",
            "│                                                         │",
            "│   Get   ● Transcript   ○ Audio only   ○ Both            │",
            "╰───────────────────────────────────────────── Esc  Quit ─╯",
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
        assert!(rows[at + 4].contains("Get   ●"), "{rows:#?}");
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
                    own: None,
                })
                .collect(),
            count: 142,
            today: Some(at("2026-11-23 16:00").day),
            ..Recent::default()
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

    #[cfg(not(windows))]
    #[test]
    fn recent_is_under_the_box_with_the_day_of_each() {
        let mut home = Home::new();
        home.show_recent(five());
        let want = [
            "╭─ Link   My files ─────── Mon 23rd November 2026  16:02 ─╮",
            "│                                             ▶   f   ♪   │",
            "│ ╭─────────────────────────────────────────────────────╮ │",
            "│ │  🔗  Paste a link…  YouTube, Facebook or podcasts  ⏎ │ │",
            "│ ╰─────────────────────────────────────────────────────╯ │",
            "│                                                         │",
            "│   Get   ● Transcript   ○ Audio only   ○ Both            │",
            "│                                                         │",
            "│   ─ Recent ───────────────────────────────────────────  │",
            "│     NAME OF VIDEO                       WORDS     DATE  │",
            "│   ────────────────────────────────────────────────────  │",
            "│   ▶ How bridges hold themselves up      2,277    today  │",
            "│                                                         │",
            "│   ▶ Google's Neon is wild...            2,881    today  │",
            "│                                                         │",
            "│   ▶ The bridge that tore itself apar…   3,104      Sat  │",
            "│                                                         │",
            "│   ▶ Why suspension bridges sway         1,940      Sat  │",
            "│                                                         │",
            "│   ▶ Arches: the oldest trick in the …   355     14 Nov  │",
            "│   ────────────────────────────────────────────────────  │",
            "╰─ /  History   O  Options   ?  More ───────── Esc  Quit ─╯",
        ];
        assert_eq!(frame(&mut home, 59, 23), want);
        // With room for them, how much there is altogether is at the bottom.
        home.recent.words = 219_676;
        home.recent.bytes = 2_500_000;
        home.recent.last = home.recent.rows.first().map(|r| r.when);
        let tall = frame(&mut home, 59, 36);
        let said = [
            "│   ─ Overview ─────────────────────────────────────────  │",
            "│     Transcripts  142         Words     219,676          │",
            "│     Storage      2.5 MB      Last one  today 15:02      │",
        ];
        assert_eq!(tall[tall.len() - 4..tall.len() - 1], said, "{tall:#?}");
        // What's said about the last thing pasted comes first.
        home.answer("That video is private.");
        let rows = frame(&mut home, 59, 30);
        let at = |words: &str| rows.iter().position(|r| r.contains(words)).unwrap();
        assert!(at("That video is private.") < at("Recent"));
    }

    /// Pinned ones on top under their label, then the rest; and one done more
    /// than once says so.
    #[test]
    fn pinned_ones_sit_on_top() {
        let mut home = Home::new();
        let mut recent = five();
        let mut pinned = recent.rows[4].clone();
        pinned.id = 1;
        pinned.title = "Kept for later".into();
        recent.pinned = vec![pinned];
        recent.copies.insert(10, 3);
        home.show_recent(recent);
        home.set_settings(Settings {
            pin_label: "Later".into(),
            ..Settings::default()
        });
        let rows = rows(&mut home, 59, 50);
        let at = |words: &str| {
            rows.iter()
                .position(|r| r.contains(words))
                .unwrap_or_else(|| panic!("no {words}: {rows:#?}"))
        };
        assert!(at("Recent") < at("Later"));
        assert!(at("Later") < at("Kept for later"));
        assert!(at("Kept for later") < at("How bridges"));
        assert!(
            rows[at("How bridges")].contains("themselves up ×3 "),
            "{rows:#?}"
        );
        assert!(!rows[at("Google's Neon")].contains('×'), "{rows:#?}");

        home.set_settings(Settings {
            pins_most: 0,
            ..Settings::default()
        });
        // It goes back among the rest, where it would be unpinned.
        let rows = frame(&mut home, 59, 50);
        let at = |words: &str| rows.iter().position(|r| r.contains(words));
        assert_eq!(at("Later"), None, "{rows:#?}");
        assert!(at("Kept for later") > at("Arches: the oldest"), "{rows:#?}");
    }

    #[test]
    fn a_short_screen_leaves_out_the_names_of_the_columns_first() {
        let mut home = Home::new();
        home.show_recent(five());
        let named = |home: &mut Home, h| frame(home, 59, h).iter().any(|r| r.contains("WORDS"));
        assert!(named(&mut home, 23));
        assert!(!named(&mut home, 13));
        let short = frame(&mut home, 59, 13).join("");
        assert!(short.contains("─ Recent ─") && short.contains("How bridges"));
    }

    #[test]
    fn my_files_lists_their_own_with_how_long_each_is() {
        let mut home = Home::new();
        let yours = |title: &str, strand, length| Yours {
            key: format!("file {title}"),
            title: title.into(),
            strand,
            length,
        };
        home.show_recent(Recent {
            files: vec![
                yours("Beach day 1", Strand::Video, Some(1360.0)),
                yours("Walk home", Strand::Audio, None),
            ],
            ..five()
        });
        home.take(press(KeyCode::Tab), &mut nothing_behind);
        let rows = frame(&mut home, 59, 30);
        let at = |words: &str| {
            let at = rows.iter().position(|r| r.contains(words));
            at.unwrap_or_else(|| panic!("no {words}: {rows:#?}"))
        };
        assert!(rows[0].starts_with("╭─ Link   My files "));
        assert!(at("Choose files, or drop them here") < at("Recent files"));
        assert!(rows[at("NAME OF FILE")].ends_with("LENGTH  │"), "{rows:#?}");
        assert!(rows[at("Beach day 1")].ends_with("22:40  │"), "{rows:#?}");
        assert!(at("Beach day 1") < at("Walk home"));
        assert!(!rows.join("").contains("How bridges"));
        // Enter goes to the page of the one chosen. They're not pinned, or put
        // in the bin from here.
        home.take(press(KeyCode::Down), &mut nothing_behind);
        assert_eq!(
            home.take(press(KeyCode::Enter), &mut nothing_behind),
            Act::Open(0)
        );
        for key in [KeyCode::Delete, KeyCode::Char('p')] {
            assert_eq!(home.take(press(key), &mut nothing_behind), Act::Nothing);
        }
        // Back on Link, nothing's chosen.
        home.take(press(KeyCode::Tab), &mut nothing_behind);
        assert_eq!(home.chosen, None);
    }

    #[test]
    fn what_to_get_is_changed_with_the_arrows_while_the_box_is_empty() {
        let mut home = Home::new();
        let press = |home: &mut Home, code| home.take(press(code), &mut nothing_behind);
        let lit = |home: &mut Home| {
            let rows = frame(home, 59, 30);
            let row = rows.iter().find(|r| r.contains("Get  ")).unwrap();
            row.split('●')
                .nth(1)
                .unwrap()
                .trim()
                .split("   ")
                .next()
                .unwrap()
                .to_string()
        };
        assert_eq!(lit(&mut home), "Transcript");
        press(&mut home, KeyCode::Right);
        assert_eq!(lit(&mut home), "Audio only");
        press(&mut home, KeyCode::Right);
        assert_eq!((lit(&mut home).as_str(), home.get()), ("Both", Get::Both));
        press(&mut home, KeyCode::Left);
        // With a link in the box, → has nowhere to go from its end but on.
        home.paste("https://youtu.be/kX3nB9aQ2Zw");
        assert_eq!(home.go(), Asked::AudioOf(home.field.text().into()));
        press(&mut home, KeyCode::Left);
        press(&mut home, KeyCode::Right);
        assert_eq!(home.get(), Get::Audio);
        press(&mut home, KeyCode::Right);
        assert_eq!(home.get(), Get::Both);
        assert_eq!(home.go(), Asked::Link(home.field.text().into()));
        // Not for a person's own files, where there's nothing like it to say.
        home.clear();
        press(&mut home, KeyCode::Tab);
        press(&mut home, KeyCode::Right);
        assert_eq!(home.get(), Get::Both);
    }

    #[test]
    fn question_mark_says_what_the_keys_do_and_again_is_the_map() {
        let mut home = Home::new();
        home.show_recent(five());
        let mark = || press(KeyCode::Char('?'));
        assert_eq!(home.take(mark(), &mut nothing_behind), Act::Nothing);
        let shown = frame(&mut home, 59, 40).join("\n");
        for said in [
            "On this page",
            "Change between Link and My files",
            "The bin",
        ] {
            assert!(shown.contains(said), "{said}: {shown}");
        }
        assert_eq!(home.take(mark(), &mut nothing_behind), Act::Map);
        // Any other key only puts it away.
        home.take(mark(), &mut nothing_behind);
        let o = press(KeyCode::Char('o'));
        assert_eq!(home.take(o.clone(), &mut nothing_behind), Act::Nothing);
        assert!(frame(&mut home, 59, 40).join("").contains("Paste a link"));
        assert_eq!(home.take(o, &mut nothing_behind), Act::Options);
        for (w, h) in [(12, 5), (30, 9), (59, 24), (120, 60)] {
            home.help = true;
            rows(&mut home, w, h);
        }
    }

    /// As the keys can be shown instead: under the page, with Esc last.
    #[cfg(not(windows))]
    #[test]
    fn keys_in_their_words_go_under_the_home_screen() {
        look::set_words(look::Words {
            in_word: true,
            ..look::words()
        });
        let mut home = Home::new();
        home.show_recent(five());
        let shown = rows(&mut home, 59, 30);
        let last = shown.last().unwrap();
        assert_eq!(
            last,
            " / History    Options    ? More                        Esc "
        );
        assert_eq!(shown[shown.len() - 2], format!("╰{}╯", "─".repeat(57)));
        // With something in the box, where they'd be letters.
        let shown = rows(&mut with("https://youtu.be/"), 59, 30);
        let last = shown.last().unwrap();
        assert!(
            !last.contains("History") && last.ends_with("Esc "),
            "{last}"
        );
        for (w, h) in [(12, 5), (30, 8), (45, 14), (59, 60), (200, 40)] {
            let shown = rows(&mut home, w, h);
            assert!(shown.last().unwrap().contains("Esc"), "{shown:#?}");
        }
    }

    #[test]
    fn each_transcript_shows_where_its_video_is_from_as_options_says() {
        let mut home = Home::new();
        let mut facebook = five();
        facebook.rows[0].site = crate::platform::Site::Known(crate::platform::Platform::Facebook);
        facebook.rows[0].title = "Stop Saying Lice!".into();
        home.show_recent(facebook);
        let first = |home: &mut Home| frame(home, 59, 30)[11].clone();
        assert!(
            first(&mut home).starts_with("│   f Stop Saying Lice!  "),
            "{}",
            first(&mut home)
        );
        home.set_settings(Settings {
            icons: Icons::Spaced,
            ..Settings::default()
        });
        assert!(first(&mut home).starts_with("│   \u{f020c} Stop Saying Lice!  "));
        // With none, where it's from goes after the title, as before.
        home.set_settings(Settings {
            icons: Icons::Off,
            ..Settings::default()
        });
        assert!(first(&mut home).starts_with("│     Stop Saying Lice! · Facebook  "));
    }

    #[test]
    fn tab_changes_what_the_box_is_for() {
        let press = |home: &mut Home, code| home.take(press(code), &mut nothing_behind);
        let mut home = Home::new();
        let shown = |home: &mut Home| frame(home, 59, 30).join("\n");
        assert!(shown(&mut home).contains("Paste a link"));
        press(&mut home, KeyCode::Tab);
        let files = shown(&mut home);
        assert!(files.contains("Choose files, or drop them here"), "{files}");
        assert_eq!(press(&mut home, KeyCode::Enter), Act::Files);
        // A link there is still a link.
        home.paste("https://youtu.be/kX3nB9aQ2Zw");
        assert_eq!(press(&mut home, KeyCode::Enter), Act::Go);
        assert!(matches!(home.go(), Asked::Link(_)));
        home.clear();
        press(&mut home, KeyCode::Tab);
        assert_eq!(home.tab, Tab::Link);
        for (key, act) in [('a', Act::Audio), ('V', Act::Videos)] {
            assert_eq!(press(&mut home, KeyCode::Char(key)), act);
        }
        // The map comes back to either of them.
        for (stop, tab) in [(Stop::MyFiles, Tab::Files), (Stop::Link, Tab::Link)] {
            home.go_to(stop);
            assert_eq!(home.tab, tab);
        }
        // A file dropped on the window is taken for one, whatever the tab.
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Beach day.mp4");
        std::fs::write(&file, "x").unwrap();
        home.paste(&format!("'{}'", file.display()));
        assert_eq!(home.go(), Asked::Files(vec![file]));
        // On a short or narrow screen it still says which, or leaves it out.
        for (w, h) in [(30, 30), (59, 9), (12, 4)] {
            frame(&mut home, w, h);
        }
    }

    #[test]
    fn with_nothing_kept_there_is_no_recent() {
        let mut home = Home::new();
        home.show_recent(Recent::default());
        assert_eq!(frame(&mut home, 59, 30).len(), 8);
        assert_eq!(home.key(&KeyCode::Down.into()), Act::Nothing);
        assert_eq!(home.chosen, None);
    }

    /// Which row is chosen, if one is: the one with the green marker at its
    /// left, its words green and bold.
    fn bar(home: &mut Home, w: u16, h: u16) -> Option<String> {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| home.draw(f, true)).unwrap();
        let buf = term.backend().buffer();
        let y = (0..h).find(|y| buf[(2, *y)].symbol() == "▌")?;
        let picked = (6..w - 2)
            .filter(|x| !buf[(*x, y)].symbol().trim().is_empty())
            .all(|x| buf[(x, y)].fg == green() && buf[(x, y)].modifier.contains(Modifier::BOLD));
        assert!(picked, "the chosen row isn't all green and bold");
        Some((0..w).map(|x| buf[(x, y)].symbol()).collect())
    }

    /// Whether a row is one of the transcripts in Recent: YouTube's mark
    /// where a row's mark goes (► on Windows).
    fn is_transcript(row: &str) -> bool {
        row.chars().nth(4).map(String::from).as_deref() == Some(crate::icons::PLAY)
    }

    #[test]
    fn a_taller_screen_never_shows_fewer_transcripts() {
        for (w, spaced) in [30, 45, 59, 100]
            .into_iter()
            .flat_map(|w| [(w, true), (w, false)])
        {
            let mut home = Home::new();
            home.set_settings(Settings {
                spaced,
                ..Settings::default()
            });
            home.show_recent(five());
            let mut before = 0;
            for h in 5..40 {
                rows(&mut home, w, h);
                assert!(
                    home.shown >= before,
                    "{w}x{h}: {} after {before}",
                    home.shown
                );
                before = home.shown;
            }
            assert_eq!(before, 5, "{w} {spaced}");
        }
    }

    #[test]
    fn a_title_measures_as_it_is_drawn() {
        // ❤ is one column, but two with the mark after it that makes it an
        // emoji, as terminals draw it.
        let cut = fit(
            "I ❤\u{fe0f} bridges and ⚠\u{fe0f} the wind that shakes them",
            20,
        );
        assert_eq!(Span::raw(cut.as_str()).width(), 20, "{cut}");
        assert!(cut.ends_with('…'));
        assert_eq!(Span::raw(fit("I ❤\u{fe0f} it", 20).as_str()).width(), 20);
    }

    /// Here a transcript is only opened. It's pinned, or put in the bin, in
    /// History.
    #[test]
    fn nothing_on_the_front_page_pins_deletes_or_clears_a_transcript() {
        let mut home = Home::new();
        home.show_recent(five());
        let shown = frame(&mut home, 59, 30);
        home.take(press(KeyCode::Down), &mut nothing_behind);
        for key in [
            KeyCode::Delete,
            KeyCode::Backspace,
            KeyCode::Char('x'),
            KeyCode::Char('p'),
            KeyCode::Char('c'),
            KeyCode::Char('u'),
            KeyCode::Char('l'),
        ] {
            assert_eq!(home.take(press(key), &mut nothing_behind), Act::Nothing);
            assert_eq!((home.chosen, home.field.text()), (Some(0), ""), "{key:?}");
        }
        home.take(press(KeyCode::Up), &mut nothing_behind);
        assert_eq!(frame(&mut home, 59, 30), shown);
        for key in ["Clear", "Pin", "Delete", "Library"] {
            assert!(!shown.join("").contains(key), "{key}");
        }
        // B is the bin, but for in the box.
        let b = || press(KeyCode::Char('b'));
        assert_eq!(home.take(b(), &mut nothing_behind), Act::Bin);
        let mut typed = with("https://youtu.be/");
        assert_eq!(typed.take(b(), &mut nothing_behind), Act::Nothing);
    }

    /// Only the list of their own files is cleared, and it's said where it is.
    #[test]
    fn the_line_to_a_key_stops_short_of_it_however_it_is_shown() {
        for (in_word, ends) in [(false, "── C  Clear"), (true, "── Clear")] {
            look::set_words(look::Words {
                in_word,
                ..look::words()
            });
            let line = section("Recent files", Some(("C", "Clear")), 40);
            assert!(line.to_string().ends_with(ends), "{line}");
            assert_eq!(line.width(), 39);
        }
    }

    #[test]
    fn my_files_can_be_cleared_and_put_back() {
        let mut home = Home::new();
        let files = vec![Yours {
            key: "file 1".into(),
            title: "IMG_6876".into(),
            strand: Strand::Audio,
            length: Some(349.0),
        }];
        let c = || press(KeyCode::Char('c'));
        let u = || press(KeyCode::Char('u'));
        home.show_recent(Recent {
            files: files.clone(),
            ..five()
        });
        home.take(press(KeyCode::Tab), &mut nothing_behind);
        let row = |home: &mut Home, words: &str| {
            let rows = frame(home, 59, 30);
            rows.iter().find(|r| r.contains(words)).cloned()
        };
        let head = row(&mut home, "Recent files").unwrap();
        assert!(head.ends_with("─ C  Clear  │"), "{head}");
        // From the box, and from the list.
        for down in [false, true] {
            if down {
                home.take(press(KeyCode::Down), &mut nothing_behind);
            }
            assert_eq!(home.take(c(), &mut nothing_behind), Act::Clear);
        }
        // Nothing's been cleared yet, so u is only a letter.
        home.take(press(KeyCode::Up), &mut nothing_behind);
        assert_eq!(home.take(u(), &mut nothing_behind), Act::Nothing);
        assert_eq!(home.field.text(), "u");
        home.clear();

        home.cleared(true);
        home.show_recent(Recent {
            cleared: true,
            ..five()
        });
        assert!(row(&mut home, "U puts the list back.").is_some());
        assert_eq!(row(&mut home, "Recent files"), None);
        assert_eq!(home.take(u(), &mut nothing_behind), Act::PutBack);
        home.cleared(false);
        home.show_recent(Recent { files, ..five() });
        assert!(row(&mut home, "IMG_6876").is_some());
        assert!(row(&mut home, "U puts the list back.").is_none());
        // With none there, or something in the box, c is a letter.
        home.show_recent(five());
        home.take(c(), &mut nothing_behind);
        assert_eq!(home.field.text(), "c");
        home.take(c(), &mut nothing_behind);
        assert_eq!(home.field.text(), "cc");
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
        assert!(
            all.contains("Open   ?  More ─") && all.contains("Esc  Back"),
            "{all}"
        );
        press(&mut home, KeyCode::Up);
        assert_eq!(bar(&mut home, 59, 30), None);

        // Down to the last, and no further.
        for _ in 0..9 {
            press(&mut home, KeyCode::Down);
        }
        assert!(bar(&mut home, 59, 30).unwrap().contains("Arches"));
        assert_eq!(press(&mut home, KeyCode::Enter), Act::Open(4));

        // Esc goes back a step, and only then quits.
        home.chosen = Some(3);
        assert_eq!(press(&mut home, KeyCode::Esc), Act::Nothing);
        assert_eq!(home.chosen, None);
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
        assert_eq!(home.chosen, Some(0));
        let q = home.take(press(KeyCode::Char('q')), &mut nothing_behind);
        assert_eq!(q, Act::Quit);
        let link = "https://youtu.be/abc123XYZ_0";
        home.take(Event::Paste(link.into()), &mut nothing_behind);
        assert_eq!((home.field.text(), home.chosen), (link, None));
        // However it arrives.
        home.clear();
        home.chosen = Some(2);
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
        home.chosen = Some(3);
        home.show_recent(five());
        frame(&mut home, 59, 30);
        assert_eq!(home.chosen, Some(3));
        // One fewer, as when that one was deleted.
        let mut fewer = five();
        fewer.rows.pop();
        home.chosen = Some(4);
        home.show_recent(fewer);
        frame(&mut home, 59, 30);
        assert_eq!(home.chosen, Some(3));
        // And one that's still shown stays chosen when there's more room.
        frame(&mut home, 59, 14);
        home.chosen = Some(1);
        frame(&mut home, 59, 30);
        assert_eq!(home.chosen, Some(1));
        home.show_recent(Recent::default());
        assert_eq!(home.chosen, None);
    }

    #[test]
    fn the_same_transcript_stays_chosen_when_another_is_saved_elsewhere() {
        let mut home = Home::new();
        home.show_recent(five());
        frame(&mut home, 59, 30);
        home.chosen = Some(1);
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
        assert_eq!(home.chosen, Some(2));
        assert!(bar(&mut home, 59, 30).unwrap().contains("Google's Neon"));
        // One that has gone leaves the place it had.
        home.show_recent(Recent {
            rows: five().rows.split_off(2),
            ..five()
        });
        frame(&mut home, 59, 30);
        assert_eq!(home.chosen, Some(2));
    }

    #[test]
    fn ctrl_c_right_behind_enter_in_recent_quits() {
        let mut home = Home::new();
        home.show_recent(five());
        frame(&mut home, 59, 30);
        home.chosen = Some(0);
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
                    assert!(all.iter().any(|r| r.contains("Paste a link")), "{all:#?}");
                    let bottom = all.iter().rfind(|r| r.contains('╰')).unwrap();
                    assert!(bottom.starts_with('╰'), "{all:#?}");
                    // Whatever is shown can be chosen, and no more than that.
                    let ticks = all.iter().filter(|r| is_transcript(r)).count();
                    assert_eq!(home.shown, ticks, "{w}x{h}: {all:#?}");
                    home.chosen = ticks.checked_sub(1);
                    assert_eq!(bar(&mut home, w, h).is_some(), ticks > 0);
                    home.chosen = None;
                }
            }
        }
    }
}
