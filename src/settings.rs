//! What Options can change, and where it's kept: the same file as before,
//! one `key = value` a line, so a line this version doesn't know is kept.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use anyhow::Result;

use crate::dates::Day;
use crate::files::{Make, Ticks};
use crate::history::Keeping;
use crate::icons::{self, Icons};
use crate::library::Cleared;
use crate::look::{self, TextOn};
use crate::rain::{Dial, Dials, Rain};
use crate::saving::{How, LINES, Saving, Size};
use crate::scribe::{Model, Scribe};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub icons: Icons,
    /// A blank line between each video.
    pub spaced: bool,
    /// Beside the pin on the line over pinned videos.
    pub pin_label: String,
    /// How many can be pinned; 0 turns pinning off.
    pub pins_most: usize,
    /// How many videos Recent lists under the pinned ones; 0 fills the screen.
    pub shown: usize,
    /// What to get of a link: changed on the front screen.
    pub get: Get,
    pub accent: Accent,
    pub clock24: bool,
    pub copy: bool,
    /// Timestamps in copied text: 0 none, 1 each paragraph, 2 each sentence.
    pub stamps: u8,
    /// Also save a text file: 0 no, 1 Downloads, 2 Desktop, 3 Documents.
    pub save_to: u8,
    /// Always transcribe on this computer, rather than captions first.
    pub here: bool,
    /// How long what's deleted stays in the bin.
    pub keeping: Keeping,
    /// Which audio and videos to keep.
    pub saving: Saving,
    /// What transcribes, when there's nothing published.
    pub model: Model,
    /// What to ask ElevenLabs for.
    pub scribe: Scribe,
    /// Delete transcripts older than this many days, pinned ones aside; 0
    /// never.
    pub tidy: u32,
    /// How History is sorted: an index into `browse::SORTS`.
    pub sort: u8,
    /// The last "What's new" seen.
    pub seen: String,
    /// Up to where the list of a person's own files has been cleared.
    pub cleared: Option<Cleared>,
    /// Whether to remember the podcasts that are used. None: it hasn't been
    /// asked, so no.
    pub remember: Option<bool>,
    /// Show a link that's been copied in the empty box, ready to start. It
    /// means looking at the clipboard every so often, so off until it's asked for.
    pub auto_fill: bool,
    /// How that looks.
    pub copied: Copied,
    /// The Paste button starts the link too, in one press.
    pub one_press: bool,
    /// For text that isn't highlighted. None: the colours it has anyway.
    pub text_colour: Option<u32>,
    /// The ones that have been used, to choose from.
    pub saved: Vec<u32>,
    /// Which text that's for.
    pub text_on: TextOn,
    pub text_bold: bool,
    /// Keys are lit in their words, under the page.
    pub keys_in_word: bool,
    /// What was made of a person's own files last, to start with next time.
    pub make: Make,
    /// The folder they were last chosen from.
    pub files_from: Option<PathBuf>,
    /// As Transclip is left.
    pub rain: Rain,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            icons: Icons::default(),
            spaced: true,
            pin_label: String::new(),
            pins_most: 5,
            shown: 0,
            get: Get::Words,
            accent: Accent::Green,
            clock24: true,
            copy: true,
            stamps: 0,
            save_to: 0,
            here: false,
            keeping: Keeping::default(),
            saving: Saving::default(),
            model: Model::default(),
            scribe: Scribe::default(),
            tidy: 0,
            sort: 0,
            seen: String::new(),
            cleared: None,
            remember: None,
            auto_fill: false,
            copied: Copied::Button,
            one_press: false,
            text_colour: None,
            saved: Vec::new(),
            text_on: TextOn::Grey,
            text_bold: false,
            keys_in_word: true,
            make: Make::default(),
            files_from: None,
            rain: Rain::default(),
        }
    }
}

/// What to get of a link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Get {
    Words,
    Audio,
    /// The words, and the audio kept as well.
    Both,
}

impl Get {
    pub const ALL: [Get; 3] = [Get::Words, Get::Audio, Get::Both];

    /// What it's called, and on a narrow screen.
    pub fn names(self) -> [&'static str; 2] {
        match self {
            Get::Words => ["Transcript", "Words"],
            Get::Audio => ["Audio only", "Audio"],
            Get::Both => ["Both", "Both"],
        }
    }

    fn word(self) -> &'static str {
        match self {
            Get::Words => "transcript",
            Get::Audio => "audio",
            Get::Both => "both",
        }
    }

    pub fn next(self, forward: bool) -> Get {
        along(&Get::ALL, self, forward)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Accent {
    Green,
    Blue,
    Amber,
    Pink,
}

impl Accent {
    const ALL: [Accent; 4] = [Accent::Green, Accent::Blue, Accent::Amber, Accent::Pink];

    pub fn rgb(self) -> u32 {
        match self {
            Accent::Green => 0x50C878,
            Accent::Blue => 0x4F9DFF,
            Accent::Amber => 0xFFB800,
            Accent::Pink => 0xF472B6,
        }
    }

    fn word(self) -> &'static str {
        match self {
            Accent::Green => "green",
            Accent::Blue => "blue",
            Accent::Amber => "amber",
            Accent::Pink => "pink",
        }
    }
}

/// How the empty box shows that there's a copied link to paste.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Copied {
    /// Its key becomes a Paste button, which pulses.
    Button,
    /// The key pulses.
    Pulse,
    /// The box's edge does.
    Edge,
    /// A light runs along words that say so.
    Sweep,
    /// The Paste button flashes twice, then stays lit.
    Flashes,
    /// The link itself is shown.
    Link,
}

impl Copied {
    pub const ALL: [Copied; 6] = [
        Copied::Button,
        Copied::Pulse,
        Copied::Edge,
        Copied::Sweep,
        Copied::Flashes,
        Copied::Link,
    ];

    fn name(self) -> &'static str {
        match self {
            Copied::Button => "Paste button",
            Copied::Pulse => "Soft pulse",
            Copied::Edge => "Breathing box",
            Copied::Sweep => "Sweep of light",
            Copied::Flashes => "Two flashes",
            Copied::Link => "Show the link",
        }
    }

    /// As it's kept: its name, in small letters with dashes.
    fn word(self) -> String {
        self.name().to_lowercase().replace(' ', "-")
    }
}

/// A row of Options.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    Accent,
    TextColour,
    TextOn,
    TextBold,
    Icons,
    SpaceBetween,
    Shown,
    PinsMost,
    PinLabel,
    Keys,
    Time,
    Rain,
    RainSpeed,
    CaptionsFirst,
    Model,
    Service,
    Podcasts,
    Copy,
    Stamps,
    SaveTo,
    PaperText,
    PaperSubtitles,
    PaperOriginal,
    AutoFill,
    CopiedLook,
    OnePress,
    KeepHistory,
    RememberPodcasts,
    KeepVideo,
    AskAbove,
    Quality,
    Bin,
    Tidy,
    Folder,
    DeleteAll,
    OlderCopies,
    SpeechModel,
    Restore,
}

/// Some rows, under a heading, or none.
pub type Part = (&'static str, &'static [Item]);

/// A page of Options.
pub struct Group {
    pub name: &'static str,
    /// What's on it, for the page before.
    pub about: &'static str,
    pub parts: &'static [Part],
}

/// They all are, as they're listed.
pub const GROUPS: [Group; 6] = [
    Group {
        name: "Look",
        about: "Colours, icons, keys and the front page",
        parts: &[
            (
                "COLOURS",
                &[Item::Accent, Item::TextColour, Item::TextOn, Item::TextBold],
            ),
            (
                "FRONT PAGE",
                &[
                    Item::Icons,
                    Item::SpaceBetween,
                    Item::Shown,
                    Item::PinsMost,
                    Item::PinLabel,
                ],
            ),
            ("KEYS AND TIME", &[Item::Keys, Item::Time]),
            ("AS YOU LEAVE", &[Item::Rain, Item::RainSpeed]),
        ],
    },
    Group {
        name: "Transcribing",
        about: "Parakeet or ElevenLabs, and podcasts",
        parts: &[
            ("WORDS", &[Item::CaptionsFirst, Item::Model, Item::Service]),
            ("PODCASTS", &[Item::Podcasts]),
        ],
    },
    Group {
        name: "When it's done",
        about: "Copying, timestamps and text files",
        parts: &[
            ("COPYING", &[Item::Copy, Item::Stamps]),
            ("FROM LINKS", &[Item::SaveTo]),
            (
                "FILES TO SAVE FOR YOUR OWN VIDEOS AND AUDIO",
                &[Item::PaperText, Item::PaperSubtitles, Item::PaperOriginal],
            ),
        ],
    },
    Group {
        name: "Copied links",
        about: "Spotting a link you've copied",
        parts: &[("", &[Item::AutoFill, Item::CopiedLook, Item::OnePress])],
    },
    Group {
        name: "What's kept",
        about: "History, videos, the bin and where files go",
        parts: &[
            ("", &[Item::KeepHistory, Item::RememberPodcasts]),
            (
                "FROM LINKS",
                &[Item::KeepVideo, Item::AskAbove, Item::Quality],
            ),
            ("CLEANING UP", &[Item::Bin, Item::Tidy]),
            ("WHERE", &[Item::Folder]),
        ],
    },
    Group {
        name: "Start again",
        about: "Delete things, or put settings back",
        parts: &[
            (
                "DELETE",
                &[Item::DeleteAll, Item::OlderCopies, Item::SpeechModel],
            ),
            ("SETTINGS", &[Item::Restore]),
        ],
    },
];

impl Item {
    /// Whether it's something this computer can do.
    pub fn is_here(self) -> bool {
        match self {
            // It doesn't rain on Windows (see `leaving`), and nobody's asked
            // there for a podcast's transcript yet (see `web`).
            Item::Rain | Item::RainSpeed | Item::Podcasts | Item::RememberPodcasts => {
                !cfg!(windows)
            }
            // Where there's a clipboard to look at.
            Item::AutoFill | Item::CopiedLook | Item::OnePress => {
                crate::clipboard::CAN_READ || cfg!(all(test, not(windows)))
            }
            _ => true,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Item::Accent => "Accent colour",
            Item::TextColour => "Text colour",
            Item::TextOn => "Use that colour for",
            Item::TextBold => "Make that text bold",
            Item::Icons => "Icons",
            Item::SpaceBetween => "Space between them",
            Item::Shown => "How many are listed",
            Item::PinsMost => "Pinned at most",
            Item::PinLabel => "Name over pinned ones",
            Item::Keys => "Key hints",
            Item::Time => "Time",
            Item::Rain => "Rain on exit",
            Item::RainSpeed => "Rain speed",
            Item::CaptionsFirst => "Use captions first",
            Item::Model => "If there are no captions, use",
            Item::Service => "ElevenLabs settings",
            Item::Podcasts => "Podcast sources",
            Item::Copy => "Copy the words when done",
            Item::Stamps => "Timestamps in what's copied",
            Item::SaveTo => "Also save a text file",
            Item::PaperText => "Text",
            Item::PaperSubtitles => "Subtitles",
            Item::PaperOriginal => "Full original (ElevenLabs)",
            Item::AutoFill => "Auto-fill copied links",
            Item::CopiedLook => "How it shows",
            Item::OnePress => "Start in one press",
            Item::KeepHistory => "Keep a history",
            Item::RememberPodcasts => "Remember podcasts I've used",
            Item::KeepVideo => "Keep the video too",
            Item::AskAbove => "Ask first if it's bigger than",
            Item::Quality => "Best picture",
            Item::Bin => "Empty the bin after",
            Item::Tidy => "Delete old transcripts after",
            Item::Folder => "Save files in",
            Item::DeleteAll => "Delete all history",
            Item::OlderCopies => "Delete older copies",
            Item::SpeechModel => "Delete the speech model",
            Item::Restore => "Restore default settings",
        }
    }
}

/// A colour as it's written: "#8FD6BD".
pub fn code(colour: u32) -> String {
    format!("#{colour:06X}")
}

/// The colour in a code that's been typed or pasted: six figures or three,
/// with the # or without.
pub fn read_code(typed: &str) -> Option<u32> {
    let figures = typed.trim().trim_start_matches('#');
    if !figures.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let whole = match figures.len() {
        6 => figures.to_string(),
        3 => figures.chars().flat_map(|c| [c, c]).collect(),
        _ => return None,
    };
    u32::from_str_radix(&whole, 16).ok()
}

fn on(b: bool) -> String {
    if b { "On" } else { "Off" }.to_string()
}

/// One along from `now` in `all`, round to the other end.
fn along<T: Copy + PartialEq>(all: &[T], now: T, forward: bool) -> T {
    let at = all.iter().position(|x| *x == now).unwrap_or(0);
    let n = all.len();
    all[if forward {
        (at + 1) % n
    } else {
        (at + n - 1) % n
    }]
}

/// "30 days", "1 year, 6 months", "Until 31 Jan 2027" or "For ever".
fn kept_for(keeping: &Keeping) -> String {
    if let Some(day) = keeping.until {
        return format!("Until {}", day.full());
    }
    let parts: Vec<String> = [
        (keeping.years, "year"),
        (keeping.months, "month"),
        (keeping.days, "day"),
    ]
    .into_iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, one)| format!("{n} {one}{}", if n == 1 { "" } else { "s" }))
    .collect();
    match parts.is_empty() {
        true => "For ever".into(),
        false => parts.join(", "),
    }
}

/// The same, read. What can't be made sense of is for ever, so nothing goes
/// sooner than was meant.
fn read_keeping(words: &str) -> Keeping {
    let none = Keeping {
        days: 0,
        ..Keeping::default()
    };
    if words == "for ever" {
        return none;
    }
    if let Some(day) = words.strip_prefix("until ") {
        return Day::typed(day).map_or(none, |day| Keeping {
            until: Some(day),
            ..Keeping::default()
        });
    }
    let mut keeping = none;
    for part in words.split(", ") {
        let Some((Ok(n), unit)) = part.split_once(' ').map(|(n, u)| (n.parse::<u32>(), u)) else {
            return none;
        };
        match unit.trim_end_matches('s') {
            "day" => keeping.days = n.min(36_500),
            "month" => keeping.months = n.min(1200),
            "year" => keeping.years = n.min(100),
            _ => return none,
        }
    }
    keeping
}

impl Settings {
    /// What a row says it's set to.
    pub fn value(&self, item: Item) -> String {
        match item {
            Item::SpaceBetween => on(self.spaced),
            Item::PinLabel => self.pin_label.clone(),
            Item::PinsMost if self.pins_most == 0 => "Off".into(),
            Item::PinsMost => self.pins_most.to_string(),
            Item::Shown if self.shown == 0 => "Fill the screen".into(),
            Item::Shown => self.shown.to_string(),
            Item::Icons => match self.icons {
                Icons::Off => "Off",
                Icons::Small => "Small",
                Icons::Spaced => "Spaced",
                Icons::Badges => "Badges",
            }
            .into(),
            Item::Accent => {
                let w = self.accent.word();
                w[..1].to_uppercase() + &w[1..]
            }
            Item::TextColour => self.text_colour.map_or("Default".into(), code),
            Item::TextOn => match self.text_on {
                TextOn::Keys => "Words by the keys",
                TextOn::Grey => "All the grey text",
                TextOn::All => "All the text",
            }
            .into(),
            Item::TextBold => on(self.text_bold),
            Item::Keys => match self.keys_in_word {
                true => "In the word",
                false => "Beside the word",
            }
            .into(),
            Item::Time => if self.clock24 { "24-hour" } else { "12-hour" }.into(),
            Item::Rain if !self.rain.on => "Off".into(),
            Item::Rain => format!("On · {}", self.rain.name().unwrap_or("Not saved")),
            Item::RainSpeed => self.rain.dials().says(Dial::Speed),
            Item::Copy => on(self.copy),
            Item::Stamps => ["Off", "Paragraphs", "Sentences"][self.stamps.min(2) as usize].into(),
            Item::SaveTo => {
                ["Off", "Downloads", "Desktop", "Documents"][self.save_to.min(3) as usize].into()
            }
            Item::CaptionsFirst => on(!self.here),
            Item::PaperText => on(self.saving.papers.text),
            Item::PaperSubtitles => on(self.saving.papers.subtitles),
            Item::PaperOriginal => on(self.saving.papers.original),
            Item::KeepVideo => match self.saving.video {
                How::Always => "Always",
                How::Ask => "Ask me",
                How::Never => "Never",
            }
            .into(),
            Item::AskAbove => self
                .saving
                .above
                .as_ref()
                .map_or("Never ask".into(), Size::shown),
            Item::Quality => match self.saving.lines {
                None => "The best there is".into(),
                Some(2160) => "4K".into(),
                Some(n) => format!("{n}p"),
            },
            Item::Folder => self
                .saving
                .folder()
                .map_or(String::new(), |f| crate::save::display(&f)),
            Item::RememberPodcasts => on(self.remember == Some(true)),
            Item::AutoFill => on(self.auto_fill),
            Item::CopiedLook => self.copied.name().into(),
            Item::OnePress => match self.copied {
                Copied::Button => on(self.one_press),
                Copied::Link => "Always".into(),
                _ => "Paste button only".into(),
            },
            Item::Bin => match kept_for(&self.keeping).as_str() {
                "For ever" => "Never".into(),
                kept => kept.to_string(),
            },
            Item::Tidy => match self.tidy {
                0 => "Never".into(),
                30 => "30 days".into(),
                90 => "3 months".into(),
                365 => "1 year".into(),
                days => format!("{days} days"),
            },
            Item::Model => self.model.usable().name().into(),
            Item::Service => match crate::scribe::has_key() {
                true => self.scribe.version(),
                false => "Not set up",
            }
            .into(),
            Item::Podcasts
            | Item::KeepHistory
            | Item::DeleteAll
            | Item::OlderCopies
            | Item::SpeechModel
            | Item::Restore => String::new(),
        }
    }

    /// Change a row's setting one way or the other.
    pub fn step(&mut self, item: Item, forward: bool) {
        match item {
            Item::SpaceBetween => self.spaced = !self.spaced,
            Item::PinLabel | Item::Restore => {}
            Item::PinsMost => {
                self.pins_most = along(&(0..=10).collect::<Vec<_>>(), self.pins_most, forward)
            }
            Item::Shown => {
                let all: Vec<usize> = [0].into_iter().chain(3..=30).collect();
                self.shown = along(&all, self.shown, forward);
            }
            Item::Icons => self.icons = along(&Icons::ALL, self.icons, forward),
            Item::Accent => self.accent = along(&Accent::ALL, self.accent, forward),
            Item::TextColour => {
                let all: Vec<_> = [None]
                    .into_iter()
                    .chain(self.saved.iter().copied().map(Some))
                    .collect();
                self.text_colour = along(&all, self.text_colour, forward);
            }
            Item::TextOn => {
                let all = [TextOn::Keys, TextOn::Grey, TextOn::All];
                self.text_on = along(&all, self.text_on, forward);
            }
            Item::TextBold => self.text_bold = !self.text_bold,
            Item::Keys => self.keys_in_word = !self.keys_in_word,
            Item::Time => self.clock24 = !self.clock24,
            Item::Rain => self.rain.on = !self.rain.on,
            Item::RainSpeed => self.rain.turn(Dial::Speed, forward),
            Item::Copy => self.copy = !self.copy,
            Item::Stamps => self.stamps = along(&[0, 1, 2], self.stamps, forward),
            Item::SaveTo => self.save_to = along(&[0, 1, 2, 3], self.save_to, forward),
            Item::CaptionsFirst => self.here = !self.here,
            Item::PaperText => self.saving.papers.text = !self.saving.papers.text,
            Item::PaperSubtitles => {
                self.saving.papers.subtitles = !self.saving.papers.subtitles;
            }
            Item::PaperOriginal => self.saving.papers.original = !self.saving.papers.original,
            Item::KeepVideo => {
                let all = [How::Never, How::Ask, How::Always];
                self.saving.video = along(&all, self.saving.video, forward);
            }
            // Off and on again, without having to type it.
            Item::AskAbove => {
                self.saving.above = match self.saving.above {
                    Some(_) => None,
                    None => Saving::default().above,
                }
            }
            Item::Quality => self.saving.lines = along(&LINES, self.saving.lines, forward),
            Item::RememberPodcasts => self.remember = Some(self.remember != Some(true)),
            Item::AutoFill => self.auto_fill = !self.auto_fill,
            Item::CopiedLook => self.copied = along(&Copied::ALL, self.copied, forward),
            Item::OnePress if self.copied == Copied::Button => self.one_press = !self.one_press,
            Item::OnePress => {}
            Item::Tidy => self.tidy = along(&[0, 30, 90, 365], self.tidy, forward),
            Item::Podcasts
            | Item::Model
            | Item::Service
            | Item::KeepHistory
            | Item::Bin
            | Item::Folder
            | Item::DeleteAll
            | Item::OlderCopies
            | Item::SpeechModel => {}
        }
    }

    /// Put a row back as it starts.
    pub fn reset(&mut self, item: Item) {
        let d = Settings::default();
        match item {
            Item::SpaceBetween => self.spaced = d.spaced,
            Item::PinLabel => self.pin_label = d.pin_label,
            Item::PinsMost => self.pins_most = d.pins_most,
            Item::Shown => self.shown = d.shown,
            Item::Icons => self.icons = d.icons,
            Item::Accent => self.accent = d.accent,
            Item::TextColour => self.text_colour = d.text_colour,
            Item::TextOn => self.text_on = d.text_on,
            Item::TextBold => self.text_bold = d.text_bold,
            Item::Keys => self.keys_in_word = d.keys_in_word,
            Item::Time => self.clock24 = d.clock24,
            Item::Rain => self.rain.restore(),
            Item::RainSpeed => self.rain.reset(Dial::Speed),
            Item::Copy => self.copy = d.copy,
            Item::Stamps => self.stamps = d.stamps,
            Item::SaveTo => self.save_to = d.save_to,
            Item::CaptionsFirst => self.here = d.here,
            Item::Bin => self.keeping = d.keeping,
            Item::PaperText => self.saving.papers.text = d.saving.papers.text,
            Item::PaperSubtitles => self.saving.papers.subtitles = d.saving.papers.subtitles,
            Item::PaperOriginal => self.saving.papers.original = d.saving.papers.original,
            Item::KeepVideo => self.saving.video = d.saving.video,
            Item::AskAbove => self.saving.above = d.saving.above,
            Item::Quality => self.saving.lines = d.saving.lines,
            Item::Folder => self.saving.folder = d.saving.folder,
            Item::Model => self.model = d.model,
            Item::Service => self.scribe = d.scribe,
            Item::Tidy => self.tidy = d.tidy,
            Item::RememberPodcasts => self.remember = d.remember,
            Item::AutoFill => self.auto_fill = d.auto_fill,
            Item::CopiedLook => self.copied = d.copied,
            Item::OnePress => self.one_press = d.one_press,
            Item::Podcasts
            | Item::KeepHistory
            | Item::DeleteAll
            | Item::OlderCopies
            | Item::SpeechModel => {}
            // What's been seen or cleared, and how History's sorted, aren't
            // settings.
            // Nor is what's kept, which has its own way to be deleted, or the
            // colours that have been saved, the rain's profiles, or the words
            // typed for ElevenLabs. Nor how long the bin keeps things, or some
            // of what's in it could go.
            Item::Restore => {
                self.rain.restore();
                *self = Settings {
                    scribe: Scribe {
                        words: std::mem::take(&mut self.scribe.words),
                        ..d.scribe
                    },
                    sort: self.sort,
                    seen: self.seen.clone(),
                    cleared: self.cleared.take(),
                    get: self.get,
                    remember: self.remember,
                    keeping: self.keeping,
                    saved: std::mem::take(&mut self.saved),
                    rain: self.rain.clone(),
                    ..d
                }
            }
        }
    }

    /// Whether a row does anything, as the rest are set: one that doesn't isn't
    /// shown.
    pub fn uses(&self, item: Item) -> bool {
        item.is_here()
            && match item {
                Item::PinLabel => self.pins_most > 0,
                Item::RainSpeed => self.rain.on,
                Item::CopiedLook => self.auto_fill,
                Item::OnePress => self.auto_fill && self.copied == Copied::Button,
                Item::Quality => self.saving.video != How::Never,
                _ => true,
            }
    }

    /// Whether Return on the empty box pastes a copied link and starts it too.
    pub fn starts_in_one(&self) -> bool {
        self.auto_fill && self.one_press && self.copied == Copied::Button
    }

    /// The colours, time and copying, for every screen from now on.
    pub fn apply(&self) {
        self.apply_look();
        COPY.store(self.copy, Ordering::Relaxed);
        STAMPS.store(self.stamps, Ordering::Relaxed);
        HERE.store(self.here, Ordering::Relaxed);
        let dials = self.rain.on.then(|| self.rain.dials());
        *RAIN.lock().unwrap_or_else(PoisonError::into_inner) = dials;
    }

    /// How text that isn't highlighted looks, and keys.
    pub fn words(&self) -> look::Words {
        look::Words {
            colour: self.text_colour,
            on: self.text_on,
            bold: self.text_bold,
            in_word: self.keys_in_word,
        }
    }

    /// Use `colour`, and save it if it's new and there are fewer than `most`.
    /// Says whether it was new.
    pub fn save_colour(&mut self, colour: u32, most: usize) -> bool {
        let new = !self.saved.contains(&colour);
        if new && self.saved.len() >= most {
            return false;
        }
        if new {
            self.saved.push(colour);
        }
        self.text_colour = Some(colour);
        new
    }

    /// Just the colours and the clock: how it looks, and nothing it does.
    pub fn apply_look(&self) {
        look::set_accent(self.accent.rgb());
        look::set_words(self.words());
        look::set_logos(self.icons.logos());
        crate::dates::set_12_hour(!self.clock24);
    }

    /// Keep whether to remember podcasts, and nothing else that's changed.
    pub fn keep_remember(on: bool) -> Result<()> {
        let mut kept = Settings::kept();
        kept.remember = Some(on);
        kept.keep()
    }

    /// The same, of what to get of a link.
    pub fn keep_get(get: Get) -> Result<()> {
        let mut kept = Settings::kept();
        kept.get = get;
        kept.keep()
    }

    /// The same, of up to where My files has been cleared.
    pub fn keep_cleared(cleared: Option<Cleared>) -> Result<()> {
        let mut kept = Settings::kept();
        kept.cleared = cleared;
        kept.keep()
    }

    /// Keep just some of these, over what's kept by now: the rest may have been
    /// changed since these were read. These are as they're kept, after.
    pub fn keep_some(&mut self, some: impl FnOnce(&Settings, &mut Settings)) -> Result<()> {
        let mut now = Settings::kept();
        some(self, &mut now);
        *self = now;
        self.keep()
    }

    /// What transcribes, and what ElevenLabs is asked for.
    pub fn keep_model(&mut self) -> Result<()> {
        self.keep_some(|these, now| {
            now.model = these.model;
            now.scribe = these.scribe.clone();
        })
    }

    /// The settings kept on this computer, or the defaults.
    pub fn kept() -> Settings {
        icons::path().map_or_else(Settings::default, |p| Settings::read(&p))
    }

    pub fn read(path: &Path) -> Settings {
        let mut s = Settings::default();
        let kept = match std::fs::read_to_string(path) {
            Ok(kept) => kept,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return s,
            // It's there, but what it says isn't known, so nothing is wiped.
            Err(_) => {
                s.keeping = read_keeping("");
                return s;
            }
        };
        s.rain = Rain::read(&kept);
        for line in kept.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            let yes = value == "on" || value == "show";
            match key.trim() {
                "icons" => s.icons = Icons::from_word(value).unwrap_or(s.icons),
                "space_between" => s.spaced = yes,
                "pinned_label" => s.pin_label = value.chars().take(20).collect(),
                "pinned_most" => s.pins_most = value.parse::<usize>().unwrap_or(5).min(10),
                "videos_shown" => {
                    s.shown = value
                        .parse::<usize>()
                        .map_or(0, |n| if n == 0 { 0 } else { n.clamp(3, 30) })
                }
                "get" => {
                    let get = Get::ALL.into_iter().find(|g| g.word() == value);
                    s.get = get.unwrap_or(Get::Words);
                }
                "accent" => {
                    s.accent = Accent::ALL
                        .into_iter()
                        .find(|a| a.word() == value)
                        .unwrap_or(Accent::Green)
                }
                "time" => s.clock24 = value != "12",
                "copy_when_done" => s.copy = yes,
                "timestamps" => {
                    s.stamps = ["off", "paragraphs", "sentences"]
                        .iter()
                        .position(|w| *w == value)
                        .unwrap_or(0) as u8
                }
                "save_to" => {
                    s.save_to = ["off", "downloads", "desktop", "documents"]
                        .iter()
                        .position(|w| *w == value)
                        .unwrap_or(0) as u8
                }
                "words_from" => s.here = value == "here",
                "bin" => s.keeping = read_keeping(value),
                key if s.saving.read(key, value) => {}
                key if s.scribe.read(key, value) => {}
                "transcribe_with" => {
                    s.model = match value {
                        "elevenlabs" => Model::ElevenLabs,
                        _ => Model::Parakeet,
                    }
                }
                // One written in by hand goes to the next longer choice
                // Options has, or stays as it is if it's longer than them
                // all, so nothing goes sooner than it said.
                "tidy_days" => {
                    s.tidy = match value.parse::<u32>().unwrap_or(0) {
                        0 => 0,
                        1..=30 => 30,
                        31..=90 => 90,
                        91..=365 => 365,
                        longer => longer,
                    }
                }
                "history_sort" => s.sort = value.parse().unwrap_or(0),
                "seen" => s.seen = value.to_string(),
                "my_files_cleared" => s.cleared = Cleared::read(value),
                "text_colour" => s.text_colour = read_code(value),
                "text_colours" => {
                    for colour in value.split_whitespace().filter_map(read_code) {
                        if !s.saved.contains(&colour) {
                            s.saved.push(colour);
                        }
                    }
                }
                "text_colour_for" => {
                    s.text_on = match value {
                        "keys" => TextOn::Keys,
                        "all" => TextOn::All,
                        _ => TextOn::Grey,
                    }
                }
                "bold_text" => s.text_bold = value == "on",
                "key_hints" => s.keys_in_word = value != "beside",
                "auto_fill" => s.auto_fill = value == "on",
                "auto_fill_look" => {
                    s.copied = Copied::ALL
                        .into_iter()
                        .find(|look| look.word() == value)
                        .unwrap_or(Copied::Button)
                }
                "auto_fill_starts" => s.one_press = value == "on",
                "make_from_each" => s.make.each = Ticks::read(value),
                "make_joined_video" => s.make.video = Ticks::read(value),
                "make_joined_audio" => s.make.audio = Ticks::read(value),
                "files_from" => {
                    let path = PathBuf::from(value);
                    s.files_from = path.is_absolute().then_some(path);
                }
                "remember_podcasts" => {
                    s.remember = match value {
                        "on" => Some(true),
                        "off" => Some(false),
                        _ => None,
                    }
                }
                _ => {}
            }
        }
        // One written in by hand is there to go back to as well.
        if let Some(colour) = s.text_colour
            && !s.saved.contains(&colour)
        {
            s.saved.push(colour);
        }
        s
    }

    /// Keep them in `path`, with any other lines there. Written whole beside
    /// it and then moved into place, so it's never half written.
    pub fn write(&self, path: &Path) -> Result<()> {
        let mine = |s: &str| {
            [
                "icons",
                "space_between",
                "pinned_label",
                "pinned_most",
                "videos_shown",
                "get",
                // From when the front screen had totals at the bottom.
                "overview_space",
                "overview",
                // From when it could be light.
                "colours",
                "accent",
                "time",
                "copy_when_done",
                "timestamps",
                "save_to",
                "words_from",
                // From before there was a bin.
                "undo",
                "bin",
                "transcribe_with",
                "tidy_days",
                "history_sort",
                "seen",
                "my_files_cleared",
                "remember_podcasts",
                "auto_fill",
                "auto_fill_look",
                "auto_fill_starts",
                "text_colour",
                "text_colours",
                "text_colour_for",
                "bold_text",
                "key_hints",
                "make_from_each",
                "make_joined_video",
                "make_joined_audio",
                "files_from",
            ]
            .contains(&s)
                || Rain::KEYS.contains(&s)
        };
        let saving = |key: &str, value: &str| {
            let (key, value) = (key.trim(), value.trim());
            Saving::default().read(key, value) || Scribe::default().read(key, value)
        };
        // A file that's there but can't be read isn't replaced: what else is
        // in it would be lost.
        let there = match std::fs::read_to_string(path) {
            Ok(there) => there,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e.into()),
        };
        let mut lines: Vec<String> = there
            .lines()
            .filter(|l| {
                l.split_once('=')
                    .is_none_or(|(key, value)| !mine(key.trim()) && !saving(key, value))
            })
            .map(str::to_string)
            .collect();
        lines.extend(self.saving.lines_to_keep());
        lines.extend(self.scribe.lines_to_keep());
        lines.extend([
            format!("make_from_each = {}", self.make.each.words_for()),
            format!("make_joined_video = {}", self.make.video.words_for()),
            format!("make_joined_audio = {}", self.make.audio.words_for()),
        ]);
        // One that a line can't hold is left out.
        let from = self.files_from.as_ref().and_then(|f| f.to_str());
        let from = from.filter(|f| f.trim() == *f && !f.contains(['\n', '\r']));
        lines.push(format!("files_from = {}", from.unwrap_or_default()));
        lines.push(format!(
            "transcribe_with = {}",
            self.model.name().to_lowercase()
        ));
        let onoff = |b: bool| if b { "on" } else { "off" };
        lines.extend([
            format!("icons = {}", self.icons.word()),
            format!("space_between = {}", onoff(self.spaced)),
            format!("pinned_label = {}", self.pin_label),
            format!("pinned_most = {}", self.pins_most),
            format!("videos_shown = {}", self.shown),
            format!("get = {}", self.get.word()),
            format!("accent = {}", self.accent.word()),
            format!("time = {}", if self.clock24 { "24" } else { "12" }),
            format!("copy_when_done = {}", onoff(self.copy)),
            format!(
                "timestamps = {}",
                ["off", "paragraphs", "sentences"][self.stamps.min(2) as usize]
            ),
            format!(
                "save_to = {}",
                ["off", "downloads", "desktop", "documents"][self.save_to.min(3) as usize]
            ),
            format!("words_from = {}", if self.here { "here" } else { "auto" }),
            format!("bin = {}", kept_for(&self.keeping).to_lowercase()),
            format!("tidy_days = {}", self.tidy),
            format!("history_sort = {}", self.sort),
            format!("seen = {}", self.seen),
            format!(
                "my_files_cleared = {}",
                self.cleared
                    .as_ref()
                    .map(Cleared::written)
                    .unwrap_or_default()
            ),
            format!("remember_podcasts = {}", self.remember.map_or("ask", onoff)),
            format!("auto_fill = {}", onoff(self.auto_fill)),
            format!("auto_fill_look = {}", self.copied.word()),
            format!("auto_fill_starts = {}", onoff(self.one_press)),
            format!(
                "text_colour = {}",
                self.text_colour.map_or("default".into(), code)
            ),
            format!(
                "text_colours = {}",
                self.saved
                    .iter()
                    .map(|c| code(*c))
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
            format!(
                "text_colour_for = {}",
                match self.text_on {
                    TextOn::Keys => "keys",
                    TextOn::Grey => "grey",
                    TextOn::All => "all",
                }
            ),
            format!("bold_text = {}", onoff(self.text_bold)),
            format!(
                "key_hints = {}",
                if self.keys_in_word {
                    "in-the-word"
                } else {
                    "beside"
                }
            ),
        ]);
        lines.extend(self.rain.lines());
        let dir = path.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(dir)?;
        let mut new = tempfile::NamedTempFile::new_in(dir)?;
        std::io::Write::write_all(&mut new, (lines.join("\n") + "\n").as_bytes())?;
        new.persist(path)?;
        Ok(())
    }
}

static COPY: AtomicBool = AtomicBool::new(true);

/// Whether a new transcript is copied as soon as it's ready.
pub fn copy_when_done() -> bool {
    COPY.load(Ordering::Relaxed)
}

static STAMPS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static HERE: AtomicBool = AtomicBool::new(false);
static RAIN: Mutex<Option<Dials>> = Mutex::new(None);

/// How it's to rain as Transclip is left, if it is to.
pub fn rain() -> Option<Dials> {
    RAIN.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

/// Timestamps in copied text: 0 none, 1 each paragraph, 2 each sentence.
pub fn stamps() -> u8 {
    STAMPS.load(Ordering::Relaxed)
}

/// Whether to transcribe on this computer, whatever captions there are.
pub fn transcribe_here() -> bool {
    HERE.load(Ordering::Relaxed)
}

impl Settings {
    /// Where to save a text file of each new transcript, if anywhere.
    pub fn save_folder(&self) -> Option<std::path::PathBuf> {
        match self.save_to {
            1 => dirs::download_dir(),
            2 => dirs::desktop_dir(),
            3 => dirs::document_dir(),
            _ => None,
        }
    }

    /// Save these in the options file.
    pub fn keep(&self) -> Result<()> {
        match icons::path() {
            Some(path) => self.write(&path),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every setting changed from how it starts.
    fn changed() -> Settings {
        let mut rain = Rain::default();
        rain.turn(crate::rain::Dial::Fall, true);
        rain.save("Mine").unwrap();
        rain.on = false;
        Settings {
            icons: Icons::Badges,
            spaced: false,
            pin_label: "Watch later".into(),
            pins_most: 8,
            shown: 12,
            get: Get::Both,
            accent: Accent::Pink,
            clock24: false,
            copy: false,
            stamps: 2,
            save_to: 3,
            here: true,
            saving: {
                let mut saving = Saving::default();
                saving.read("save_youtube", "always ask");
                saving.read("save_ask_above", "1.5 GB");
                saving.read("save_video", "best");
                saving.read("save_folder", "/Volumes/Films/Transclip");
                saving
            },
            keeping: Keeping {
                days: 5,
                months: 6,
                years: 1,
                until: None,
            },
            model: Model::ElevenLabs,
            scribe: Scribe {
                v2: true,
                tidy: false,
                words: vec!["Llanelli".into()],
                ..Scribe::default()
            },
            tidy: 90,
            sort: 7,
            seen: "layout-1".into(),
            cleared: Cleared::read("12 2026-12-31T23:14:05Z"),
            remember: Some(true),
            auto_fill: true,
            copied: Copied::Sweep,
            one_press: true,
            text_colour: Some(0x8FD6BD),
            saved: vec![0x8FD6BD, 0xF4A261],
            text_on: TextOn::All,
            text_bold: true,
            keys_in_word: true,
            make: Make {
                each: Ticks::read("audio"),
                video: Ticks::read("video"),
                audio: Ticks::read("transcript"),
            },
            files_from: Some(std::env::temp_dir().join("Films, 2026 = all")),
            rain,
        }
    }

    /// It's a record of what someone listens to, so nothing but a yes is one.
    #[test]
    fn a_colour_code_is_read_however_it_is_typed() {
        for typed in ["#8FD6BD", "8fd6bd", "  #8fd6BD\n"] {
            assert_eq!(read_code(typed), Some(0x8FD6BD), "{typed:?}");
        }
        assert_eq!(read_code("#fa0"), Some(0xFFAA00));
        for no in [
            "", "#", "#12", "#12345", "#1234567", "#GGGGGG", "red", "é8fd6b",
        ] {
            assert_eq!(read_code(no), None, "{no:?}");
        }
        assert_eq!(code(0x00000A), "#00000A");
    }

    #[test]
    fn the_arrows_go_through_the_colours_that_have_been_saved() {
        let mut s = Settings::default();
        s.step(Item::TextColour, true);
        assert_eq!(s.value(Item::TextColour), "Default");
        assert!(s.save_colour(0x8FD6BD, 9) && s.save_colour(0xF4A261, 9));
        // One that's there already is only used.
        assert!(!s.save_colour(0x8FD6BD, 9));
        assert_eq!((s.saved.len(), s.text_colour), (2, Some(0x8FD6BD)));
        let mut seen = Vec::new();
        for _ in 0..3 {
            s.step(Item::TextColour, true);
            seen.push(s.value(Item::TextColour));
        }
        assert_eq!(seen, ["#F4A261", "Default", "#8FD6BD"]);
        s.reset(Item::TextColour);
        assert_eq!((s.text_colour, s.saved.len()), (None, 2));
        // One written in by hand is there to go back to.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("options");
        std::fs::write(&path, "text_colour = #abc\ntext_colours = #111111 nope\n").unwrap();
        let read = Settings::read(&path);
        assert_eq!(read.text_colour, Some(0xAABBCC));
        assert_eq!(read.saved, [0x111111, 0xAABBCC]);
    }

    #[test]
    fn how_a_copied_link_shows_is_kept_and_starts_off_as_the_paste_button() {
        let start = Settings::default();
        assert!(!start.auto_fill && !start.one_press);
        assert_eq!(start.value(Item::CopiedLook), "Paste button");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("options");
        for copied in Copied::ALL {
            let mut settings = Settings {
                copied,
                ..Settings::default()
            };
            settings.write(&path).unwrap();
            assert_eq!(Settings::read(&path).copied, copied);
            // One press is the Paste button's alone.
            settings.step(Item::OnePress, true);
            assert_eq!(settings.one_press, copied == Copied::Button);
        }
        std::fs::write(&path, "auto_fill_look = fireworks\n").unwrap();
        assert_eq!(Settings::read(&path).copied, Copied::Button);
    }

    #[test]
    fn whether_to_remember_podcasts_is_unknown_until_it_is_said() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("options");
        for (line, is) in [
            ("", None),
            ("remember_podcasts = ask", None),
            ("remember_podcasts = maybe", None),
            ("remember_podcasts = on", Some(true)),
            ("remember_podcasts = off", Some(false)),
        ] {
            std::fs::write(&path, line).unwrap();
            let mut settings = Settings::read(&path);
            assert_eq!(settings.remember, is, "{line}");
            settings.write(&path).unwrap();
            assert_eq!(Settings::read(&path).remember, is, "{line}");
            // It's not put back with the settings, as Keep history isn't.
            settings.reset(Item::Restore);
            assert_eq!(settings.remember, is, "{line}");
        }
    }

    #[test]
    fn what_is_written_is_read_back_and_other_lines_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("options");
        std::fs::write(&path, "# mine\nsomething_newer = yes\nicons = off\n").unwrap();
        changed().write(&path).unwrap();
        assert_eq!(Settings::read(&path), changed());
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.starts_with("# mine\nsomething_newer = yes\n"),
            "{text}"
        );
        assert_eq!(text.matches("icons =").count(), 1, "{text}");

        // Written again, nothing doubles up.
        let as_it_starts = Settings {
            rain: changed().rain,
            ..Settings::default()
        };
        as_it_starts.write(&path).unwrap();
        assert_eq!(Settings::read(&path), as_it_starts);
        let again = std::fs::read_to_string(&path).unwrap();
        assert_eq!(again.lines().count(), text.lines().count(), "{again}");
    }

    #[test]
    fn a_missing_or_odd_file_gives_what_makes_sense() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("options");
        assert_eq!(Settings::read(&path), Settings::default());
        std::fs::write(
            &path,
            "pinned_most = 99\nvideos_shown = 1\nget = everything\nbin = soon\n\
             accent = purple\npinned_label = a label much longer than twenty\n\
             no equals sign\n",
        )
        .unwrap();
        let s = Settings::read(&path);
        assert_eq!(s.pins_most, 10);
        assert_eq!(s.shown, 3);
        assert_eq!(s.get, Get::Words);
        // For ever, as that isn't a time.
        assert_eq!(s.value(Item::Bin), "Never");
        assert_eq!(s.accent, Accent::Green);
        assert_eq!(s.pin_label.chars().count(), 20);
    }

    /// Tidying up by hand-written days goes to the next longer choice there
    /// is, so nothing goes sooner than it said.
    #[test]
    fn tidying_up_is_one_of_the_choices() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("options");
        for (days, kept) in [
            (0, 0),
            (7, 30),
            (30, 30),
            (45, 90),
            (90, 90),
            (200, 365),
            (730, 730),
        ] {
            std::fs::write(&path, format!("tidy_days = {days}\n")).unwrap();
            assert_eq!(Settings::read(&path).tidy, kept, "{days}");
        }
        let mut s = Settings::read(&path);
        assert_eq!(s.value(Item::Tidy), "730 days");
        // Written back as it was.
        s.write(&path).unwrap();
        assert_eq!(Settings::read(&path).tidy, 730);
        // Changed in Options, it's one of the choices.
        s.step(Item::Tidy, false);
        assert_eq!(s.value(Item::Tidy), "1 year");
    }

    /// One that's there but can't be read isn't replaced, so nothing else
    /// in it is lost.
    #[test]
    fn a_file_that_cannot_be_read_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("options");
        std::fs::write(&path, b"mine = \xff\xfe\n").unwrap();
        assert_eq!(Settings::read(&path).value(Item::Bin), "Never");
        assert!(Settings::default().write(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"mine = \xff\xfe\n");
    }

    /// Each row steps round its choices both ways, and r puts it back.
    #[test]
    fn every_row_steps_round_and_resets() {
        for item in all() {
            let mut s = Settings::default();
            let start = s.value(item);
            s.step(item, true);
            s.step(item, false);
            assert_eq!(s.value(item), start, "{item:?}");
            s.step(item, true);
            s.reset(item);
            assert_eq!(s.value(item), start, "{item:?}");
        }
        let mut s = Settings::default();
        // The bin's has a page of its own.
        s.step(Item::Bin, false);
        assert_eq!(s.value(Item::Bin), "30 days");
        s.step(Item::Shown, true);
        assert_eq!(s.value(Item::Shown), "3");
        s.step(Item::Tidy, false);
        assert_eq!(s.value(Item::Tidy), "1 year");
    }

    #[test]
    fn how_long_the_bin_keeps_things_is_kept_as_it_reads() {
        let keeping = |days, months, years| Keeping {
            days,
            months,
            years,
            until: None,
        };
        let until = Keeping {
            until: Day::typed("31/01/2027"),
            ..Keeping::default()
        };
        for (keeping, words) in [
            (keeping(30, 0, 0), "30 days"),
            (keeping(1, 6, 1), "1 year, 6 months, 1 day"),
            (keeping(0, 0, 0), "For ever"),
            (until, "Until 31 Jan 2027"),
        ] {
            assert_eq!(kept_for(&keeping), words);
            assert_eq!(read_keeping(&words.to_lowercase()), keeping);
        }
        for odd in ["", "soon", "-3 days", "4 weeks", "until then", "days 3"] {
            assert_eq!(read_keeping(odd), keeping(0, 0, 0), "{odd}");
        }
    }

    /// Restoring the defaults leaves how History is sorted and what's been
    /// seen, which aren't settings.
    #[test]
    fn restore_keeps_the_sort_and_whats_new() {
        let mut s = changed();
        let keeping = s.keeping;
        s.reset(Item::Restore);
        // Or some of what's in it could go.
        assert_eq!(s.keeping, keeping);
        assert_ne!(keeping, Keeping::default());
        s.keeping = Keeping::default();
        // The rain's as it starts, and its profiles are still there.
        assert!(s.rain.on && s.rain.has("Mine"));
        assert_eq!(s.rain.dials(), Dials::default());
        s.rain = Rain::default();
        assert_eq!(
            s,
            Settings {
                sort: 7,
                get: Get::Both,
                seen: "layout-1".into(),
                cleared: Cleared::read("12 2026-12-31T23:14:05Z"),
                remember: Some(true),
                saved: vec![0x8FD6BD, 0xF4A261],
                scribe: Scribe {
                    words: vec!["Llanelli".into()],
                    ..Scribe::default()
                },
                ..Settings::default()
            }
        );
    }

    fn all() -> Vec<Item> {
        let parts = GROUPS.iter().flat_map(|g| g.parts);
        parts.flat_map(|(_, items)| *items).copied().collect()
    }

    #[test]
    fn every_row_is_on_one_page_and_only_there() {
        let all = all();
        for item in &all {
            let times = all.iter().filter(|i| *i == item).count();
            assert_eq!(times, 1, "{item:?}");
        }
        // The last there is, so that a new one can't be forgotten.
        assert_eq!(all.len(), Item::Restore as usize + 1);
    }

    /// One that does nothing isn't shown.
    #[test]
    fn a_row_that_would_do_nothing_is_not_there() {
        let mut s = Settings::default();
        assert!(!s.uses(Item::Quality) && s.uses(Item::AskAbove));
        s.saving.video = How::Ask;
        assert!(s.uses(Item::Quality));
        assert!(s.uses(Item::PinLabel));
        s.pins_most = 0;
        assert!(!s.uses(Item::PinLabel));
        if !cfg!(windows) {
            assert!(!s.uses(Item::CopiedLook) && !s.uses(Item::OnePress));
            s.auto_fill = true;
            assert!(s.uses(Item::CopiedLook) && s.uses(Item::OnePress));
            s.copied = Copied::Link;
            assert!(!s.uses(Item::OnePress));
            assert!(s.uses(Item::RainSpeed));
            s.rain.on = false;
            assert!(!s.uses(Item::RainSpeed));
        }
    }
}
