//! Your files: one or several of a person's own, or of what's been kept, and
//! what to make of them. With several of a kind it asks first whether to join
//! them, in the order they're numbered in, or keep them separate; then what's
//! wanted from them. One file goes straight to that.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use anyhow::Result;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::{DefaultTerminal, Frame};

use crate::field::{self, Field, Look};
use crate::history::VideoKey;
use crate::library::{Item, Kind};
use crate::look::{self, ENTER, Hint, MORE, MUTED, RED, Strand, capped, green, marker};
use crate::media::Facts;
use crate::scribe::Model;
use crate::{HERE, cleanup, media, text, typing, viewer};

/// Which models have listened to one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Heard {
    /// Their transcripts are there.
    pub made: Vec<Model>,
    /// There was nothing said, by what they heard.
    pub nothing: Vec<Model>,
    /// One that was paid for is in the bin.
    pub paid_in_bin: bool,
}

/// One of them, and what's known of it.
#[derive(Clone, Debug)]
pub struct Chosen {
    pub path: PathBuf,
    pub title: String,
    /// What History knows it by.
    pub key: VideoKey,
    pub facts: Facts,
    pub bytes: u64,
    /// On a drive that could be taken out.
    pub away: bool,
    /// What's been made of its words already.
    pub done: Heard,
    /// For one that was kept from a link: that, and whose it is.
    pub link: Option<String>,
    pub whose: Option<String>,
}

impl Chosen {
    fn video(&self) -> bool {
        self.facts.picture.is_some()
    }

    fn heard(&self) -> bool {
        self.facts.sound.is_some()
    }

    fn strand(&self) -> Strand {
        match self.video() {
            true => Strand::Video,
            false => Strand::Audio,
        }
    }
}

/// What's wanted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ticks {
    pub words: bool,
    pub audio: bool,
    pub video: bool,
}

impl Ticks {
    const NAMES: [&str; 3] = ["transcript", "audio", "video"];

    /// As it's written down: "transcript audio".
    pub fn words_for(self) -> String {
        let on = [self.words, self.audio, self.video];
        let named = Ticks::NAMES.into_iter().zip(on);
        let named = named.filter(|(_, on)| *on).map(|(name, _)| name);
        named.collect::<Vec<_>>().join(" ")
    }

    pub fn read(words: &str) -> Ticks {
        let has = |name: &str| words.split_whitespace().any(|w| w == name);
        let [words, audio, video] = Ticks::NAMES.map(has);
        Ticks {
            words,
            audio,
            video,
        }
    }
}

/// What to make: as it was chosen last, to start with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Make {
    /// From one file, or from each.
    pub each: Ticks,
    /// From videos that are joined, and from recordings that are.
    pub video: Ticks,
    pub audio: Ticks,
}

impl Default for Make {
    fn default() -> Make {
        let each = Ticks {
            words: true,
            ..Ticks::default()
        };
        Make {
            each,
            video: Ticks {
                video: true,
                ..each
            },
            audio: Ticks {
                audio: true,
                ..each
            },
        }
    }
}

/// What will be made, by which of the files.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// Whose words are wanted, for themselves or for those of all.
    pub words: Vec<usize>,
    /// They're each to be on what's made; if not, only what's joined is.
    pub words_each: bool,
    pub words_joined: Vec<usize>,
    pub audio: Vec<usize>,
    pub audio_joined: Vec<usize>,
    pub video_joined: Vec<usize>,
    /// Copied in from another drive first.
    pub copied: Vec<usize>,
}

impl Plan {
    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
            && self.audio.is_empty()
            && self.audio_joined.is_empty()
            && self.video_joined.is_empty()
    }

    /// Whether it's the words of one file and nothing else.
    pub fn just_words(&self) -> bool {
        self.words.len() == 1
            && self.words_joined.is_empty()
            && self.audio.is_empty()
            && self.audio_joined.is_empty()
            && self.video_joined.is_empty()
            && self.copied.is_empty()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Asked {
    Back,
    Quit,
    /// Choose what transcribes.
    Model,
    Make,
}

/// Something that can be wanted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Want {
    Video,
    Audio,
    Words,
    /// Not made of them, but done to them first.
    Copy,
}

#[derive(Clone)]
pub struct Files {
    pub files: Vec<Chosen>,
    pub make: Make,
    /// Copy those on another drive in first.
    pub copy: bool,
    /// What's joined is called.
    pub name: String,
    /// The person said what it's called.
    named: bool,
    /// What's been joined before, by its name and what History knows it by.
    pub before: Vec<(String, VideoKey)>,
    /// What the folder that it's all saved in is called.
    pub folder: String,
    /// Whether what's written of theirs is saved with it, by Options.
    pub papers: bool,
    /// Whether History is on.
    pub history: bool,
    pub model: Model,
    /// The ones to join, in this order.
    order: Vec<usize>,
    /// They're to be kept separate: that's been said, not only not said yet.
    separate: bool,
    /// On the second page, which asks what's wanted.
    second: bool,
    at: usize,
    typing: Option<Field>,
    said: Option<(String, bool)>,
    help: bool,
}

/// How many seconds of sound are transcribed here in one, and of video and of
/// sound made again, near enough: as measured on an M2 (30 December 2026).
const WORDS_A_SECOND: f64 = 30.0;
const VIDEO_A_SECOND: f64 = 4.0;
const SOUND_A_SECOND: f64 = 120.0;

impl Files {
    pub fn new(files: Vec<Chosen>, make: Make, model: Model) -> Files {
        let mut page = Files {
            name: name_for(&files.iter().collect::<Vec<_>>()),
            files,
            make,
            copy: false,
            named: false,
            before: Vec::new(),
            folder: "Transclip".into(),
            papers: true,
            history: true,
            model,
            order: Vec::new(),
            separate: false,
            second: false,
            at: 0,
            typing: None,
            said: None,
            help: false,
        };
        page.second = !page.can_join();
        page
    }

    /// These in place of those there were, as when others have been chosen.
    /// Those that are still there keep their numbers.
    pub fn set(&mut self, files: Vec<Chosen>) {
        let numbered: Vec<PathBuf> = self
            .order
            .iter()
            .map(|i| self.files[*i].path.clone())
            .collect();
        self.files = files;
        let now = |path: &PathBuf| self.files.iter().position(|f| f.path == *path);
        self.order = numbered.iter().filter_map(now).collect();
        self.first_page();
    }

    fn first_page(&mut self) {
        self.second = !self.can_join();
        if self.second {
            self.order.clear();
            self.separate = false;
        }
        (self.at, self.typing) = (0, None);
        self.rename();
    }

    /// Where they are, in order.
    pub fn paths(&self) -> Vec<PathBuf> {
        self.files.iter().map(|f| f.path.clone()).collect()
    }

    pub fn say(&mut self, words: impl Into<String>, wrong: bool) {
        self.said = Some((words.into(), wrong));
    }

    /// Several, and all videos or all recordings: one of each isn't something
    /// to join.
    fn can_join(&self) -> bool {
        self.files.len() > 1 && [0, self.files.len()].contains(&self.films())
    }

    fn films(&self) -> usize {
        self.files.iter().filter(|f| f.video()).count()
    }

    /// Whether the second page is about them joined.
    fn joined(&self) -> bool {
        self.second && self.order.len() > 1
    }

    /// The ones that something's to be made of, in order.
    fn wanted(&self) -> Vec<usize> {
        match self.joined() {
            true => self.order.clone(),
            false => (0..self.files.len()).collect(),
        }
    }

    /// What's joined is called this: with a number, if something else that's
    /// been joined is called the same.
    pub fn called(&self) -> String {
        let keys: Vec<VideoKey> = self
            .order
            .iter()
            .map(|i| self.files[*i].key.clone())
            .collect();
        let this = VideoKey::joined(&keys);
        let taken = |name: &str| {
            let same = |(n, key): &&(String, VideoKey)| n == name && *key != this;
            self.before.iter().find(same).is_some()
        };
        if !taken(&self.name) {
            return self.name.clone();
        }
        let mut more = (2..).map(|n| format!("{} {n}", self.name));
        more.find(|name| !taken(name)).unwrap_or_default()
    }

    /// What there is to choose on the second page.
    fn wants(&self) -> Vec<Want> {
        let these = self.wanted();
        let mut wants = Vec::new();
        let heard = these.iter().filter(|i| self.files[**i].heard()).count();
        let heard_films = |i: &&usize| self.files[**i].heard() && self.files[**i].video();
        let heard_films = these.iter().filter(heard_films).count();
        if self.joined() && self.films() > 0 {
            wants.push(Want::Video);
            wants.extend((heard > 1).then_some(Want::Audio));
        } else if self.joined() {
            wants.push(Want::Audio);
        }
        wants.extend((heard > 0).then_some(Want::Words));
        if !self.joined() && heard_films > 0 {
            wants.push(Want::Audio);
        }
        if these.iter().any(|i| self.files[*i].away) {
            wants.push(Want::Copy);
        }
        wants
    }

    fn ticks(&self) -> Ticks {
        match (self.joined(), self.films()) {
            (false, _) => self.make.each,
            (true, 0) => self.make.audio,
            (true, _) => self.make.video,
        }
    }

    fn ticked(&self, want: Want) -> bool {
        let ticks = self.ticks();
        match want {
            Want::Video => ticks.video,
            Want::Audio => ticks.audio,
            Want::Words => ticks.words,
            Want::Copy => self.copy,
        }
    }

    fn tick(&mut self, want: Want) {
        let ticks = match (self.joined(), self.films()) {
            (false, _) => &mut self.make.each,
            (true, 0) => &mut self.make.audio,
            (true, _) => &mut self.make.video,
        };
        let one = match want {
            Want::Video => &mut ticks.video,
            Want::Audio => &mut ticks.audio,
            Want::Words => &mut ticks.words,
            Want::Copy => &mut self.copy,
        };
        *one = !*one;
    }

    /// What would be made of them.
    pub fn plan(&self) -> Plan {
        let these = self.wanted();
        let wants = self.wants();
        let some = |want: Want, f: &dyn Fn(&Chosen) -> bool| -> Vec<usize> {
            let yes = wants.contains(&want) && self.ticked(want);
            let these = these.iter().copied();
            these.filter(|i| yes && f(&self.files[*i])).collect()
        };
        let words = some(Want::Words, &|f| f.heard());
        let copied = some(Want::Copy, &|f| f.away);
        if !self.joined() {
            return Plan {
                words,
                words_each: true,
                audio: some(Want::Audio, &|f| f.heard() && f.video()),
                copied,
                ..Plan::default()
            };
        }
        let video_joined = some(Want::Video, &|f| f.video());
        // The words of all go with the video of all, if there's to be one, so
        // that they're at its times.
        let words_joined = match video_joined.is_empty() || words.is_empty() {
            true => words.clone(),
            false => video_joined.clone(),
        };
        Plan {
            words,
            words_each: false,
            words_joined,
            audio: Vec::new(),
            audio_joined: some(Want::Audio, &|f| f.heard()),
            video_joined,
            copied,
        }
    }

    /// The first of each of these, as the same film can be there twice.
    fn once(&self, which: &[usize]) -> Vec<usize> {
        let first = |i: &usize| {
            let same = |f: &Chosen| f.key == self.files[*i].key;
            which.iter().find(|j| same(&self.files[**j])) == Some(i)
        };
        which.iter().copied().filter(first).collect()
    }

    /// Which of those whose words are wanted haven't been listened to by this
    /// model.
    pub fn to_transcribe(&self, plan: &Plan) -> Vec<usize> {
        let mut new = self.once(&plan.words);
        new.retain(|i| {
            let done = &self.files[*i].done;
            !done.made.contains(&self.model) && !done.nothing.contains(&self.model)
        });
        new
    }

    /// Those whose transcripts by this model are there already.
    pub fn had(&self, plan: &Plan) -> Vec<usize> {
        let mut had = self.once(&plan.words);
        had.retain(|i| self.files[*i].done.made.contains(&self.model));
        had
    }

    pub fn seconds(&self, which: &[usize]) -> f64 {
        which
            .iter()
            .filter_map(|i| self.files[*i].facts.length)
            .sum()
    }

    fn alike(&self, which: &[usize], kind: Kind) -> bool {
        let facts: Vec<&Facts> = which.iter().map(|i| &self.files[*i].facts).collect();
        media::alike(&facts, kind)
    }

    pub fn ask(&mut self, terminal: &mut DefaultTerminal) -> Result<Asked> {
        let mut waiting: VecDeque<(Event, bool)> = VecDeque::new();
        loop {
            cleanup::draw(terminal, |f| self.draw(f))?;
            let Some((event, alone)) = waiting.pop_front() else {
                if event::poll(field::stays_for(self.typing.as_ref()))? {
                    let first = typing::read()?;
                    waiting.extend(typing::arrived_alone(first, &mut typing::right_behind));
                }
                continue;
            };
            if let Some(asked) = self.take(event, alone) {
                return Ok(asked);
            }
        }
    }

    /// `alone`: whether it came on its own, as a key that's pressed does.
    fn take(&mut self, event: Event, alone: bool) -> Option<Asked> {
        let k = match event {
            Event::Paste(words) => {
                if let Some(field) = &mut self.typing {
                    field.insert(words.trim());
                }
                return None;
            }
            Event::Key(k) if k.kind == KeyEventKind::Press => k,
            _ => return None,
        };
        if viewer::is_ctrl_c(&k) {
            return Some(Asked::Quit);
        }
        if self.typing.is_some() {
            self.type_in(&k);
            return None;
        }
        if self.help {
            self.help = false;
            return None;
        }
        let letter = matches!(k.code, KeyCode::Char(_));
        if letter && (!alone || typing::held(&k)) {
            return None;
        }
        self.said = None;
        match k.code {
            KeyCode::Char('?') => {
                self.help = true;
                None
            }
            _ if self.second => self.second_key(&k),
            _ => self.first_key(&k),
        }
    }

    fn type_in(&mut self, k: &KeyEvent) {
        let Some(field) = &mut self.typing else {
            return;
        };
        match (k.code, typing::typed(k)) {
            (KeyCode::Esc, _) => self.typing = None,
            (KeyCode::Enter, _) => {
                let name = field.text().trim().to_string();
                self.named = !name.is_empty();
                self.name = name.chars().take(LONGEST).collect();
                self.typing = None;
                self.rename();
            }
            (_, Some(c)) => {
                field.insert(&c.to_string());
            }
            _ => {
                field.key(k);
            }
        }
    }

    /// The page that asks whether to join them. The last row is to keep them
    /// separate.
    fn first_key(&mut self, k: &KeyEvent) -> Option<Asked> {
        let last = self.files.len();
        let file = (self.at < last).then_some(self.at);
        match (k.code, file) {
            (KeyCode::Esc, _) => return Some(Asked::Back),
            (KeyCode::Up, _) => self.at = self.at.saturating_sub(1),
            (KeyCode::Down, _) => self.at = (self.at + 1).min(last),
            (KeyCode::Home, _) => self.at = 0,
            (KeyCode::End, _) => self.at = last,
            (KeyCode::Char(' '), Some(i)) => {
                self.separate = false;
                match self.order.iter().position(|o| *o == i) {
                    Some(n) => {
                        self.order.remove(n);
                    }
                    None => self.order.push(i),
                }
            }
            (KeyCode::Char(' '), None) => self.keep_separate(),
            (KeyCode::Char('a' | 'A'), _) => {
                self.separate = false;
                match self.order.len() == last {
                    true => self.order.clear(),
                    false => {
                        let rest = (0..last).filter(|i| !self.order.contains(i));
                        self.order = self.order.iter().copied().chain(rest).collect();
                    }
                }
            }
            (KeyCode::Delete | KeyCode::Backspace, Some(i)) => {
                self.files.remove(i);
                self.order.retain(|o| *o != i);
                for o in &mut self.order {
                    *o -= usize::from(*o > i);
                }
                if self.can_join() {
                    self.at = self.at.min(self.files.len());
                } else {
                    self.first_page();
                }
                self.say("Off this list. The file isn't touched.", false);
            }
            (KeyCode::Enter, None) => {
                self.keep_separate();
                self.next();
            }
            (KeyCode::Enter, Some(_)) if self.separate || self.order.len() > 1 => self.next(),
            (KeyCode::Enter, Some(_)) => {
                let why = "Number at least two of them to join, or keep them separate.";
                self.say(why, true);
            }
            _ => {}
        }
        None
    }

    fn keep_separate(&mut self) {
        self.order.clear();
        self.separate = true;
    }

    fn next(&mut self) {
        (self.second, self.at) = (true, 0);
        self.rename();
    }

    /// The page that asks what's wanted from them.
    fn second_key(&mut self, k: &KeyEvent) -> Option<Asked> {
        let wants = self.wants();
        let last = wants.len().saturating_sub(1);
        match k.code {
            KeyCode::Esc if self.can_join() => {
                self.second = false;
                self.at = if self.separate { self.files.len() } else { 0 };
            }
            KeyCode::Esc => return Some(Asked::Back),
            KeyCode::Up => self.at = self.at.saturating_sub(1),
            KeyCode::Down => self.at = (self.at + 1).min(last),
            KeyCode::Home => self.at = 0,
            KeyCode::End => self.at = last,
            KeyCode::Char(' ') => {
                if let Some(want) = wants.get(self.at) {
                    self.tick(*want);
                }
            }
            KeyCode::Char('n' | 'N') if self.joined() => {
                let mut field = Field::new();
                field.insert(&self.name);
                self.typing = Some(field);
            }
            KeyCode::Char('m' | 'M') if wants.contains(&Want::Words) => {
                return Some(Asked::Model);
            }
            KeyCode::Enter if self.plan().is_empty() => {
                let why = match wants.is_empty() {
                    true => "There's no sound in it, so there's nothing to make.",
                    false => "Tick what you want first, with Space.",
                };
                self.say(why, true);
            }
            KeyCode::Enter => return Some(Asked::Make),
            _ => {}
        }
        None
    }

    /// The name that's suggested, unless there's one that was typed.
    fn rename(&mut self) {
        if !self.named {
            let which = match self.order.is_empty() {
                true => (0..self.files.len()).collect(),
                false => self.order.clone(),
            };
            self.name = name_for(&which.iter().map(|i| &self.files[*i]).collect::<Vec<_>>());
        }
    }

    /// One that isn't all there.
    fn cut_short(&self) -> Option<String> {
        let (file, says) = self
            .files
            .iter()
            .find_map(|f| Some((f, f.facts.cut_short?)))?;
        let ends = text::clock(file.facts.length.unwrap_or(0.0));
        Some(format!(
            "{} looks damaged: it ends at {ends}, not {}.",
            file.title,
            text::clock(says)
        ))
    }

    /// About how long it takes, or what it costs.
    fn wait(&self) -> Option<String> {
        let plan = self.plan();
        let new = self.seconds(&self.to_transcribe(&plan));
        let differ = !plan.video_joined.is_empty() && !self.alike(&plan.video_joined, Kind::Video);
        let mix = !plan.audio_joined.is_empty() && !self.alike(&plan.audio_joined, Kind::Audio);
        let mut secs = 0.0;
        if self.model == Model::Parakeet {
            secs += new / WORDS_A_SECOND;
        }
        if differ {
            secs += self.seconds(&plan.video_joined) / VIDEO_A_SECOND;
        }
        if mix {
            secs += self.seconds(&plan.audio_joined) / SOUND_A_SECOND;
        }
        let mut said = Vec::new();
        if secs >= 5.0 {
            let why = if differ { ", as the videos differ" } else { "" };
            said.push(format!("It takes about {} on {HERE}{why}.", about(secs)));
        }
        if self.model == Model::ElevenLabs && new > 0.0 {
            said.push("ElevenLabs costs money. It says how much before it's sent.".into());
        }
        (!said.is_empty()).then(|| said.join(" "))
    }

    /// What's under the first page: what would be joined, in order, and what's
    /// left out.
    fn order_said(&self) -> String {
        let title = |i: &usize| self.files[*i].title.clone();
        let left: Vec<usize> = (0..self.files.len())
            .filter(|i| !self.order.contains(i))
            .collect();
        match self.order.len() {
            _ if self.separate => "Next, choose what you want from each.".into(),
            0 => "Pick at least two to join.".into(),
            1 => format!(
                "{} is first. Pick at least one more.",
                title(&self.order[0])
            ),
            n => {
                let names: Vec<String> = match &self.order[..] {
                    [a, b, .., last] if n > 4 => {
                        vec![title(a), title(b), format!("{} more", n - 3), title(last)]
                    }
                    few => few.iter().map(title).collect(),
                };
                let mut said = names.join(", then ");
                said.push_str(&format!(
                    ". {} altogether.",
                    text::clock(self.seconds(&self.order))
                ));
                match &left[..] {
                    [] => {}
                    [one] => said.push_str(&format!(" {} is left out.", title(one))),
                    more => said.push_str(&format!(" {} are left out.", more.len())),
                }
                said
            }
        }
    }

    /// Whether anything goes in the folder that it says. What Transclip kept from
    /// a link has its words in History, and its audio with the rest from there.
    fn saves_there(&self, plan: &Plan) -> bool {
        let theirs = |all: &[usize]| all.iter().any(|i| self.files[*i].link.is_none());
        !plan.video_joined.is_empty()
            || !plan.audio_joined.is_empty()
            || theirs(&plan.audio)
            || (self.papers && (!plan.words_joined.is_empty() || theirs(&plan.words)))
    }

    /// What's under the second page, and in what colour.
    fn under(&self) -> Vec<(String, Style)> {
        let mut said = Vec::new();
        if let Some((words, wrong)) = &self.said {
            let colour = if *wrong { RED } else { green() };
            return vec![(words.clone(), Style::new().fg(colour))];
        }
        if let Some(damaged) = self.cut_short() {
            said.push((damaged, Style::new().fg(look::AMBER)));
        }
        if !self.second {
            said.push((self.order_said(), look::text()));
            return said;
        }
        let folder = &self.folder;
        let place = match self.joined() {
            false => format!("Saved in {folder} › From my files."),
            true => {
                let (name, called) = (&self.name, self.called());
                if *name != called {
                    let taken = format!("There's a {name} already, so this will be {called}.");
                    said.push((taken, look::text()));
                }
                format!("Saved in {folder} › Joined › {called}.")
            }
        };
        let plan = self.plan();
        if self.saves_there(&plan) {
            said.push((place, look::text()));
        } else if !plan.words.is_empty() {
            said.push(match self.history {
                true => ("Kept in History.".into(), look::text()),
                false => (
                    "History is off, so the words are only here until you leave them.".into(),
                    Style::new().fg(look::AMBER),
                ),
            });
        }
        let new = self.to_transcribe(&plan);
        let binned = |i: &&usize| self.files[**i].done.paid_in_bin;
        let binned = new.iter().filter(binned).count();
        if binned > 0 && self.model == Model::ElevenLabs {
            let words = match (binned, new.len()) {
                (1, 1) => "It has an ElevenLabs transcript in the bin.".to_string(),
                (1, _) => "One has an ElevenLabs transcript in the bin.".into(),
                (n, _) => format!("{n} have an ElevenLabs transcript in the bin."),
            };
            said.push((
                format!("{words} Putting it back is free."),
                Style::new().fg(look::AMBER),
            ));
        }
        // It isn't asked again, so there won't be a transcript of it.
        let silent = self.once(&plan.words).len();
        let silent = silent - self.to_transcribe(&plan).len() - self.had(&plan).len();
        if silent > 0 {
            let words = match (silent, plan.words.len()) {
                (1, 1) => "Nothing was said in it, last time.".to_string(),
                (n, _) => format!("Nothing was said in {n} of them, last time."),
            };
            said.push((words, Style::new().fg(MUTED)));
        }
        if let Some(wait) = self.wait() {
            said.push((wait, Style::new().fg(MUTED)));
        }
        said
    }

    fn hints(&self) -> (Vec<Hint<'static>>, Hint<'static>) {
        if self.typing.is_some() {
            return (vec![(ENTER, "Done")], ("Esc", "Back"));
        }
        let mut keys = match (self.second, self.at == self.files.len()) {
            (false, false) => vec![("Space", "Number it"), (ENTER, "Next")],
            (false, true) => vec![("Space", "Choose"), (ENTER, "Next")],
            (true, _) => vec![("Space", "Tick")],
        };
        if self.joined() {
            keys.push(("N", "Name"));
        }
        if self.second {
            keys.push((ENTER, "Start"));
        }
        keys.push(MORE);
        (keys, ("Esc", "Back"))
    }

    /// What every key here does, in plain words.
    fn what_keys_do(&self) -> Vec<look::Keys<'static>> {
        let anywhere = ("Anywhere", vec![("Esc", "Back")]);
        if !self.second {
            let page = vec![
                ("Space", "Give it the next number, or take its number away"),
                ("A", "Number them all, or none of them"),
                ("Del", "Take it off this list. The file isn't touched"),
                (ENTER, "Go on to what you want from them"),
            ];
            return vec![("On this page", page), anywhere];
        }
        let mut page = vec![("Space", "Tick it, or take the tick away")];
        if self.joined() {
            page.push(("N", "Change what it's called"));
        }
        if self.wants().contains(&Want::Words) {
            page.push(match self.model {
                Model::Parakeet => ("M", "Change what transcribes: it's Parakeet now"),
                Model::ElevenLabs => ("M", "Change what transcribes: it's ElevenLabs now"),
            });
        }
        page.push((ENTER, "Make what's ticked"));
        vec![("On this page", page), anywhere]
    }

    /// What the page is called, and what's said after that.
    fn heading(&self) -> (String, Option<String>) {
        let (n, films) = (self.files.len(), self.films());
        let one = match films {
            0 => "recording",
            f if f == n => "video",
            _ => "file",
        };
        let long = || Some(text::clock(self.seconds(&self.wanted())));
        match (self.second, self.joined()) {
            (false, _) => (format!("Your {n} {one}s"), None),
            (_, true) => (format!("From the joined {one}"), long()),
            _ if n > 1 => (format!("From each {one}"), Some("kept separate".into())),
            _ => (format!("From your {one}"), long()),
        }
    }

    fn draw(&self, f: &mut Frame) {
        let whole = capped(f.area());
        if self.help {
            return look::more(f, whole, &self.what_keys_do());
        }
        let area = look::above_keys(whole);
        let width = area.width.saturating_sub(4) as usize;
        let room = area.height.saturating_sub(2) as usize;
        let (mut lines, chosen) = match self.second {
            true => self.second_page(width),
            false => self.first_lines(width),
        };
        // On a short screen, from as far down as shows the row that's chosen.
        if lines.len() > room {
            let skip = (chosen + 2).saturating_sub(room);
            lines.drain(..skip.min(lines.len()));
            lines.truncate(room);
        }
        let (label, note) = self.heading();
        let step = match (self.can_join(), self.second) {
            (false, _) => "",
            (true, false) => "1 of 2",
            (true, true) => "2 of 2",
        };
        let frame = look::stepped(&label, note, step, area.width);
        let (keys, esc) = self.hints();
        let frame = look::edges(f, area, frame, &keys, esc);
        f.render_widget(Paragraph::new(lines).block(frame), area);
    }

    /// The page that asks whether to join them, and which line the row that's
    /// chosen is on.
    fn first_lines(&self, width: usize) -> (Vec<Line<'static>>, usize) {
        let muted = Style::new().fg(MUTED);
        let one = if self.films() > 0 {
            "video"
        } else {
            "recording"
        };
        let mut lines = vec![
            Line::default(),
            look::heading(format!("  Join them into one {one}")),
            Line::styled("  Number them in the order you want", muted),
            Line::default(),
        ];
        let mut chosen = 0;
        // As wide as the biggest number there can be, with a space each side.
        let number_w = self.files.len().to_string().len() + 2;
        let long_w = if width >= 30 { 9 } else { 0 };
        let name_w = width.saturating_sub(6 + number_w + long_w).max(4);
        for (i, file) in self.files.iter().enumerate() {
            let on = i == self.at;
            if on {
                chosen = lines.len();
            }
            let number = self.order.iter().position(|o| *o == i);
            let number = match number {
                Some(n) => {
                    let n = format!("{:^number_w$}", n + 1);
                    Span::styled(n, look::label_style())
                }
                None => {
                    let ring = format!("{:^number_w$}", "○");
                    Span::styled(ring, Style::new().fg(look::quiet()))
                }
            };
            let style = match (on, self.separate) {
                (false, true) => muted,
                _ => lit(on),
            };
            let name = look::cut(&file.title, name_w);
            let pad = name_w.saturating_sub(Span::raw(name.as_str()).width());
            let long = file.facts.length.map_or("—".into(), text::clock);
            let spans = vec![
                marker(on),
                Span::raw(" "),
                number,
                Span::raw(" "),
                file.strand().mark(),
                Span::raw(" "),
                Span::styled(name + &" ".repeat(pad), style),
                Span::styled(right(&long, long_w), if on { style } else { muted }),
            ];
            lines.push(look::banded(spans, on));
        }
        lines.extend([
            Line::default(),
            Line::styled("  or", Style::new().fg(look::faint())),
            Line::default(),
        ]);
        let on = self.at == self.files.len();
        if on {
            chosen = lines.len();
        }
        let ring = match self.separate {
            true => Span::styled("●", Style::new().fg(green())),
            false => Span::styled("○", Style::new().fg(look::quiet())),
        };
        let bold = look::text().add_modifier(Modifier::BOLD);
        let words = "Keep them separate";
        let pad = " ".repeat(width.saturating_sub(6 + words.len()));
        let spans = vec![
            marker(on),
            Span::raw("  "),
            ring,
            Span::raw("  "),
            Span::styled(words, if on { lit(true) } else { bold }),
            Span::raw(pad),
        ];
        lines.push(look::banded(spans, on));
        lines.push(Line::styled("      Something from each one", muted));
        lines.extend(self.said_under(width));
        (lines, chosen)
    }

    /// The page that asks what's wanted, and which line the row that's chosen
    /// is on.
    fn second_page(&self, width: usize) -> (Vec<Line<'static>>, usize) {
        let mut lines = vec![Line::default()];
        if self.joined() {
            let shown = || {
                let mut field = Field::new();
                field.insert(&self.name);
                field
            };
            let field = self.typing.clone().unwrap_or_else(shown);
            let look = Look {
                label: "",
                placeholder: "",
                key: None,
                glow: Default::default(),
                focus: self.typing.as_ref().map(|field| field.blink()),
                ..Look::default()
            };
            lines.push(look::heading("  Name"));
            lines.extend(field.lines(width, &look));
            lines.push(Line::default());
        } else if let [file] = &self.files[..] {
            // Which it is, as nothing else here says.
            let name = look::cut(&file.title, width.saturating_sub(4));
            lines.push(Line::from(vec![
                Span::raw("  "),
                file.strand().mark(),
                Span::raw(" "),
                Span::styled(name, look::text()),
            ]));
            lines.push(Line::default());
        }
        lines.push(look::heading("  What do you want?"));
        let mut chosen = lines.len();
        for (i, want) in self.wants().into_iter().enumerate() {
            let on = i == self.at && self.typing.is_none();
            if on {
                chosen = lines.len();
            }
            let (name, about) = self.about_want(want);
            let style = lit(on);
            let value = if on { style } else { Style::new().fg(MUTED) };
            let room = width.saturating_sub(5 + name.len() + 2);
            let about = match Span::raw(about.as_str()).width() <= room {
                true => about,
                false => String::new(),
            };
            let pad = room + 2 - Span::raw(about.as_str()).width();
            let spans = vec![
                marker(on),
                Span::raw(" "),
                look::tick(self.ticked(want)),
                Span::raw(" "),
                Span::styled(name, style),
                Span::raw(" ".repeat(pad)),
                Span::styled(about, value),
                Span::raw(" "),
            ];
            lines.push(look::banded(spans, on));
        }
        if self.wants().is_empty() {
            let none = Line::styled("  There's no sound in it.", Style::new().fg(MUTED));
            lines.push(none);
        }
        lines.extend(self.said_under(width));
        (lines, chosen)
    }

    /// What it's called, and what there will be if it's ticked.
    fn about_want(&self, want: Want) -> (&'static str, String) {
        let these = self.wanted();
        let all = match these.len() {
            2 => "both".to_string(),
            n => format!("all {n}"),
        };
        let heard: Vec<usize> = self.once(&these);
        let heard = heard.into_iter().filter(|i| self.files[*i].heard());
        match (want, self.joined()) {
            (Want::Video, _) => ("Video", format!("{} as one video", text::capital(&all))),
            (Want::Audio, true) if self.films() == 0 => {
                ("Audio", format!("{} as one recording", text::capital(&all)))
            }
            (Want::Audio, true) => ("Audio", format!("The sound of {all}")),
            (Want::Words, true) => ("Transcript", format!("The words of {all}")),
            (Want::Audio, false) => {
                let films = heard.filter(|i| self.files[*i].video()).count();
                let said = match films {
                    1 => "Its sound, as a file".to_string(),
                    n => format!("{n} sound files, one for each"),
                };
                ("Audio", said)
            }
            (Want::Words, false) => {
                let heard: Vec<usize> = heard.collect();
                let done = |i: &&usize| self.files[**i].done.made.contains(&self.model);
                let had = heard.iter().filter(done).count();
                let said = match (heard.len(), had) {
                    (1, 0) => String::new(),
                    (1, _) => "You have this already".into(),
                    (n, 0) => format!("{n} transcripts, one for each"),
                    (n, had) if n == had => format!("You have all {n} already"),
                    (n, had) => format!("{} new, and {had} you have", n - had),
                };
                ("Transcript", said)
            }
            (Want::Copy, _) => {
                let away = these.iter().filter(|i| self.files[**i].away).count();
                let said = match away {
                    1 => "It's on another drive".to_string(),
                    n => format!("{n} are on another drive"),
                };
                ("Copy to this one first", said)
            }
        }
    }

    /// A line, and what's said under it.
    fn said_under(&self, width: usize) -> Vec<Line<'static>> {
        let said = self.under();
        if said.is_empty() {
            return Vec::new();
        }
        let mut lines = vec![Line::default(), look::rule(width)];
        for (words, style) in said {
            for l in textwrap::wrap(&words, width.saturating_sub(4).max(1)) {
                lines.push(Line::styled(format!("  {l}"), style));
            }
        }
        lines
    }
}

/// The longest name for what's joined, in letters.
const LONGEST: usize = 120;

fn lit(on: bool) -> Style {
    match on {
        true => Style::new().fg(green()).add_modifier(Modifier::BOLD),
        false => look::text(),
    }
}

fn right(words: &str, width: usize) -> String {
    match width {
        0 => String::new(),
        width => format!("{words:>width$}"),
    }
}

/// "a minute and a half", "12 minutes".
pub fn about(secs: f64) -> String {
    match secs {
        ..50.0 => format!("{} seconds", ((secs / 5.0).round() * 5.0).max(5.0)),
        ..75.0 => "a minute".into(),
        ..105.0 => "a minute and a half".into(),
        ..3300.0 => format!("{} minutes", (secs / 60.0).round()),
        ..5400.0 => "an hour".into(),
        _ => format!("{} hours", (secs / 3600.0).round()),
    }
}

/// What to call them all: how their names start, if they start the same, or
/// else the first one's name. Without a number at its end.
fn name_for(files: &[&Chosen]) -> String {
    let Some(first) = files.first() else {
        return String::new();
    };
    let shared: String = files.iter().skip(1).fold(first.title.clone(), |so_far, f| {
        let same = so_far.chars().zip(f.title.chars());
        same.take_while(|(a, b)| a == b).map(|(a, _)| a).collect()
    });
    let tidy = |name: &str| {
        // "Interview (1)", but not "Mum (at home)".
        let numbered = name.strip_suffix(')').and_then(|n| {
            let (before, number) = n.rsplit_once('(')?;
            number.bytes().all(|b| b.is_ascii_digit()).then_some(before)
        });
        let name = numbered.unwrap_or(name);
        name.trim_end_matches(|c: char| {
            c.is_ascii_digit() || c.is_whitespace() || matches!(c, '-' | '_' | '.' | '(' | '#')
        })
        .to_string()
    };
    [tidy(&shared), tidy(&first.title), first.title.clone()]
        .into_iter()
        .find(|name| name.chars().count() > 2)
        .unwrap_or_else(|| first.title.clone())
}

/// Look at files, several at a time: what's known of each, or why it can't be
/// read. Each with what the library knows of it, if it's from there.
pub fn look_at(
    all: &[(PathBuf, Option<Item>)],
    done: &(dyn Fn(&VideoKey) -> Heard + Sync),
) -> Vec<Result<Chosen>> {
    let one = |path: &Path, item: Option<&Item>| -> Result<Chosen> {
        let facts = media::probe(path)?;
        if facts.picture.is_none() && facts.sound.is_none() {
            return Err(crate::plain("There's no video or audio in that file."));
        }
        let kept = item.map(|i| &i.media);
        let key = match kept {
            Some(m) => VideoKey::kept_as(&m.video_id),
            None => crate::saver::key_of(path)?,
        };
        let link = kept.and_then(|m| m.link.clone());
        Ok(Chosen {
            title: kept.map_or_else(|| crate::saver::title_of(path), |m| m.title.clone()),
            bytes: std::fs::metadata(path)?.len(),
            // What Transclip keeps is where it's kept, wherever that is.
            away: !kept.is_some_and(|m| m.kept) && crate::picker::on_another_drive(path),
            done: done(&key),
            path: path.to_path_buf(),
            whose: kept
                .and_then(|m| m.whose.clone())
                .filter(|_| link.is_some()),
            link,
            facts,
            key,
        })
    };
    let mut looked: Vec<Option<Result<Chosen>>> = all.iter().map(|_| None).collect();
    let share = all.len().div_ceil(8).max(1);
    std::thread::scope(|s| {
        for (all, looked) in all.chunks(share).zip(looked.chunks_mut(share)) {
            s.spawn(move || {
                for ((path, item), looked) in all.iter().zip(looked) {
                    *looked = Some(one(path, item.as_ref()));
                }
            });
        }
    });
    looked.into_iter().flatten().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn file(title: &str, video: bool, secs: f64) -> Chosen {
        Chosen {
            path: PathBuf::from(format!("/Films/{title}.mp4")),
            title: title.into(),
            key: VideoKey::file(title),
            facts: Facts::known(
                secs,
                video.then_some("1080p H.264"),
                Some("AAC stereo, 48 kHz"),
            ),
            bytes: 402_000_000,
            away: false,
            done: Heard::default(),
            link: None,
            whose: None,
        }
    }

    fn three() -> Files {
        let files = vec![
            file("Beach day 1", true, 842.0),
            file("Beach day 2", true, 1360.0),
            file("Walk home", false, 690.0),
        ];
        Files::new(files, Make::default(), Model::Parakeet)
    }

    fn press(page: &mut Files, code: KeyCode) -> Option<Asked> {
        page.take(Event::Key(code.into()), true)
    }

    fn screen(page: &Files, w: u16, h: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        terminal.draw(|f| page.draw(f)).unwrap();
        let buf = terminal.backend().buffer();
        let row = |y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>();
        (0..h).map(row).collect::<Vec<_>>().join("\n")
    }

    fn two() -> Files {
        let mut page = three();
        page.set(page.files[..2].to_vec());
        page
    }

    /// Three videos, so that they can be joined.
    fn films() -> Files {
        let files = vec![
            file("Beach day 1", true, 1360.0),
            file("Beach day 2", true, 842.0),
            file("Birthday speech", true, 510.0),
        ];
        Files::new(files, Make::default(), Model::Parakeet)
    }

    /// Down to a file, and Space on it.
    fn number(page: &mut Files, file: usize) {
        press(page, KeyCode::Home);
        for _ in 0..file {
            press(page, KeyCode::Down);
        }
        press(page, KeyCode::Char(' '));
    }

    fn has(page: &Files, words: &[&str]) {
        let shown = screen(page, 59, 32);
        for w in words {
            assert!(shown.contains(w), "{w}\n{shown}");
        }
    }

    #[test]
    fn it_starts_with_none_numbered_and_space_numbers_them_in_turn() {
        let mut page = films();
        has(
            &page,
            &[
                "Your 3 videos ",
                "1 of 2",
                "Join them into one video",
                "○  ▷ Beach day 1",
                "○  Keep them separate",
                "Pick at least two to join.",
                "Number it",
            ],
        );
        // Not with one, or none.
        assert_eq!(press(&mut page, KeyCode::Enter), None);
        has(&page, &["Number at least two of them"]);
        number(&mut page, 1);
        has(&page, &["Beach day 2 is first. Pick at least one more."]);
        number(&mut page, 0);
        number(&mut page, 2);
        has(
            &page,
            &[
                "2  ▷ Beach day 1",
                "1  ▷ Beach day 2",
                "3  ▷ Birthday speech",
                "Beach day 2, then Beach day 1, then Birthday",
                "speech. 45:12 altogether.",
            ],
        );
        // Again takes its number away, and the rest close up.
        number(&mut page, 1);
        has(
            &page,
            &[
                "1  ▷ Beach day 1",
                "○  ▷ Beach day 2",
                "2  ▷ Birthday speech",
                "Beach day 2 is left out.",
            ],
        );
        press(&mut page, KeyCode::Enter);
        assert!(page.second && page.joined());
        let plan = page.plan();
        assert_eq!((plan.video_joined, plan.words), (vec![0, 2], vec![0, 2]));
        assert!(!plan.words_each && plan.audio.is_empty());
    }

    #[test]
    fn keeping_them_separate_takes_the_numbers_away_and_a_number_undoes_it() {
        let mut page = films();
        press(&mut page, KeyCode::Char('a'));
        assert_eq!(page.order, [0, 1, 2]);
        press(&mut page, KeyCode::Char('A'));
        assert!(page.order.is_empty());
        press(&mut page, KeyCode::Char('a'));
        press(&mut page, KeyCode::End);
        press(&mut page, KeyCode::Char(' '));
        assert!(page.order.is_empty() && page.separate);
        has(
            &page,
            &["●  Keep them separate", "Next, choose what you want"],
        );
        number(&mut page, 0);
        assert!(!page.separate && page.order == [0]);
        // Return on it says so and goes on, in one.
        press(&mut page, KeyCode::End);
        press(&mut page, KeyCode::Enter);
        assert!(page.second && !page.joined());
        has(
            &page,
            &[
                "From each video  kept separate",
                "2 of 2",
                "✓ Transcript",
                "3 transcripts, one for each",
                "○ Audio",
                "3 sound files, one for each",
                "Saved in Transclip › From my files.",
            ],
        );
        let plan = page.plan();
        assert!(plan.words_each && plan.words == [0, 1, 2]);
        // Back to the first page as it was left.
        assert_eq!(press(&mut page, KeyCode::Esc), None);
        assert!(!page.second && page.separate && page.at == 3);
        assert_eq!(press(&mut page, KeyCode::Esc), Some(Asked::Back));
    }

    #[test]
    fn joined_videos_can_be_a_video_audio_and_words_under_a_name() {
        let mut page = films();
        press(&mut page, KeyCode::Char('a'));
        press(&mut page, KeyCode::Enter);
        has(
            &page,
            &[
                "From the joined video  45:12",
                "2 of 2",
                "Name",
                "What do you want?",
                "✓ Video",
                "All 3 as one video",
                "○ Audio",
                "The sound of all 3",
                "✓ Transcript",
                "The words of all 3",
                "Joined › Bea",
            ],
        );
        let plan = page.plan();
        assert_eq!(plan.words_joined, [0, 1, 2]);
        assert!(plan.audio_joined.is_empty());
        press(&mut page, KeyCode::Down);
        press(&mut page, KeyCode::Char(' '));
        assert_eq!(page.plan().audio_joined, [0, 1, 2]);
        assert_eq!(press(&mut page, KeyCode::Enter), Some(Asked::Make));
        // With nothing ticked there's nothing to start.
        page.make.video = Ticks::default();
        assert_eq!(press(&mut page, KeyCode::Enter), None);
        has(&page, &["Tick what you want first"]);
    }

    #[test]
    fn recordings_are_joined_into_one_recording() {
        let files = vec![file("Walk 1", false, 690.0), file("Walk 2", false, 555.0)];
        let mut page = Files::new(files, Make::default(), Model::Parakeet);
        has(
            &page,
            &["Your 2 recordings", "Join them into one recording"],
        );
        press(&mut page, KeyCode::Char('a'));
        press(&mut page, KeyCode::Enter);
        has(
            &page,
            &[
                "From the joined recording  20:45",
                "✓ Audio",
                "Both as one recording",
                "✓ Transcript",
                "The words of both",
            ],
        );
        assert!(!page.wants().contains(&Want::Video));
        assert_eq!(page.plan().audio_joined, [0, 1]);
        // Kept separate, they're what audio there'd be already.
        press(&mut page, KeyCode::Esc);
        press(&mut page, KeyCode::End);
        press(&mut page, KeyCode::Enter);
        assert_eq!(page.wants(), [Want::Words]);
    }

    /// A film and a recording are never joined, so it isn't asked.
    #[test]
    fn a_mix_is_always_kept_separate() {
        let mut page = three();
        assert!(page.second && !page.can_join());
        has(&page, &["From each file", "3 transcripts", "2 sound files"]);
        let shown = screen(&page, 59, 32);
        assert!(
            !shown.contains("Join") && !shown.contains("of 2 "),
            "{shown}"
        );
        assert_eq!(press(&mut page, KeyCode::Esc), Some(Asked::Back));
        // Nor is it asked of one.
        page.set(page.files[..1].to_vec());
        has(
            &page,
            &["From your video  14:02", "▷ Beach day 1", "Its sound"],
        );
        assert!(page.plan().just_words());
        press(&mut page, KeyCode::Down);
        press(&mut page, KeyCode::Char(' '));
        assert_eq!(page.plan().audio, [0]);
        // What was ticked for joined ones is as it was.
        assert_eq!(page.make.video, Make::default().video);
    }

    #[test]
    fn taking_one_off_the_list_leaves_the_rest_numbered() {
        let mut page = films();
        press(&mut page, KeyCode::Char('a'));
        press(&mut page, KeyCode::Home);
        press(&mut page, KeyCode::Delete);
        assert_eq!(page.order, [0, 1]);
        has(&page, &["Your 2 videos", "The file isn't touched."]);
        // With one left there's nothing to join.
        press(&mut page, KeyCode::Backspace);
        assert!(page.second && page.files.len() == 1);
        // Others chosen in their place: those that are still there keep theirs.
        let mut page = films();
        number(&mut page, 2);
        number(&mut page, 0);
        let mut files = page.files.clone();
        files.remove(1);
        files.insert(0, file("Another", true, 5.0));
        page.set(files);
        assert_eq!(page.order, [2, 1]);
    }

    #[test]
    fn what_is_joined_has_a_name_that_can_be_changed() {
        let mut page = films();
        press(&mut page, KeyCode::Char('n'));
        assert!(page.typing.is_none(), "nothing's to be joined yet");
        number(&mut page, 0);
        number(&mut page, 1);
        press(&mut page, KeyCode::Enter);
        assert_eq!(page.name, "Beach day");
        press(&mut page, KeyCode::Char('n'));
        for _ in 0..20 {
            press(&mut page, KeyCode::Backspace);
        }
        // Letters that are keys are only letters here.
        for c in "At sea? A m".chars() {
            press(&mut page, KeyCode::Char(c));
        }
        has(&page, &["At sea? A m", "Done"]);
        press(&mut page, KeyCode::Esc);
        assert_eq!(page.name, "Beach day");
        press(&mut page, KeyCode::Char('n'));
        page.take(Event::Paste(" out".into()), true);
        press(&mut page, KeyCode::Enter);
        has(&page, &["Joined › Beach dayout."]);
        // It stays, whatever's done to the list; and with nothing typed, it's
        // the one that's suggested again.
        press(&mut page, KeyCode::Esc);
        number(&mut page, 2);
        press(&mut page, KeyCode::Enter);
        assert_eq!(page.name, "Beach dayout");
        press(&mut page, KeyCode::Char('n'));
        for _ in 0..20 {
            press(&mut page, KeyCode::Backspace);
        }
        press(&mut page, KeyCode::Enter);
        assert!(!page.named && page.name == "Beach day");
        for (names, want) in [
            (&["Beach day 1", "Beach day 2"][..], "Beach day"),
            (&["IMG_0012", "IMG_0013"], "IMG"),
            (&["Interview (1)", "Walk"], "Interview"),
            (&["Mum (at home)", "Walk"], "Mum (at home)"),
            (&["12", "13"], "12"),
            (&["Only one 4"], "Only one"),
        ] {
            let files: Vec<Chosen> = names.iter().map(|n| file(n, true, 1.0)).collect();
            let files: Vec<&Chosen> = files.iter().collect();
            assert_eq!(name_for(&files), want, "{names:?}");
        }
    }

    #[test]
    fn a_name_that_is_taken_has_a_number_after_it() {
        let mut page = films();
        number(&mut page, 0);
        number(&mut page, 1);
        press(&mut page, KeyCode::Enter);
        let other = |n: &str| VideoKey::file(n);
        page.before = vec![
            ("Beach day".into(), other("x")),
            ("Beach day 2".into(), other("y")),
        ];
        assert_eq!(page.called(), "Beach day 3");
        has(&page, &["There's a Beach day already, so this will be"]);
        // The same files in the same order are the same one, made again.
        let this = VideoKey::joined(&[page.files[0].key.clone(), page.files[1].key.clone()]);
        page.before = vec![("Beach day".into(), this)];
        assert_eq!(page.called(), "Beach day");
    }

    /// Those that are there already aren't made again, or paid for again.
    #[test]
    fn a_transcript_that_is_there_is_not_made_again() {
        let mut page = three();
        page.files[0].done.made = vec![Model::Parakeet];
        page.files[1].done.made = vec![Model::ElevenLabs];
        assert_eq!(page.to_transcribe(&page.plan()), [1, 2]);
        has(&page, &["2 new, and 1 you have", "It takes about a minute"]);
        page.model = Model::ElevenLabs;
        assert_eq!(page.to_transcribe(&page.plan()), [0, 2]);
        has(&page, &["It says how much before"]);
        for f in &mut page.files {
            f.done.made = vec![Model::ElevenLabs];
        }
        has(&page, &["You have all 3 already"]);
        assert!(!screen(&page, 59, 30).contains("costs money"));
        // Nor for those of them all in one.
        let mut page = two();
        page.files[0].done.made = vec![Model::Parakeet];
        press(&mut page, KeyCode::Char('a'));
        press(&mut page, KeyCode::Enter);
        assert_eq!(page.to_transcribe(&page.plan()), [1]);
    }

    /// Under two names, it's still one film; and one with nothing said in it
    /// won't have by being asked again.
    #[test]
    fn nothing_is_listened_to_twice() {
        let mut page = three();
        page.files[2].key = page.files[0].key.clone();
        assert_eq!(page.to_transcribe(&page.plan()), [0, 1]);
        has(&page, &["2 transcripts, one for each"]);
        page.files[1].done.nothing = vec![Model::Parakeet];
        assert_eq!(page.to_transcribe(&page.plan()), [0]);
        has(&page, &["Nothing was said in 1 of them, last time."]);
        // Another model might hear more.
        page.model = Model::ElevenLabs;
        assert_eq!(page.to_transcribe(&page.plan()), [0, 1]);
        // All in one still has it in both its places.
        let mut page = films();
        page.files[2].key = page.files[0].key.clone();
        press(&mut page, KeyCode::Char('a'));
        press(&mut page, KeyCode::Enter);
        assert_eq!(page.plan().words_joined, [0, 1, 2]);
        assert_eq!(page.to_transcribe(&page.plan()), [0, 1]);
    }

    #[test]
    fn one_that_is_not_all_there_says_so() {
        for mut page in [three(), films()] {
            page.files[1].facts.length = Some(1360.0);
            page.files[1].facts.cut_short = Some(1500.0);
            has(
                &page,
                &["Beach day 2 looks damaged: it ends at 22:40", "25:00."],
            );
        }
    }

    #[test]
    fn a_file_with_no_sound_has_no_words_or_audio() {
        let mut page = films();
        page.files[1].facts.sound = None;
        press(&mut page, KeyCode::Char('a'));
        press(&mut page, KeyCode::Enter);
        page.make.video = Ticks::read("transcript audio video");
        let plan = page.plan();
        assert_eq!(plan.words, [0, 2]);
        assert_eq!(plan.audio_joined, [0, 2]);
        // They're at the times of the video, which has them all.
        assert_eq!(plan.words_joined, [0, 1, 2]);
        // With only one to hear, there's nothing to join the sound of.
        page.files[2].facts.sound = None;
        assert_eq!(page.wants(), [Want::Video, Want::Words]);
        page.files[0].facts.sound = None;
        assert_eq!(page.wants(), [Want::Video]);
        let make = Make::default();
        let mut page = Files::new(vec![page.files[1].clone()], make, Model::Parakeet);
        has(&page, &["There's no sound in it."]);
        assert!(page.plan().is_empty());
        assert_eq!(press(&mut page, KeyCode::Char('m')), None);
        assert_eq!(press(&mut page, KeyCode::Enter), None);
    }

    #[test]
    fn those_on_another_drive_can_be_copied_in() {
        let mut page = three();
        assert!(!page.wants().contains(&Want::Copy));
        page.files[1].away = true;
        press(&mut page, KeyCode::End);
        press(&mut page, KeyCode::Char(' '));
        assert_eq!(page.plan().copied, [1]);
        has(
            &page,
            &["✓ Copy to this one first", "It's on another drive"],
        );
        // Not for one that's left out.
        let mut page = films();
        page.files[2].away = true;
        number(&mut page, 0);
        number(&mut page, 1);
        press(&mut page, KeyCode::Enter);
        assert!(!page.wants().contains(&Want::Copy));
    }

    #[test]
    fn what_is_wanted_is_written_down_in_words() {
        for words in ["", "transcript", "audio video", "transcript audio video"] {
            assert_eq!(Ticks::read(words).words_for(), words);
        }
        assert_eq!(Ticks::read("everything"), Ticks::default());
    }

    #[test]
    fn it_fits_any_screen_with_the_row_chosen_in_sight() {
        for in_word in [false, true] {
            look::set_words(look::Words {
                in_word,
                ..look::words()
            });
            for (w, h) in [
                (59, 40),
                (59, 12),
                (40, 20),
                (30, 9),
                (12, 5),
                (4, 2),
                (150, 60),
            ] {
                let mut page = films();
                press(&mut page, KeyCode::Char('a'));
                for second in [false, true] {
                    let names: &[&str] = match second {
                        false => &["Beach", "Beach", "Birth", "Keep"],
                        true => &["Video", "Audio", "Trans"],
                    };
                    press(&mut page, KeyCode::Home);
                    for name in names {
                        let shown = screen(&page, w, h);
                        assert!(w < 30 || shown.contains(name), "{name} {w}x{h}\n{shown}");
                        assert!(w < 12 || h < 5 || shown.contains("Esc"), "{shown}");
                        press(&mut page, KeyCode::Down);
                    }
                    press(&mut page, KeyCode::Home);
                    press(&mut page, KeyCode::Enter);
                }
                press(&mut page, KeyCode::Char('?'));
                screen(&page, w, h);
            }
        }
    }

    #[test]
    fn how_long_it_takes_is_said_as_it_would_be() {
        for (secs, said) in [
            (3.0, "5 seconds"),
            (23.0, "25 seconds"),
            (60.0, "a minute"),
            (96.0, "a minute and a half"),
            (119.0, "2 minutes"),
            (1800.0, "30 minutes"),
            (3600.0, "an hour"),
            (9000.0, "3 hours"),
        ] {
            assert_eq!(about(secs), said);
        }
    }

    /// It never says that something's saved when nothing would be.
    #[test]
    fn where_it_goes_is_only_said_if_it_goes_there() {
        let mut page = Files::new(
            vec![file("Beach day", false, 690.0)],
            Make::default(),
            Model::Parakeet,
        );
        has(&page, &["Saved in Transclip › From my files."]);
        page.papers = false;
        assert!(!screen(&page, 59, 30).contains("Saved in"));
        has(&page, &["Kept in History."]);
        page.history = false;
        has(&page, &["History is off, so the words are only here"]);
        // One from a link has nothing saved with it, whatever Options says.
        (page.papers, page.history) = (true, true);
        page.files[0].link = Some("https://youtu.be/abc123XYZ_0".into());
        assert!(!screen(&page, 59, 30).contains("Saved in"));
        // Its audio, or a joined video, is.
        let mut page = films();
        page.papers = false;
        for n in 0..2 {
            number(&mut page, n);
        }
        press(&mut page, KeyCode::Enter);
        has(&page, &["Joined › "]);
    }

    #[test]
    fn one_that_was_paid_for_and_deleted_is_mentioned_before_paying_again() {
        let mut page = three();
        page.model = Model::ElevenLabs;
        page.files[1].done.paid_in_bin = true;
        has(&page, &["One has an ElevenLabs transcript in the bin."]);
        page.model = Model::Parakeet;
        assert!(!screen(&page, 59, 40).contains("in the bin"));
    }
}
