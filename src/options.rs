//! Options, from the home screen: six groups, each a short page of its own,
//! with what the chosen setting does said at the bottom.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use anyhow::Result;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::{DefaultTerminal, Frame};

use crate::colours::{self, Colours};
use crate::dates::Day;
use crate::field::{self, Field};
use crate::home::{Home, Recent};
use crate::look::{self, AMBER, ENTER, Hint, INK, LINK, MORE, MUTED, RED, capped, green, marker};
use crate::scribe::Model;
use crate::settings::{Copied, GROUPS, Group, Item, Settings};
use crate::text;
use crate::typing::{self, typed};
use crate::{HERE, cleanup, leaving, platform, rain_page, sources, viewer};
use crate::{keeping, saving, service};

/// What's known beside the settings, for Your data.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Info {
    pub keep_on: bool,
    /// Copies that aren't the one to use of their video.
    pub copies: usize,
    /// How big the speech model is, if it's been downloaded.
    pub model: Option<u64>,
    /// How many are older than 30 days, 3 months and a year, pinned ones
    /// aside: what tidying up after each would delete.
    pub older: [usize; 3],
    /// How many podcasts are remembered only because they've been used, if
    /// that can be told.
    pub podcasts: Option<usize>,
    /// How many there are altogether.
    pub sources: Option<usize>,
    /// How much room what's been saved takes, if that's known.
    pub used: Option<u64>,
}

/// What's been chosen here about remembering podcasts, and not done yet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pending {
    /// Whether to, if that's been changed.
    pub remember: Option<bool>,
    pub forget_used: bool,
}

/// How things are with podcasts, after Podcast sources.
pub struct Known {
    pub remember: Option<bool>,
    pub used: Option<usize>,
    pub all: Option<usize>,
}

/// Does what's pending, opens Podcast sources, and says how that was left and
/// what's pending still, as it couldn't be done.
pub type Sources<'a> =
    &'a mut dyn FnMut(&mut DefaultTerminal, Pending) -> Result<(sources::Left, Known, Pending)>;

/// What's to be done once Options is left.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Asks {
    /// Keep history turned on or off.
    pub keep_on: Option<bool>,
    pub delete_all: bool,
    pub delete_copies: bool,
    pub delete_model: bool,
    /// Tidy up now, as newly chosen: it's been said yes to.
    pub tidy: bool,
    /// Forget the podcasts that are only there because they've been used.
    pub forget_used: bool,
}

/// How Options was left, with the settings as they are now (each change is
/// kept as it's made), and what's to be done.
#[derive(Debug, PartialEq, Eq)]
pub enum Left {
    Done(Settings, Asks),
    Quit(Settings, Asks),
}

/// A step before deleting something.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Step {
    /// "Are you sure?" about deleting all history.
    AllSure,
    /// Typing DELETE ALL, so far.
    AllType(String),
    Copies,
    Model,
    /// Tidying up, newly chosen, would delete some as Options is left.
    Tidy,
    /// No more podcasts are to be remembered: whether to forget those there
    /// are.
    Forget,
}

pub struct Options {
    settings: Settings,
    /// Which of `GROUPS` is open. None: it's the page they're listed on.
    group: Option<usize>,
    /// Which row of the page is chosen.
    at: usize,
    /// A size or a folder being typed.
    typing: Option<Field>,
    help: bool,
    /// What the preview shows: a made-up one, before there's anything.
    recent: Recent,
    /// How many transcripts there really are, and words in them.
    count: usize,
    words: usize,
    /// Tidying up as it was on coming in.
    tidy_was: u32,
    /// Whether podcasts are remembered, as it's kept.
    remember_was: Option<bool>,
    info: Info,
    asks: Asks,
    step: Option<Step>,
    /// Something done, said in the preview.
    done: Option<String>,
    /// Podcast sources is to be opened.
    opening: bool,
    /// So is the page of saved colours, with a code begun if one was typed.
    choosing: Option<String>,
    /// So is the one for how long the bin keeps things.
    keeping: bool,
    /// The page to open for what transcribes.
    serving: Option<Item>,
    today: Day,
    /// When what the preview shows moving began.
    began: Instant,
    /// Rain on exit is to be.
    opening_rain: bool,
}

/// How tall a preview is, at least, for it to show anything.
const PREVIEW: usize = 8;

impl Options {
    pub fn new(settings: Settings, recent: Recent, info: Info) -> Options {
        let (count, words) = (recent.count, recent.words);
        let recent = if recent.rows.is_empty() && recent.pinned.is_empty() {
            Recent::sample()
        } else {
            recent
        };
        Options {
            tidy_was: settings.tidy,
            remember_was: settings.remember,
            settings,
            group: None,
            at: 0,
            typing: None,
            help: false,
            recent,
            count,
            words,
            info,
            asks: Asks::default(),
            step: None,
            done: None,
            opening: false,
            choosing: None,
            keeping: false,
            serving: None,
            today: Day::today(),
            began: Instant::now(),
            opening_rain: false,
        }
    }

    /// Show Options until it's left. `sources` opens Podcast sources.
    pub fn ask(&mut self, terminal: &mut DefaultTerminal, sources: Sources) -> Result<Left> {
        let mut waiting: VecDeque<(Event, bool)> = VecDeque::new();
        loop {
            cleanup::draw(terminal, |f| self.draw(f))?;
            let Some((event, alone)) = waiting.pop_front() else {
                // The copied link's preview moves.
                let copied = [Item::AutoFill, Item::CopiedLook, Item::OnePress];
                let moving =
                    self.settings.auto_fill && self.item().is_some_and(|i| copied.contains(&i));
                let wait = match moving {
                    true => Duration::from_millis(100),
                    false => field::stays_for(None),
                };
                if event::poll(wait)? {
                    let first = typing::read()?;
                    waiting.extend(typing::arrived_alone(first, &mut typing::right_behind));
                }
                continue;
            };
            if let Some(left) = self.take(event, alone) {
                return Ok(left);
            }
            if let Some(mut begun) = self.choosing.take() {
                // The rest of a code that came as so many keys.
                while let Some((Event::Key(k), _)) = waiting.front()
                    && let Some(c) = typed(k).filter(char::is_ascii_hexdigit)
                {
                    begun.push(c);
                    waiting.pop_front();
                }
                let begun = Some(begun.as_str()).filter(|b| !b.is_empty());
                let left = Colours::new(&mut self.settings, begun).ask(terminal)?;
                if left == colours::Left::Quit {
                    return Ok(self.left(false));
                }
            }
            if let Some(item) = self.serving.take() {
                let left = match item {
                    Item::Model => service::choose(terminal, &mut self.settings),
                    _ => service::open(terminal, &mut self.settings),
                }?;
                if left == service::Left::Quit {
                    return Ok(self.left(false));
                }
            }
            if std::mem::take(&mut self.keeping) {
                let left = keeping::Page::new(&mut self.settings, self.today).ask(terminal)?;
                if left == keeping::Left::Quit {
                    return Ok(self.left(false));
                }
            }
            if std::mem::take(&mut self.opening_rain) {
                let rain = &mut self.settings.rain;
                if rain_page::Page::new(rain, leaving::sees_under()).ask(terminal)? {
                    return Ok(self.left(false));
                }
            }
            if std::mem::take(&mut self.opening) {
                // What that page shows is what's kept, so a "no" said here comes
                // first.
                let chosen = self.settings.remember;
                let pending = Pending {
                    remember: chosen.filter(|_| chosen != self.remember_was),
                    forget_used: self.asks.forget_used,
                };
                let (left, known, pending) = sources(terminal, pending)?;
                // It can be changed there too.
                self.remember_was = known.remember;
                self.settings.remember = pending.remember.or(known.remember);
                self.asks.forget_used = pending.forget_used;
                (self.info.podcasts, self.info.sources) = (known.used, known.all);
                if left == sources::Left::Quit {
                    return Ok(self.left(false));
                }
            }
        }
    }

    fn open_group(&self) -> Option<&'static Group> {
        self.group.map(|g| &GROUPS[g])
    }

    /// The groups that there's anything in, here.
    fn groups() -> Vec<usize> {
        let any = |g: &Group| {
            g.parts
                .iter()
                .any(|(_, all)| all.iter().any(|i| i.is_here()))
        };
        (0..GROUPS.len()).filter(|g| any(&GROUPS[*g])).collect()
    }

    /// The rows of a group that do anything, as they're set.
    fn items(&self, group: &Group) -> Vec<Item> {
        let all = group.parts.iter().flat_map(|(_, items)| *items);
        all.copied().filter(|i| self.settings.uses(*i)).collect()
    }

    /// The setting that's chosen, once a group is open.
    fn item(&self) -> Option<Item> {
        self.items(self.open_group()?).get(self.at).copied()
    }

    /// How many rows the page has.
    fn rows(&self) -> usize {
        match self.open_group() {
            Some(group) => self.items(group).len(),
            None => Options::groups().len(),
        }
    }

    /// Whether letters typed now are words, not keys.
    fn typing(&self) -> bool {
        self.typing.is_some()
            || self.item() == Some(Item::PinLabel)
            || matches!(self.step, Some(Step::AllType(_)))
    }

    /// Whether this begins what's typed on a row.
    fn begins(&self, c: char) -> bool {
        match self.item() {
            Some(Item::AskAbove) => c.is_ascii_digit(),
            Some(Item::Folder) => matches!(c, '/' | '~'),
            _ => false,
        }
    }

    /// `alone`: whether it came on its own, as a key that's pressed does.
    fn take(&mut self, event: Event, alone: bool) -> Option<Left> {
        let item = self.item().filter(|_| self.step.is_none());
        match event {
            Event::Paste(text) if self.typing() => {
                self.type_in(&text);
                None
            }
            Event::Paste(text) if item == Some(Item::TextColour) => {
                self.choosing = Some(text);
                None
            }
            Event::Paste(text) if matches!(item, Some(Item::AskAbove | Item::Folder)) => {
                let mut field = Field::new();
                field.insert(text.trim());
                self.typing = Some(field);
                None
            }
            // One pasted as so many keys starts so too.
            Event::Key(k) if item == Some(Item::TextColour) && typed(&k) == Some('#') => {
                self.key(&k)
            }
            Event::Key(k) if alone || typed(&k).is_none() || self.typing() => self.key(&k),
            Event::Key(k) if typed(&k).is_some_and(|c| self.begins(c)) => self.key(&k),
            _ => None,
        }
    }

    fn type_in(&mut self, text: &str) {
        let words = text.chars().filter(|c| !c.is_control());
        match &mut self.step {
            Some(Step::AllType(typed)) => typed.extend(words.take(20)),
            _ if self.typing.is_some() => {
                if let Some(field) = &mut self.typing {
                    field.insert(text.trim());
                }
            }
            _ => {
                for c in words {
                    if self.settings.pin_label.chars().count() < 20 {
                        self.settings.pin_label.push(c);
                    }
                }
            }
        }
    }

    fn left(&self, done: bool) -> Left {
        let (mut s, a) = (self.settings.clone(), self.asks.clone());
        // Quitting before saying yes to what tidying up would delete leaves
        // it as it was, rather than doing it next time without asking.
        if self.tidy_asks() {
            s.tidy = self.tidy_was;
        }
        if done {
            Left::Done(s, a)
        } else {
            Left::Quit(s, a)
        }
    }

    fn key(&mut self, k: &KeyEvent) -> Option<Left> {
        if k.kind != KeyEventKind::Press {
            return None;
        }
        if viewer::is_ctrl_c(k) {
            return Some(self.left(false));
        }
        if self.step.is_some() {
            return self.step_key(k);
        }
        if self.typing.is_some() {
            self.typing_key(k);
            return None;
        }
        if std::mem::take(&mut self.help) {
            return None;
        }
        self.done = None;
        self.began = Instant::now();
        let last = self.rows().saturating_sub(1);
        match (k.code, typed(k)) {
            (KeyCode::Esc, _) if self.group.is_some() => {
                let was = self.group.take();
                let at = Options::groups().iter().position(|g| Some(*g) == was);
                self.at = at.unwrap_or(0);
                return None;
            }
            (KeyCode::Esc, _) if self.tidy_asks() => {
                self.step = Some(Step::Tidy);
                return None;
            }
            (KeyCode::Esc, _) => return Some(self.left(true)),
            (KeyCode::Up, _) => self.at = self.at.saturating_sub(1),
            (KeyCode::Down, _) => self.at = (self.at + 1).min(last),
            (KeyCode::Home, _) => self.at = 0,
            (KeyCode::End, _) => self.at = last,
            (_, Some('?')) if self.item() != Some(Item::PinLabel) && !typing::held(k) => {
                self.help = true;
            }
            (KeyCode::Enter | KeyCode::Right, _) if self.group.is_none() => {
                self.group = Options::groups().get(self.at).copied();
                self.at = 0;
            }
            _ => {
                if let Some(item) = self.item() {
                    let rains = self.settings.rain.count();
                    self.item_key(k, item);
                    // Changing how fast it rains can keep what wasn't saved.
                    if self.done.is_none() {
                        self.done = self.settings.rain.says_kept(rains);
                    }
                }
            }
        }
        // Colours and the clock show at once, here too. What it does waits
        // until Options is left.
        self.settings.apply_look();
        None
    }

    /// A key that's for the setting that's chosen.
    fn item_key(&mut self, k: &KeyEvent, item: Item) {
        match (k.code, typed(k)) {
            (KeyCode::Left | KeyCode::Right, _) if item == Item::KeepHistory => {
                let on = !self.keep_on();
                self.asks.keep_on = Some(on);
            }
            (KeyCode::Left | KeyCode::Right, _) if item == Item::RememberPodcasts => {
                self.turn_remembering();
            }
            (KeyCode::Left, _) => self.settings.step(item, false),
            (KeyCode::Right, _) => self.settings.step(item, true),
            (KeyCode::Enter, _) => match item {
                Item::Restore => self.settings.reset(item),
                Item::Podcasts => self.opening = true,
                Item::TextColour => self.choosing = Some(String::new()),
                Item::Bin => self.keeping = true,
                Item::Model | Item::Service => self.serving = Some(item),
                Item::Rain => self.opening_rain = true,
                Item::AskAbove | Item::Folder => self.typing = Some(Field::new()),
                Item::DeleteAll if self.count > 0 && !self.asks.delete_all => {
                    self.step = Some(Step::AllSure)
                }
                Item::OlderCopies if self.info.copies > 0 => self.step = Some(Step::Copies),
                Item::SpeechModel if self.info.model.is_some() => self.step = Some(Step::Model),
                _ => {}
            },
            (KeyCode::Char('#'), _) if item == Item::TextColour => {
                self.choosing = Some("#".into());
            }
            (KeyCode::Backspace, _) if item == Item::PinLabel => {
                self.settings.pin_label.pop();
            }
            (_, Some(c)) if item == Item::PinLabel && !typing::held(k) => {
                self.type_in(&c.to_string());
            }
            (_, Some(c)) if self.begins(c) => {
                let mut field = Field::new();
                field.insert(&c.to_string());
                self.typing = Some(field);
            }
            (_, Some('r' | 'R')) if !typing::held(k) && item == Item::RememberPodcasts => {
                if self.settings.remember == Some(true) {
                    self.turn_remembering();
                }
            }
            (_, Some('r' | 'R')) if !typing::held(k) => self.settings.reset(item),
            _ => {}
        }
        // Turning one off can take away rows that did nothing without it.
        self.at = self.at.min(self.rows().saturating_sub(1));
    }

    /// A key while a size or a folder is typed.
    fn typing_key(&mut self, k: &KeyEvent) {
        let item = self.item();
        let Some(field) = &mut self.typing else {
            return;
        };
        self.done = None;
        match (k.code, typed(k)) {
            (KeyCode::Esc, _) => self.typing = None,
            (KeyCode::Enter, _) => {
                let words = field.text().trim().to_string();
                let saving = &mut self.settings.saving;
                let wrong = match item {
                    _ if words.is_empty() => None,
                    Some(Item::AskAbove) => match saving::Size::read(&words) {
                        Some(size) => {
                            saving.above = Some(size);
                            None
                        }
                        None => Some("Type a size like 750mb or 1.5gb."),
                    },
                    _ => match saving::folder_typed(&words) {
                        Some(folder) => {
                            saving.folder = Some(folder);
                            None
                        }
                        None => Some("Type a whole folder, like ~/Movies/Transclip."),
                    },
                };
                match wrong {
                    Some(why) => self.done = Some(why.into()),
                    None => self.typing = None,
                }
            }
            (_, Some(c)) => {
                field.insert(&c.to_string());
            }
            _ => {
                field.key(k);
            }
        }
    }

    /// Whether tidying up, newly chosen, would delete some on leaving: that's
    /// asked first.
    fn tidy_asks(&self) -> bool {
        self.settings.tidy != self.tidy_was && !self.asks.tidy && self.older() > 0
    }

    /// How many tidying up as chosen would delete.
    fn older(&self) -> usize {
        match self.settings.tidy {
            30 => self.info.older[0],
            90 => self.info.older[1],
            365 => self.info.older[2],
            _ => 0,
        }
    }

    fn step_key(&mut self, k: &KeyEvent) -> Option<Left> {
        let step = self.step.clone()?;
        if k.code == KeyCode::Esc {
            self.step = None;
            return None;
        }
        match (step, k.code) {
            (Step::Tidy, KeyCode::Enter) => {
                self.step = None;
                self.asks.tidy = true;
                return Some(self.left(true));
            }
            (Step::AllSure, KeyCode::Enter) => self.step = Some(Step::AllType(String::new())),
            (Step::AllType(typed), KeyCode::Enter) if typed == "DELETE ALL" => {
                self.step = None;
                self.asks.delete_all = true;
                self.done = Some(format!(
                    "All {} transcripts will be deleted as you leave Options.",
                    text::thousands(self.count)
                ));
            }
            (Step::AllType(_), KeyCode::Backspace) => {
                if let Some(Step::AllType(typed)) = &mut self.step {
                    typed.pop();
                }
            }
            (Step::AllType(_), _) => {
                if let Some(c) = typed(k) {
                    self.type_in(&c.to_string());
                }
            }
            (Step::Copies, KeyCode::Enter) => {
                self.step = None;
                self.asks.delete_copies = true;
                self.done = Some("The older copies will be deleted as you leave Options.".into());
            }
            (Step::Model, KeyCode::Enter) => {
                self.step = None;
                self.asks.delete_model = true;
                self.done = Some("The speech model will be deleted as you leave Options.".into());
            }
            (Step::Forget, KeyCode::Enter) => {
                self.step = None;
                self.asks.forget_used = true;
                self.done = Some(format!(
                    "{} will be forgotten as you leave Options.",
                    platform::capitalised(&self.used_podcasts())
                ));
            }
            _ => {}
        }
        None
    }

    /// Remember podcasts, or don't; and then ask whether to forget those there
    /// are.
    fn turn_remembering(&mut self) {
        self.settings.step(Item::RememberPodcasts, true);
        self.asks.forget_used = false;
        if self.settings.remember == Some(false) && self.info.podcasts != Some(0) {
            self.step = Some(Step::Forget);
        }
    }

    /// "the 41 podcasts you've used"
    fn used_podcasts(&self) -> String {
        match self.info.podcasts {
            Some(1) => "the podcast you've used".into(),
            Some(n) => format!("the {} podcasts you've used", text::thousands(n)),
            None => "the podcasts you've used".into(),
        }
    }

    fn keep_on(&self) -> bool {
        self.asks.keep_on.unwrap_or(self.info.keep_on)
    }

    /// What a row says it's set to.
    fn value(&self, item: Item) -> String {
        match item {
            Item::KeepHistory => if self.keep_on() { "On" } else { "Off" }.into(),
            Item::DeleteAll if self.asks.delete_all => "To be deleted".into(),
            Item::DeleteAll if self.count == 1 => "1 transcript".into(),
            Item::DeleteAll => format!("{} transcripts", text::thousands(self.count)),
            Item::OlderCopies if self.asks.delete_copies => "To be deleted".into(),
            Item::OlderCopies => match self.info.copies {
                0 => "None".into(),
                n => format!("{n} to delete"),
            },
            Item::Podcasts => match self.info.sources {
                Some(1) => "1 podcast".into(),
                Some(n) => format!("{} podcasts", text::thousands(n)),
                None => String::new(),
            },
            Item::SpeechModel if self.asks.delete_model => "To be deleted".into(),
            Item::SpeechModel => self
                .info
                .model
                .map_or("Not downloaded".into(), |b| format!("{} MB", b / 1_000_000)),
            _ => self.settings.value(item),
        }
    }

    /// The keys at the bottom, and what Esc does.
    fn keys(&self) -> (Vec<Hint<'static>>, Hint<'static>) {
        if let Some(step) = &self.step {
            let go = match step {
                Step::AllType(t) if t == "DELETE ALL" => (ENTER, "Delete everything"),
                Step::AllType(_) => ("A–Z", "Type DELETE ALL"),
                Step::AllSure => (ENTER, "Yes, go on"),
                Step::Tidy => (ENTER, "Delete them and leave"),
                Step::Forget => (ENTER, "Forget them"),
                Step::Copies | Step::Model => (ENTER, "Delete"),
            };
            return (vec![go], ("Esc", "Keep them"));
        }
        let back = ("Esc", "Back");
        if self.typing.is_some() {
            return (vec![(ENTER, "Keep it")], back);
        }
        let Some(item) = self.item() else {
            return (vec![(ENTER, "Open"), MORE], back);
        };
        let change = ("←→", "Change");
        let mut keys = match item {
            Item::PinLabel => return (vec![("A–Z", "Type")], back),
            Item::TextColour => vec![change, (ENTER, "Your colours")],
            Item::Rain => vec![change, (ENTER, "Open")],
            Item::AskAbove => vec![(ENTER, "Type a size"), change],
            Item::Folder => vec![(ENTER, "Type one")],
            Item::Podcasts | Item::Model | Item::Service | Item::Bin => vec![(ENTER, "Open")],
            Item::DeleteAll | Item::OlderCopies | Item::SpeechModel => vec![(ENTER, "Delete…")],
            Item::Restore => vec![(ENTER, "Restore")],
            _ => vec![change],
        };
        keys.push(MORE);
        (keys, back)
    }

    /// What every key here does, in plain words.
    fn what_keys_do(&self) -> Vec<look::Keys<'static>> {
        let anywhere = |says| ("Anywhere", vec![("Esc", says)]);
        if self.group.is_none() {
            let page = vec![("↑↓", "Choose a page"), (ENTER, "Open it")];
            return vec![("On this page", page), anywhere("Back to the front page")];
        }
        let page = vec![
            ("↑↓", "Choose a setting"),
            ("←→", "Change it"),
            (ENTER, "Open or type it, where that's what it says"),
            ("R", "Put it back as it started"),
        ];
        vec![("On this page", page), anywhere("Back to the six pages")]
    }

    fn draw(&self, f: &mut Frame) {
        let whole = capped(f.area());
        if self.help {
            return look::more(f, whole, &self.what_keys_do());
        }
        let area = look::above_keys(whole);
        let width = area.width.saturating_sub(4) as usize;
        let room = area.height.saturating_sub(2) as usize;
        let note = self.open_group().map(|g| g.name.to_string());
        let (keys, way_out) = self.keys();
        let frame = look::boxed("Options", note);
        let frame = look::edges(f, area, frame, &keys, way_out);
        let lines = match (&self.step, self.open_group()) {
            // A question takes the page, so nothing's deleted without saying
            // what.
            (Some(step), _) => {
                let mut lines = vec![Line::default(); usize::from(room > 8)];
                lines.extend(self.question(step, width));
                lines
            }
            (None, Some(group)) => self.group_lines(group, width, room),
            (None, None) => self.all_groups(width, room),
        };
        f.render_widget(Paragraph::new(lines).block(frame), area);
    }

    /// The page that all of them are on.
    fn all_groups(&self, width: usize, room: usize) -> Vec<Line<'static>> {
        let groups = Options::groups();
        // On a short screen without the gaps, and then without what's on each.
        let about = room > groups.len() * 2;
        let gaps = room > groups.len() * 3;
        let mut lines = vec![Line::default(); usize::from(about)];
        let mut chosen = 0;
        for (i, g) in groups.iter().enumerate() {
            if i > 0 && gaps {
                lines.push(Line::default());
            }
            let on = i == self.at;
            if on {
                chosen = lines.len();
            }
            let (name, says) = (GROUPS[*g].name, GROUPS[*g].about);
            let style = if on { picked() } else { look::text().bold() };
            let pad = " ".repeat(width.saturating_sub(4 + Span::raw(name).width()));
            let end = if on { picked() } else { Style::new().fg(MUTED) };
            let spans = vec![
                marker(on),
                Span::raw(" "),
                Span::styled(name, style),
                Span::styled(format!("{pad}› "), end),
            ];
            lines.push(look::banded(spans, on));
            if about {
                let says = look::cut(says, width.saturating_sub(2));
                lines.push(Line::styled(format!("  {says}"), Style::new().fg(MUTED)));
            }
        }
        let skip = (chosen + 1).saturating_sub(room.max(1));
        lines.drain(..skip);
        lines
    }

    /// One group: its settings under their headings, then what the one that's
    /// chosen does, and how that looks if there's room to show it.
    fn group_lines(&self, group: &Group, width: usize, room: usize) -> Vec<Line<'static>> {
        let mut list = Vec::new();
        let mut chosen = 0;
        let mut n = 0;
        for (heading, items) in group.parts {
            let items = items.iter().filter(|i| self.settings.uses(**i));
            let mut items = items.peekable();
            if items.peek().is_none() {
                continue;
            }
            if !list.is_empty() {
                list.push(Line::default());
            }
            if !heading.is_empty() {
                list.push(Line::from(Span::styled(
                    format!(" {} ", look::cut(heading, width.saturating_sub(2))),
                    look::label_style(),
                )));
            }
            for item in items {
                if n == self.at {
                    chosen = list.len();
                }
                list.push(self.row(*item, n == self.at, width));
                n += 1;
            }
        }
        let gap = usize::from(room > 8);
        let mut under = vec![Line::default(); gap];
        under.push(look::rule(width));
        under.extend(self.under(width));
        // The list comes first on a short screen, around the one chosen.
        if room < under.len() + 4 + gap {
            under.clear();
        }
        let view = room.saturating_sub(under.len() + gap).max(1);
        let from = (chosen + 2).min(list.len()).saturating_sub(view);
        let mut lines = vec![Line::default(); gap];
        lines.extend(list.into_iter().skip(from).take(view));
        lines.extend(under);
        let left = room.saturating_sub(lines.len() + 1);
        lines.extend(self.preview(width, left));
        lines
    }

    /// What the setting that's chosen does, or what's just been done.
    fn under(&self, width: usize) -> Vec<Line<'static>> {
        let Some(item) = self.item() else {
            return Vec::new();
        };
        let (words, style) = match (&self.done, &self.typing) {
            (Some(done), Some(_)) => (done.clone(), Style::new().fg(RED)),
            (Some(done), None) => (done.clone(), Style::new().fg(AMBER)),
            _ => (self.says(item), look::text()),
        };
        let lines = textwrap::wrap(&words, width.saturating_sub(4).max(1));
        lines
            .into_iter()
            .map(|l| Line::styled(format!("  {l}"), style))
            .collect()
    }

    /// How it looks as it's set, for what can be seen, in `room` lines.
    fn preview(&self, width: usize, room: usize) -> Vec<Line<'static>> {
        let Some(item) = self.item() else {
            return Vec::new();
        };
        let mut lines = vec![Line::default()];
        match item {
            Item::Accent
            | Item::TextColour
            | Item::TextOn
            | Item::TextBold
            | Item::Icons
            | Item::SpaceBetween
            | Item::Shown
            | Item::PinsMost
            | Item::PinLabel
                if room >= PREVIEW =>
            {
                let mut home = Home::new();
                home.set_settings(self.settings.clone());
                home.show_recent(self.recent.clone());
                home.choose_first();
                lines.extend(home.page(width, room, None, true));
            }
            Item::AutoFill | Item::CopiedLook | Item::OnePress if room >= 3 => {
                lines.extend(Home::sample_box(&self.settings, self.began, width));
            }
            Item::Copy | Item::Stamps if room >= PREVIEW => lines.extend(self.copied(width)),
            _ => return Vec::new(),
        }
        lines.truncate(room + 1);
        lines
    }

    /// A sample of what's copied, as the settings make it.
    fn copied(&self, width: usize) -> Vec<Line<'static>> {
        let s = &self.settings;
        let faint = Style::new().fg(look::faint());
        let words = look::text();
        let mut lines = vec![
            Line::styled("  Model 7 is out of control...", words.bold()),
            Line::styled("  https://youtu.be/kX3nB9aQ2", Style::new().fg(LINK)),
            Line::default(),
        ];
        let paras: [(&str, &[(&str, &str)]); 2] = [
            (
                "0:00",
                &[
                    ("0:00", "So this week the new model came out."),
                    ("0:04", "Nobody expected it to be this fast."),
                ],
            ),
            (
                "0:42",
                &[
                    ("0:42", "The first thing you notice is the speed."),
                    ("0:47", "It keeps track of very long documents."),
                ],
            ),
        ];
        for (start, sentences) in paras {
            match s.stamps {
                2 => {
                    for (at, said) in sentences {
                        lines.push(Line::from(vec![
                            Span::styled(format!("  [{at}] "), faint),
                            Span::styled(said.to_string(), words),
                        ]));
                    }
                }
                1 => {
                    let joined: Vec<&str> = sentences.iter().map(|(_, s)| *s).collect();
                    let joined = joined.join(" ");
                    let wrapped = textwrap::wrap(&joined, width.saturating_sub(12));
                    for (i, l) in wrapped.iter().enumerate() {
                        let lead = if i == 0 {
                            format!("  [{start}] ")
                        } else {
                            "         ".into()
                        };
                        lines.push(Line::from(vec![
                            Span::styled(lead, faint),
                            Span::styled(l.to_string(), words),
                        ]));
                    }
                }
                _ => {
                    let joined: Vec<&str> = sentences.iter().map(|(_, s)| *s).collect();
                    for l in textwrap::wrap(&joined.join(" "), width.saturating_sub(4)) {
                        lines.push(Line::styled(format!("  {l}"), words));
                    }
                }
            }
            lines.push(Line::default());
        }
        lines
    }

    /// What's asked before something's deleted.
    fn question(&self, step: &Step, width: usize) -> Vec<Line<'static>> {
        let faint = Style::new().fg(look::faint());
        let wrap = |s: &str, style: Style| -> Vec<Line<'static>> {
            textwrap::wrap(s, width.saturating_sub(4))
                .into_iter()
                .map(|l| Line::styled(format!("  {l}"), style))
                .collect()
        };
        let count = text::thousands(self.count);
        let mut lines = Vec::new();
        match step {
            Step::AllSure => {
                lines.push(Line::styled(
                    "  Are you sure?",
                    Style::new().fg(AMBER).bold(),
                ));
                lines.push(Line::default());
                lines.extend(wrap(
                    &format!("All {count} transcripts will be deleted, pinned ones too. This can't be undone."),
                    look::text(),
                ));
            }
            Step::AllType(typed) => {
                lines.push(Line::from(vec![
                    Span::styled("  Type ", look::text()),
                    Span::styled("DELETE ALL", Style::new().fg(AMBER).bold()),
                    Span::styled(" to confirm", look::text()),
                ]));
                lines.push(Line::default());
                let w = width.saturating_sub(6);
                let edge = Style::new().fg(green());
                lines.push(Line::styled(format!("  ╭{}╮", "─".repeat(w)), edge));
                lines.push(Line::from(vec![
                    Span::styled("  │ ", edge),
                    Span::styled(typed.clone(), look::text().bold()),
                    Span::styled(" ", Style::new().fg(INK).bg(green())),
                    Span::raw(" ".repeat(w.saturating_sub(typed.chars().count() + 2))),
                    Span::styled("│", edge),
                ]));
                lines.push(Line::styled(format!("  ╰{}╯", "─".repeat(w)), edge));
                lines.push(Line::default());
                lines.extend(wrap(
                    &format!("{ENTER} works once it says DELETE ALL exactly."),
                    faint,
                ));
            }
            Step::Copies => {
                lines.push(Line::styled(
                    "  Delete the older copies?",
                    Style::new().fg(AMBER).bold(),
                ));
                lines.push(Line::default());
                lines.extend(wrap(
                    &format!(
                        "{} copies will go. Each video keeps its ⭐ default copy.",
                        self.info.copies
                    ),
                    look::text(),
                ));
            }
            Step::Tidy => {
                lines.push(Line::styled(
                    format!(
                        "  Delete {} older than {}?",
                        match self.older() {
                            1 => "1 transcript".to_string(),
                            n => format!("{} transcripts", text::thousands(n)),
                        },
                        self.settings.value(Item::Tidy)
                    ),
                    Style::new().fg(AMBER).bold(),
                ));
                lines.push(Line::default());
                lines.extend(wrap(
                    "Tidying up deletes them now, and each time Transclip starts. Pinned videos stay. Esc goes back to change it.",
                    look::text(),
                ));
            }
            Step::Forget => {
                let question = format!("Forget {}?", self.used_podcasts());
                lines.extend(wrap(&question, Style::new().fg(AMBER).bold()));
                lines.push(Line::default());
                lines.extend(wrap(
                    "Podcasts you've added or changed stay. History stays too.",
                    look::text(),
                ));
            }
            Step::Model => {
                lines.push(Line::styled(
                    "  Delete the speech model?",
                    Style::new().fg(AMBER).bold(),
                ));
                lines.push(Line::default());
                lines.extend(wrap(
                    "It downloads again the next time a video needs it.",
                    look::text(),
                ));
            }
        }
        lines
    }

    /// What a setting does, in plain words.
    fn says(&self, item: Item) -> String {
        let s = &self.settings;
        let count = match self.count {
            1 => "1 transcript".to_string(),
            n => format!("{} transcripts", text::thousands(n)),
        };
        match item {
            Item::Accent => "What's lit: keys, headings and the row you're on.".into(),
            Item::TextColour => {
                "The colour of text that isn't lit. Return keeps colours of your own, by their codes."
                    .into()
            }
            Item::TextOn => "Which text has that colour.".into(),
            Item::TextBold => "Thicker letters, which are easier to read on some screens.".into(),
            Item::Icons => {
                "What shows where each one's from. Small and Spaced need an icon font (a Nerd Font). Badges work in any."
                    .into()
            }
            Item::SpaceBetween => "An empty line between the ones listed on the front page.".into(),
            Item::Shown => "How many the front page lists, under any that are pinned.".into(),
            Item::PinsMost => {
                "How many you can pin to the top of the front page with P. At 0 there's no pinning."
                    .into()
            }
            Item::PinLabel => "What it says over the pinned ones. Leave it empty for nothing.".into(),
            Item::Keys => {
                "Whether a key is lit in its word, under the page, or beside it on the frame.".into()
            }
            Item::Time => "How times are shown.".into(),
            Item::Rain => {
                "Green code rains Transclip away as you leave it. Return opens a page to change how it looks and play it."
                    .into()
            }
            Item::RainSpeed => {
                "How fast it rains as you leave. Higher is faster. To see it, open Rain on exit and press P."
                    .into()
            }
            Item::CaptionsFirst if s.here => format!(
                "Off: everything is transcribed on {HERE} with {}, even when it has words of its own.",
                Model::Parakeet.name()
            ),
            Item::CaptionsFirst => {
                "A video's own captions, or a podcast's own transcript, are quicker and free. It's only transcribed when there are none."
                    .into()
            }
            Item::Model | Item::Service if s.here && s.model.usable() == Model::ElevenLabs => {
                "Not used just now, as \"Use captions first\" is off, which always uses the local model."
                    .into()
            }
            Item::Model => {
                format!("Parakeet runs on {HERE}, free and private. ElevenLabs is online and paid, and always says the price before anything is sent.")
            }
            Item::Service => {
                "Your key, and what to ask ElevenLabs for: the language, who's speaking, and names to get right."
                    .into()
            }
            Item::Podcasts => {
                "Where Transclip looks for transcripts that podcasts publish themselves. Open it to see them, test one, add one or turn one off."
                    .into()
            }
            Item::Copy if s.copy => "They're ready to paste as soon as the transcript is made.".into(),
            Item::Copy => "They're only copied when you press C.".into(),
            Item::Stamps => {
                "A time in front of each paragraph or sentence, in what's copied and in text files."
                    .into()
            }
            Item::SaveTo => {
                "A text file of each link's words, as well as in History. Your own files have their own, below."
                    .into()
            }
            Item::PaperText => {
                "A text file of the words, in the same folder as what Transclip makes of your file."
                    .into()
            }
            Item::PaperSubtitles => {
                "The words with their times (.srt), for a video player or an editor such as iMovie or Final Cut."
                    .into()
            }
            Item::PaperOriginal => {
                "All that ElevenLabs answers with (.json), just as it sent it. It's paid for, so it's worth keeping."
                    .into()
            }
            Item::AutoFill => {
                "Looks at this Mac's clipboard every second while the front page is open and the box is empty. A link copied on an iPhone nearby counts. Nothing is kept, or started by itself."
                    .into()
            }
            Item::OnePress if s.one_press => {
                "One Return pastes the link and starts it, so you won't see the link first. Esc stops it."
                    .into()
            }
            Item::OnePress => "Return puts the link in the box. Return again starts it.".into(),
            Item::CopiedLook if s.copied == Copied::Link => {
                "You can see the link, so one Return starts it.".into()
            }
            Item::CopiedLook => "How the box says there's a copied link.".into(),
            Item::KeepHistory => format!(
                "{count} kept on {HERE}. On: each new one is kept, to open, search and pin. Off: new ones aren't, and those you have stay until you delete them."
            ),
            Item::RememberPodcasts => {
                "Keep a list of the podcasts you use, and where each one publishes its transcripts. It's separate from your history. Podcasts you add yourself are always kept."
                    .into()
            }
            Item::KeepVideo => {
                "Whether to keep the video of a link as well as its words. Its audio is chosen on the front page."
                    .into()
            }
            Item::AskAbove => {
                "Something bigger than this isn't kept from a link without asking. Type a size like 750mb or 1.5gb."
                    .into()
            }
            Item::Quality => "The biggest picture to get. Bigger ones take more room.".into(),
            Item::Bin => {
                "How long what you delete stays in the bin, to put back. In days, months and years, or until a date."
                    .into()
            }
            Item::Tidy if self.older() > 0 && s.tidy != self.tidy_was => format!(
                "{} older than this, asked about as you leave Options. After that they're deleted each time Transclip starts. Pinned ones never are.",
                match self.older() {
                    1 => "1 transcript is".to_string(),
                    n => format!("{} transcripts are", text::thousands(n)),
                }
            ),
            Item::Tidy => {
                "Deletes transcripts older than this each time Transclip starts. Pinned ones never are."
                    .into()
            }
            Item::Folder => {
                let used = self.info.used.filter(|used| *used > 0);
                let used = used.map(|used| format!(" {} so far.", saving::size(used)));
                format!(
                    "Audio, videos and what's made of your own files go in here.{} What's been saved already stays where it is.",
                    used.unwrap_or_default()
                )
            }
            Item::DeleteAll => format!(
                "{count}, {} words. This deletes every one of them, pinned ones too. Your settings and podcasts stay.",
                text::thousands(self.words)
            ),
            Item::OlderCopies => format!(
                "{} copies that aren't the one you use. When you've done something more than once, this keeps that one and deletes the rest.",
                self.info.copies
            ),
            Item::SpeechModel => match self.info.model {
                None => "It isn't downloaded. It's only used when something has no captions.".into(),
                Some(bytes) => format!(
                    "Parakeet, {} MB on {HERE}. Deleting it frees the space. It downloads again the next time it's needed.",
                    bytes / 1_000_000
                ),
            },
            Item::Restore => {
                "Puts every setting back as it started. Your history, files, colours and key stay, and how long the bin keeps things."
                    .into()
            }
        }
    }

    fn row(&self, item: Item, chosen: bool, width: usize) -> Line<'static> {
        let name = item.name();
        if item == Item::Restore {
            let style = if chosen {
                picked()
            } else {
                Style::new().fg(LINK)
            };
            let pad = " ".repeat(width.saturating_sub(4 + name.len()));
            let spans = vec![
                marker(chosen),
                Span::raw(" "),
                Span::styled(name, style),
                Span::styled(format!("{pad}› "), style),
            ];
            return look::banded(spans, chosen);
        }
        let (style, muted) = match chosen {
            true => (picked(), picked()),
            false => (look::text(), Style::new().fg(MUTED)),
        };
        let room = width.saturating_sub(4 + Span::raw(name).width() + 1);
        let cursor = Span::styled(" ", Style::new().fg(INK).bg(green()));
        let right: Vec<Span<'static>> = match (&self.typing, item) {
            (Some(field), _) if chosen => {
                let typed = look::cut_start(field.text(), room.saturating_sub(1));
                vec![Span::styled(typed, picked()), cursor]
            }
            (_, Item::PinLabel) if chosen => vec![Span::styled(self.value(item), picked()), cursor],
            (_, Item::PinLabel) if self.value(item).is_empty() => vec![Span::styled("None", muted)],
            (_, Item::Folder) => {
                vec![Span::styled(
                    look::cut_start(&self.value(item), room),
                    muted,
                )]
            }
            _ => vec![Span::styled(look::cut(&self.value(item), room), muted)],
        };
        let used = 3 + Span::raw(name).width() + right.iter().map(Span::width).sum::<usize>();
        let mut spans = vec![
            marker(chosen),
            Span::raw(" "),
            Span::styled(name, style),
            Span::raw(" ".repeat(width.saturating_sub(used))),
        ];
        spans.extend(right);
        spans.push(Span::raw(" "));
        look::banded(spans, chosen)
    }
}

/// The row's spans, with a soft band right across behind them if chosen.
pub fn banded(spans: Vec<Span<'static>>, chosen: bool, width: usize) -> Line<'static> {
    if !chosen {
        return Line::from(spans);
    }
    let used: usize = spans.iter().map(Span::width).sum();
    let mut spans = spans;
    spans.push(Span::raw(" ".repeat(width.saturating_sub(used + 1))));
    Line::from(
        spans
            .into_iter()
            .map(|s| s.patch_style(Style::new().bg(look::band())))
            .collect::<Vec<_>>(),
    )
}

pub fn picked() -> Style {
    Style::new().fg(green()).add_modifier(Modifier::BOLD)
}

/// A section's name, and a line from it to the end.
pub fn heading(name: &str, width: usize) -> Line<'static> {
    let quiet = Style::new().fg(look::quiet());
    Line::from(vec![
        Span::raw("  "),
        Span::styled("─ ", quiet),
        Span::styled(name.to_string(), look::text()),
        Span::raw(" "),
        Span::styled("─".repeat(width.saturating_sub(name.len() + 6)), quiet),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::KeyModifiers;

    fn options() -> Options {
        let info = Info {
            keep_on: true,
            copies: 2,
            model: Some(640_000_000),
            older: [3, 1, 0],
            podcasts: Some(41),
            sources: Some(43),
            used: Some(2_610_000_000),
        };
        Options::new(Settings::default(), Recent::sample(), info)
    }

    /// It's a record of what someone listens to: off until they say, and
    /// forgotten only if they say.
    #[cfg(not(windows))]
    #[test]
    fn turning_remembering_podcasts_off_asks_before_forgetting() {
        let mut o = options();
        go_to(&mut o, Item::RememberPodcasts);
        assert_eq!(o.value(Item::RememberPodcasts), "Off");
        let shown = screen(&o, 80, 45);
        assert!(shown.contains("Keep a list of the podcasts you use, and where each one"));
        press(&mut o, KeyCode::Right);
        assert_eq!(o.value(Item::RememberPodcasts), "On");
        assert_eq!(o.step, None);
        // Off, and those there are stay.
        press(&mut o, KeyCode::Left);
        let shown = screen(&o, 80, 45);
        assert!(
            shown.contains("Forget the 41 podcasts you've used?"),
            "{shown}"
        );
        assert!(shown.contains("Podcasts you've added or changed stay. History stays too."));
        assert!(shown.contains("⏎ Forget them") || cfg!(windows), "{shown}");
        assert!(shown.contains("Esc Keep them"));
        press(&mut o, KeyCode::Esc);
        let Left::Done(settings, asks) = leave(&mut o) else {
            panic!("not left");
        };
        assert_eq!((settings.remember, asks), (Some(false), Asks::default()));
        go_to(&mut o, Item::RememberPodcasts);
        // Off, and forgotten.
        press(&mut o, KeyCode::Right);
        press(&mut o, KeyCode::Right);
        press(&mut o, KeyCode::Enter);
        assert!(screen(&o, 80, 45).contains("will be forgotten as you leave Options."));
        assert!(o.left(true).asks().forget_used);
        // Unless it's turned on again first.
        press(&mut o, KeyCode::Right);
        assert!(!o.left(true).asks().forget_used);
        // R is another way to turn it off, and asks too.
        press(&mut o, KeyCode::Char('r'));
        assert_eq!(o.step, Some(Step::Forget));
        press(&mut o, KeyCode::Esc);
        press(&mut o, KeyCode::Char('r'));
        assert_eq!((o.step.clone(), o.settings.remember), (None, Some(false)));
        press(&mut o, KeyCode::Right);
        // With none to forget, there's nothing to ask.
        o.info.podcasts = Some(0);
        press(&mut o, KeyCode::Right);
        assert_eq!((o.step.clone(), o.settings.remember), (None, Some(false)));
        // Nor is not being able to tell the same as none.
        o.info.podcasts = None;
        o.settings.remember = Some(true);
        press(&mut o, KeyCode::Right);
        assert!(screen(&o, 80, 45).contains("Forget the podcasts you've used?"));
        press(&mut o, KeyCode::Esc);
        o.info.podcasts = Some(1);
        o.settings.remember = Some(true);
        press(&mut o, KeyCode::Right);
        assert!(screen(&o, 80, 45).contains("Forget the podcast you've used?"));
    }

    /// What's on the screen, as if it weren't in lines or boxes.
    fn words(o: &Options, width: u16) -> String {
        let shown = screen(o, width, 45);
        let words = shown.split(|c: char| c.is_whitespace() || "│╭╮╰╯─".contains(c));
        let words: Vec<&str> = words.filter(|w| !w.is_empty()).collect();
        words.join(" ")
    }

    /// On a phone, with what each says whole.
    #[cfg(not(windows))]
    #[test]
    fn remembering_podcasts_can_be_read_on_a_phone() {
        let mut o = options();
        go_to(&mut o, Item::RememberPodcasts);
        let words = |o: &Options| words(o, 59);
        let shown = words(&o);
        assert!(
            shown.contains("where each one publishes its transcripts."),
            "{shown}"
        );
        assert!(
            shown.contains("Podcasts you add yourself are always kept."),
            "{shown}"
        );
        o.settings.remember = Some(true);
        press(&mut o, KeyCode::Right);
        let shown = words(&o);
        assert!(
            shown.contains("Forget the 41 podcasts you've used?"),
            "{shown}"
        );
        assert!(
            shown.contains("changed stay. History stays too."),
            "{shown}"
        );
    }

    #[test]
    fn deleting_history_says_podcasts_stay() {
        let mut o = options();
        go_to(&mut o, Item::DeleteAll);
        let shown = words(&o, 100);
        assert!(
            shown.contains("Your settings and podcasts stay."),
            "{shown}"
        );
    }

    impl Left {
        fn asks(self) -> Asks {
            match self {
                Left::Done(_, asks) | Left::Quit(_, asks) => asks,
            }
        }
    }

    fn press(o: &mut Options, code: KeyCode) -> Option<Left> {
        o.take(Event::Key(code.into()), true)
    }

    /// Back to the page they're all on, and out of that.
    fn leave(o: &mut Options) -> Left {
        assert_eq!(press(o, KeyCode::Esc), None);
        assert!(o.group.is_none());
        press(o, KeyCode::Esc).expect("it wasn't left")
    }

    fn type_in(o: &mut Options, words: &str) {
        for c in words.chars() {
            assert_eq!(press(o, KeyCode::Char(c)), None);
        }
    }

    fn go_to(o: &mut Options, item: Item) {
        let has = |g: &Group| g.parts.iter().any(|(_, all)| all.contains(&item));
        let group = GROUPS.iter().position(has).unwrap();
        o.group = Some(group);
        let at = o.items(&GROUPS[group]).iter().position(|i| *i == item);
        o.at = at.unwrap_or_else(|| panic!("{item:?} isn't shown"));
    }

    fn screen(o: &Options, w: u16, h: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| o.draw(f)).unwrap();
        let buf = term.backend().buffer();
        (0..h)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Deleting all history asks "are you sure", then for DELETE ALL typed
    /// exactly; Esc at either keeps them.
    #[test]
    fn deleting_all_history_takes_two_steps() {
        let mut o = options();
        go_to(&mut o, Item::DeleteAll);
        press(&mut o, KeyCode::Enter);
        assert_eq!(o.step, Some(Step::AllSure));
        assert!(screen(&o, 80, 40).contains("Yes, go on"));
        press(&mut o, KeyCode::Esc);
        assert_eq!(o.step, None);

        press(&mut o, KeyCode::Enter);
        press(&mut o, KeyCode::Enter);
        assert_eq!(o.step, Some(Step::AllType(String::new())));
        type_in(&mut o, "delete all");
        press(&mut o, KeyCode::Enter);
        assert_eq!(o.step, Some(Step::AllType("delete all".into())));
        assert!(!o.asks.delete_all);
        for _ in 0.."delete all".len() {
            press(&mut o, KeyCode::Backspace);
        }
        type_in(&mut o, "DELETE ALL");
        assert!(screen(&o, 80, 40).contains("Delete everything"));
        press(&mut o, KeyCode::Enter);
        assert_eq!(o.step, None);
        assert_eq!(o.value(Item::DeleteAll), "To be deleted");
        assert_eq!(
            o.done.as_deref(),
            Some("All 5 transcripts will be deleted as you leave Options.")
        );
        assert_eq!(
            leave(&mut o).asks(),
            Asks {
                delete_all: true,
                ..Asks::default()
            }
        );
    }

    #[test]
    fn nothing_is_asked_with_nothing_to_delete() {
        let mut o = options();
        o.count = 0;
        o.info = Info::default();
        for item in [Item::DeleteAll, Item::OlderCopies, Item::SpeechModel] {
            go_to(&mut o, item);
            press(&mut o, KeyCode::Enter);
            assert_eq!(o.step, None, "{item:?}");
        }
        assert_eq!(o.value(Item::OlderCopies), "None");
        assert_eq!(o.value(Item::SpeechModel), "Not downloaded");
    }

    #[test]
    fn copies_and_the_model_are_deleted_on_leaving() {
        let mut o = options();
        go_to(&mut o, Item::OlderCopies);
        assert_eq!(o.value(Item::OlderCopies), "2 to delete");
        press(&mut o, KeyCode::Enter);
        assert_eq!(o.step, Some(Step::Copies));
        press(&mut o, KeyCode::Enter);
        go_to(&mut o, Item::SpeechModel);
        assert_eq!(o.value(Item::SpeechModel), "640 MB");
        press(&mut o, KeyCode::Enter);
        press(&mut o, KeyCode::Enter);
        go_to(&mut o, Item::KeepHistory);
        press(&mut o, KeyCode::Right);
        assert_eq!(o.value(Item::KeepHistory), "Off");
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        let Some(Left::Quit(_, asks)) = o.take(Event::Key(ctrl_c), true) else {
            panic!("not left");
        };
        assert_eq!(
            asks,
            Asks {
                keep_on: Some(false),
                delete_all: false,
                delete_copies: true,
                delete_model: true,
                tidy: false,
                forget_used: false,
            }
        );
    }

    /// Tidying up, newly chosen, asks before deleting any as Options is left;
    /// quitting instead leaves it as it was.
    #[test]
    fn tidying_up_asks_before_it_deletes() {
        let mut o = options();
        go_to(&mut o, Item::Tidy);
        press(&mut o, KeyCode::Right);
        assert_eq!(o.value(Item::Tidy), "30 days");
        assert!(screen(&o, 80, 44).contains("3 transcripts are older than this"));
        go_to(&mut o, Item::SpaceBetween);
        assert_eq!(press(&mut o, KeyCode::Esc), None);
        assert_eq!(o.step, None, "not until Options is left");
        assert_eq!(press(&mut o, KeyCode::Esc), None);
        assert_eq!(o.step, Some(Step::Tidy));
        // Shown wherever it was asked from.
        let asked = screen(&o, 80, 44);
        assert!(
            asked.contains("Delete 3 transcripts older than 30 days?"),
            "{asked}"
        );
        assert!(asked.contains("Delete them and leave"), "{asked}");
        assert_eq!(press(&mut o, KeyCode::Esc), None);
        assert_eq!(o.step, None);
        press(&mut o, KeyCode::Esc);
        let Some(Left::Done(chosen, asks)) = press(&mut o, KeyCode::Enter) else {
            panic!("not left");
        };
        assert_eq!((chosen.tidy, asks.tidy), (30, true));

        // Quitting without saying yes.
        let mut o = options();
        go_to(&mut o, Item::Tidy);
        press(&mut o, KeyCode::Right);
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        let Some(Left::Quit(chosen, asks)) = o.take(Event::Key(ctrl_c), true) else {
            panic!("not left");
        };
        assert_eq!((chosen.tidy, asks.tidy), (0, false));

        // Nothing older than a year: nothing to ask.
        let mut o = options();
        go_to(&mut o, Item::Tidy);
        press(&mut o, KeyCode::Left);
        assert_eq!(o.value(Item::Tidy), "1 year");
        let Left::Done(chosen, asks) = leave(&mut o) else {
            panic!("not left");
        };
        assert_eq!((chosen.tidy, asks.tidy), (365, false));
    }

    /// With nothing kept, the preview has made-up videos, but nothing says
    /// there are any to delete.
    #[test]
    fn the_made_up_preview_is_only_a_preview() {
        let mut o = Options::new(Settings::default(), Recent::default(), Info::default());
        go_to(&mut o, Item::Accent);
        assert!(screen(&o, 80, 44).contains("Your newest video"));
        go_to(&mut o, Item::DeleteAll);
        assert_eq!(o.value(Item::DeleteAll), "0 transcripts");
        press(&mut o, KeyCode::Enter);
        assert_eq!(o.step, None);
        go_to(&mut o, Item::KeepHistory);
        assert!(screen(&o, 80, 44).contains("0 transcripts kept"));
    }

    #[cfg(not(windows))]
    #[test]
    fn the_rain_is_turned_off_and_its_page_opened() {
        let mut o = options();
        go_to(&mut o, Item::Rain);
        let shown = screen(&o, 80, 45);
        assert!(shown.contains("On · Default  "), "{shown}");
        assert!(shown.contains("Green code rains Transclip away"), "{shown}");
        press(&mut o, KeyCode::Right);
        assert_eq!(o.value(Item::Rain), "Off");
        press(&mut o, KeyCode::Char('r'));
        assert_eq!(o.value(Item::Rain), "On · Default");
        press(&mut o, KeyCode::Enter);
        assert!(o.opening_rain);
        // Said whole on a phone, however long the profile's name.
        o.settings.rain.turn(crate::rain::Dial::Up, true);
        o.settings.rain.save("My very long storm of it").unwrap();
        assert!(screen(&o, 43, 30).contains("My very long"));
    }

    #[cfg(not(windows))]
    #[test]
    fn how_fast_it_rains_is_changed_here_too() {
        let mut o = options();
        go_to(&mut o, Item::RainSpeed);
        let shown = screen(&o, 43, 30);
        assert!(shown.contains("105%"), "{shown}");
        assert!(shown.contains("Higher is"), "{shown}");
        press(&mut o, KeyCode::Right);
        assert_eq!(o.value(Item::RainSpeed), "110%");
        let speed = |o: &Options| o.settings.rain.dials().at(crate::rain::Dial::Speed);
        assert_eq!(speed(&o), 110.0);
        press(&mut o, KeyCode::Char('r'));
        assert_eq!(speed(&o), 105.0);
        assert_eq!(o.value(Item::Rain), "On · Default");
        // What wasn't saved is kept, and it says so.
        o.settings.rain.turn(crate::rain::Dial::Fall, true);
        o.settings.rain.along(true);
        press(&mut o, KeyCode::Right);
        let shown = screen(&o, 80, 40);
        assert!(shown.contains("saved as Earlier 1."), "{shown}");
        assert!(o.settings.rain.has("Earlier 1"));
    }

    /// Letters are typed into the label, r with them; elsewhere r resets.
    #[test]
    fn the_pinned_label_is_typed_in() {
        let mut o = options();
        go_to(&mut o, Item::PinLabel);
        type_in(&mut o, "Later reads");
        press(&mut o, KeyCode::Backspace);
        assert_eq!(o.settings.pin_label, "Later read");
        o.take(Event::Paste(", and a lot more to say".into()), true);
        assert_eq!(o.settings.pin_label.chars().count(), 20);
        assert!(screen(&o, 80, 40).contains(&o.settings.pin_label));

        go_to(&mut o, Item::PinsMost);
        press(&mut o, KeyCode::Right);
        assert_eq!(o.value(Item::PinsMost), "6");
        type_in(&mut o, "r");
        assert_eq!(o.value(Item::PinsMost), "5");
        // Restore puts back every one.
        go_to(&mut o, Item::Restore);
        press(&mut o, KeyCode::Enter);
        assert_eq!(o.settings, Settings::default());
    }

    /// Each section's preview, and the settings under it in sections.
    /// The same row at any size, on the page itself.
    #[test]
    fn keys_can_be_shown_in_their_words_and_it_changes_at_once() {
        let mut o = options();
        go_to(&mut o, Item::Keys);
        assert_eq!(o.value(Item::Keys), "In the word");
        press(&mut o, KeyCode::Right);
        assert_eq!(o.value(Item::Keys), "Beside the word");
        assert!(screen(&o, 59, 40).contains("←→  Change"));
        press(&mut o, KeyCode::Right);
        for (w, h) in [(59, 40), (59, 12), (30, 10), (120, 50)] {
            let s = screen(&o, w, h);
            let last = s.lines().last().unwrap();
            assert!(last.trim_end().ends_with("Esc"), "{s}");
            assert!(w < 40 || last.contains(" Change "), "{s}");
        }
        // What Esc does is still said where something would be deleted.
        go_to(&mut o, Item::OlderCopies);
        press(&mut o, KeyCode::Enter);
        assert!(screen(&o, 59, 40).contains("Esc Keep them"));
    }

    #[test]
    fn a_code_typed_or_pasted_on_text_colour_opens_the_saved_colours() {
        let mut o = options();
        go_to(&mut o, Item::TextColour);
        press(&mut o, KeyCode::Enter);
        assert_eq!(o.choosing.take(), Some("".into()));
        press(&mut o, KeyCode::Char('#'));
        assert_eq!(o.choosing.take(), Some("#".into()));
        o.take(Event::Paste("#8FD6BD".into()), true);
        assert_eq!(o.choosing.take(), Some("#8FD6BD".into()));
        go_to(&mut o, Item::Accent);
        o.take(Event::Paste("#8FD6BD".into()), true);
        press(&mut o, KeyCode::Char('#'));
        assert_eq!(o.choosing, None);
    }

    #[test]
    fn there_are_six_pages_and_each_says_what_is_on_it() {
        let mut o = options();
        let shown = screen(&o, 59, 34);
        for g in &GROUPS {
            assert!(shown.contains(g.name) && shown.contains(g.about), "{shown}");
        }
        // Return opens one, and Esc comes back to it.
        press(&mut o, KeyCode::End);
        press(&mut o, KeyCode::Enter);
        let shown = screen(&o, 59, 34);
        assert!(shown.contains("Options  Start again"), "{shown}");
        assert!(shown.contains(" DELETE ") && shown.contains("Delete the speech model"));
        assert!(shown.contains("5 transcripts, "), "{shown}");
        press(&mut o, KeyCode::Esc);
        assert_eq!((o.group, o.at), (None, Options::groups().len() - 1));
        press(&mut o, KeyCode::Char('?'));
        assert!(screen(&o, 59, 34).contains("Choose a page"));
        assert_eq!(press(&mut o, KeyCode::Esc), None);
        assert!(press(&mut o, KeyCode::Esc).is_some());
    }

    #[test]
    fn what_can_be_seen_has_a_preview_if_there_is_room() {
        let mut o = options();
        go_to(&mut o, Item::Icons);
        assert!(screen(&o, 80, 44).contains("Your newest video"));
        assert!(!screen(&o, 80, 20).contains("Your newest video"));
        // Off, nothing's waiting; on, each look shows as it's chosen.
        if crate::clipboard::CAN_READ {
            go_to(&mut o, Item::AutoFill);
            assert!(!screen(&o, 59, 44).contains(" Paste │"));
            press(&mut o, KeyCode::Right);
            assert!(screen(&o, 59, 44).contains(" Paste │"));
            go_to(&mut o, Item::OnePress);
            press(&mut o, KeyCode::Right);
            assert!(screen(&o, 59, 44).contains("Paste & go │"));
            go_to(&mut o, Item::CopiedLook);
            press(&mut o, KeyCode::Left);
            assert!(screen(&o, 59, 44).contains("youtu.be"));
        }
        go_to(&mut o, Item::Stamps);
        press(&mut o, KeyCode::Right);
        let copied = screen(&o, 80, 44);
        assert!(copied.contains("[0:00]"), "{copied}");
        // But a question before deleting is always shown, however short.
        go_to(&mut o, Item::OlderCopies);
        press(&mut o, KeyCode::Enter);
        for h in [6, 10, 14] {
            let asked = screen(&o, 80, h);
            assert!(asked.contains("Delete the older copies?"), "{asked}");
        }
    }

    #[test]
    fn a_size_and_a_folder_are_typed_on_their_rows() {
        let mut o = options();
        go_to(&mut o, Item::AskAbove);
        assert_eq!(o.value(Item::AskAbove), "500 MB");
        type_in(&mut o, "750mb");
        assert!(screen(&o, 59, 40).contains("750mb"));
        press(&mut o, KeyCode::Enter);
        assert_eq!(o.value(Item::AskAbove), "750 MB");
        type_in(&mut o, "7xb");
        press(&mut o, KeyCode::Enter);
        assert!(screen(&o, 59, 40).contains("like 750mb or 1.5gb"));
        press(&mut o, KeyCode::Esc);
        assert_eq!(o.value(Item::AskAbove), "750 MB");
        o.take(Event::Paste("1.5gb".into()), true);
        press(&mut o, KeyCode::Enter);
        assert_eq!(o.value(Item::AskAbove), "1.5 GB");
        press(&mut o, KeyCode::Left);
        assert_eq!(o.value(Item::AskAbove), "Never ask");
        press(&mut o, KeyCode::Char('r'));
        assert_eq!(o.value(Item::AskAbove), "500 MB");
        go_to(&mut o, Item::Folder);
        assert!(words(&o, 80).contains("2.6 GB so far."));
        type_in(&mut o, "~/Movies/Clips");
        press(&mut o, KeyCode::Enter);
        assert_eq!(o.value(Item::Folder), "~/Movies/Clips");
        press(&mut o, KeyCode::Enter);
        type_in(&mut o, "Movies");
        press(&mut o, KeyCode::Enter);
        assert!(screen(&o, 80, 40).contains("Type a whole folder"));
        press(&mut o, KeyCode::Esc);
        assert_eq!(o.value(Item::Folder), "~/Movies/Clips");
    }

    /// Rows that do nothing as things are set aren't there, and come back.
    #[test]
    fn turning_one_off_takes_what_needs_it_away() {
        let mut o = options();
        go_to(&mut o, Item::KeepVideo);
        assert!(!screen(&o, 59, 40).contains("Best picture"));
        press(&mut o, KeyCode::Right);
        assert_eq!(o.value(Item::KeepVideo), "Ask me");
        assert!(screen(&o, 59, 40).contains("Best picture"));
    }

    #[test]
    fn every_page_fits_any_screen_with_the_row_chosen_in_sight() {
        for in_word in [false, true] {
            look::set_words(look::Words {
                in_word,
                ..look::words()
            });
            let mut o = options();
            o.settings.keys_in_word = in_word;
            for (w, h) in [(59, 40), (59, 12), (30, 9), (12, 5), (4, 2), (150, 60)] {
                for group in Options::groups() {
                    (o.group, o.at) = (None, group);
                    let shown = screen(&o, w, h);
                    let name = GROUPS[group].name;
                    assert!(w < 30 || shown.contains(name), "{name} {w}x{h}\n{shown}");
                    o.group = Some(group);
                    for (at, item) in o.items(&GROUPS[group]).into_iter().enumerate() {
                        o.at = at;
                        let shown = screen(&o, w, h);
                        let name = &item.name()[..8.min(item.name().len())];
                        assert!(w < 59 || shown.contains(name), "{name} {w}x{h}\n{shown}");
                    }
                }
            }
        }
    }
}
