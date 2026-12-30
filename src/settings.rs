//! What Options can change, and where it's kept: the same file as before,
//! one `key = value` a line, so a line this version doesn't know is kept.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use anyhow::Result;

use crate::icons::{self, Icons};
use crate::look;
use crate::rain::{Dial, Dials, Rain};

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
    /// Blank lines at least between the list and Overview.
    pub gap: usize,
    pub overview: bool,
    /// 0 asks the terminal, 1 dark, 2 light.
    pub colours: u8,
    pub accent: Accent,
    pub clock24: bool,
    pub copy: bool,
    /// Timestamps in copied text: 0 none, 1 each paragraph, 2 each sentence.
    pub stamps: u8,
    /// Also save a text file: 0 no, 1 Downloads, 2 Desktop, 3 Documents.
    pub save_to: u8,
    /// Always transcribe on this computer, rather than captions first.
    pub here: bool,
    /// Seconds to undo a delete in History in; 0 for none.
    pub undo: u8,
    /// Delete transcripts older than this many days, pinned ones aside; 0
    /// never.
    pub tidy: u32,
    /// How History is sorted: an index into `browse::SORTS`.
    pub sort: u8,
    /// The last "What's new" seen.
    pub seen: String,
    /// Whether to remember the podcasts that are used. None: it hasn't been
    /// asked, so no.
    pub remember: Option<bool>,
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
            gap: 4,
            overview: true,
            colours: 0,
            accent: Accent::Green,
            clock24: true,
            copy: true,
            stamps: 0,
            save_to: 0,
            here: false,
            undo: 10,
            tidy: 0,
            sort: 0,
            seen: String::new(),
            remember: None,
            rain: Rain::default(),
        }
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

/// A row of Options.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    SpaceBetween,
    PinLabel,
    PinsMost,
    Shown,
    Gap,
    Overview,
    Icons,
    Colours,
    Accent,
    Time,
    Rain,
    RainSpeed,
    Copy,
    Stamps,
    SaveTo,
    Here,
    Podcasts,
    KeepHistory,
    RememberPodcasts,
    Undo,
    DeleteAll,
    Tidy,
    OlderCopies,
    SpeechModel,
    Restore,
}

impl Item {
    pub const ALL: [Item; if cfg!(windows) { 21 } else { 25 }] = [
        Item::SpaceBetween,
        Item::PinLabel,
        Item::PinsMost,
        Item::Shown,
        Item::Gap,
        Item::Overview,
        Item::Icons,
        Item::Colours,
        Item::Accent,
        Item::Time,
        // It doesn't rain on Windows (see `leaving`).
        #[cfg(not(windows))]
        Item::Rain,
        #[cfg(not(windows))]
        Item::RainSpeed,
        Item::Copy,
        Item::Stamps,
        Item::SaveTo,
        Item::Here,
        // On Windows nobody's asked for a podcast's transcript yet (see `web`).
        #[cfg(not(windows))]
        Item::Podcasts,
        Item::KeepHistory,
        #[cfg(not(windows))]
        Item::RememberPodcasts,
        Item::Undo,
        Item::DeleteAll,
        Item::Tidy,
        Item::OlderCopies,
        Item::SpeechModel,
        Item::Restore,
    ];

    pub fn section(self) -> Option<&'static str> {
        match self {
            Item::SpaceBetween
            | Item::PinLabel
            | Item::PinsMost
            | Item::Shown
            | Item::Gap
            | Item::Overview => Some("Front screen"),
            Item::Icons
            | Item::Colours
            | Item::Accent
            | Item::Time
            | Item::Rain
            | Item::RainSpeed => Some("Look"),
            Item::Copy | Item::Stamps | Item::SaveTo | Item::Here | Item::Podcasts => {
                Some("Transcripts")
            }
            Item::KeepHistory
            | Item::RememberPodcasts
            | Item::Undo
            | Item::DeleteAll
            | Item::Tidy
            | Item::OlderCopies
            | Item::SpeechModel => Some("Your data"),
            Item::Restore => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Item::SpaceBetween => "Space between videos",
            Item::PinLabel => "Pinned label",
            Item::PinsMost => "Pinned at most",
            Item::Shown => "Videos shown",
            Item::Gap => "Space above Overview",
            Item::Overview => "Overview",
            Item::Icons => "Site icons",
            Item::Colours => "Colours",
            Item::Accent => "Accent colour",
            Item::Time => "Time",
            Item::Rain => "Rain on exit",
            Item::RainSpeed => "Rain speed",
            Item::Copy => "Copy when done",
            Item::Stamps => "Timestamps",
            Item::SaveTo => "Also save a text file",
            Item::Here => "Get the words from",
            Item::Podcasts => "Podcast sources",
            Item::KeepHistory => "Keep history",
            Item::RememberPodcasts => "Remember podcasts",
            Item::Undo => "Undo time",
            Item::DeleteAll => "Delete all history",
            Item::Tidy => "Tidy up after",
            Item::OlderCopies => "Delete older copies",
            Item::SpeechModel => "Speech model",
            Item::Restore => "Restore default settings",
        }
    }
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

impl Settings {
    /// What a row says it's set to.
    pub fn value(&self, item: Item) -> String {
        match item {
            Item::SpaceBetween => on(self.spaced),
            Item::PinLabel => self.pin_label.clone(),
            Item::PinsMost if self.pins_most == 0 => "Off".into(),
            Item::PinsMost => self.pins_most.to_string(),
            Item::Shown if self.shown == 0 => "Fill the screen".into(),
            Item::Shown => format!("{} videos", self.shown),
            Item::Gap => format!("{} lines", self.gap),
            Item::Overview => if self.overview { "Show" } else { "Hide" }.into(),
            Item::Icons => match self.icons {
                Icons::Off => "Off",
                Icons::Small => "Small",
                Icons::Spaced => "Spaced",
                Icons::Badges => "Badges",
            }
            .into(),
            Item::Colours => ["Auto", "Dark", "Light"][self.colours.min(2) as usize].into(),
            Item::Accent => {
                let w = self.accent.word();
                w[..1].to_uppercase() + &w[1..]
            }
            Item::Time => if self.clock24 { "24-hour" } else { "12-hour" }.into(),
            Item::Rain if !self.rain.on => "Off".into(),
            Item::Rain => format!("On · {}", self.rain.name().unwrap_or("Not saved")),
            Item::RainSpeed => self.rain.dials().says(Dial::Speed),
            Item::Copy => on(self.copy),
            Item::Stamps => ["Off", "Paragraphs", "Sentences"][self.stamps.min(2) as usize].into(),
            Item::SaveTo => {
                ["Off", "Downloads", "Desktop", "Documents"][self.save_to.min(3) as usize].into()
            }
            Item::Here => if self.here { "This computer" } else { "Auto" }.into(),
            Item::RememberPodcasts => on(self.remember == Some(true)),
            Item::Undo if self.undo == 0 => "Off".into(),
            Item::Undo => format!("{} seconds", self.undo),
            Item::Tidy => match self.tidy {
                0 => "Never".into(),
                30 => "30 days".into(),
                90 => "3 months".into(),
                365 => "1 year".into(),
                days => format!("{days} days"),
            },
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
            Item::Gap => self.gap = along(&[2, 4, 6], self.gap, forward),
            Item::Overview => self.overview = !self.overview,
            Item::Icons => self.icons = along(&Icons::ALL, self.icons, forward),
            Item::Colours => self.colours = along(&[0, 1, 2], self.colours, forward),
            Item::Accent => self.accent = along(&Accent::ALL, self.accent, forward),
            Item::Time => self.clock24 = !self.clock24,
            Item::Rain => self.rain.on = !self.rain.on,
            Item::RainSpeed => self.rain.turn(Dial::Speed, forward),
            Item::Copy => self.copy = !self.copy,
            Item::Stamps => self.stamps = along(&[0, 1, 2], self.stamps, forward),
            Item::SaveTo => self.save_to = along(&[0, 1, 2, 3], self.save_to, forward),
            Item::Here => self.here = !self.here,
            Item::RememberPodcasts => self.remember = Some(self.remember != Some(true)),
            Item::Undo => self.undo = along(&[0, 5, 10, 15, 30], self.undo, forward),
            Item::Tidy => self.tidy = along(&[0, 30, 90, 365], self.tidy, forward),
            Item::Podcasts
            | Item::KeepHistory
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
            Item::Gap => self.gap = d.gap,
            Item::Overview => self.overview = d.overview,
            Item::Icons => self.icons = d.icons,
            Item::Colours => self.colours = d.colours,
            Item::Accent => self.accent = d.accent,
            Item::Time => self.clock24 = d.clock24,
            Item::Rain => self.rain.restore(),
            Item::RainSpeed => self.rain.reset(Dial::Speed),
            Item::Copy => self.copy = d.copy,
            Item::Stamps => self.stamps = d.stamps,
            Item::SaveTo => self.save_to = d.save_to,
            Item::Here => self.here = d.here,
            Item::Undo => self.undo = d.undo,
            Item::Tidy => self.tidy = d.tidy,
            Item::RememberPodcasts => self.remember = d.remember,
            Item::Podcasts
            | Item::KeepHistory
            | Item::DeleteAll
            | Item::OlderCopies
            | Item::SpeechModel => {}
            // What's been seen, and how History's sorted, aren't settings.
            // Nor is what's kept, which has its own way to be deleted, as the
            // rain's profiles do.
            Item::Restore => {
                self.rain.restore();
                *self = Settings {
                    sort: self.sort,
                    seen: self.seen.clone(),
                    remember: self.remember,
                    rain: self.rain.clone(),
                    ..d
                }
            }
        }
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

    /// Just the colours and the clock: how it looks, and nothing it does.
    pub fn apply_look(&self) {
        look::set_accent(self.accent.rgb());
        look::set_colours(self.colours);
        crate::dates::set_12_hour(!self.clock24);
    }

    /// Keep whether to remember podcasts, and nothing else that's changed.
    pub fn keep_remember(on: bool) -> Result<()> {
        let mut kept = Settings::kept();
        kept.remember = Some(on);
        kept.keep()
    }

    /// The settings kept on this computer, or the defaults.
    pub fn kept() -> Settings {
        icons::path().map_or_else(Settings::default, |p| Settings::read(&p))
    }

    pub fn read(path: &Path) -> Settings {
        let mut s = Settings::default();
        let Ok(kept) = std::fs::read_to_string(path) else {
            return s;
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
                "overview_space" => s.gap = value.parse::<usize>().unwrap_or(4).clamp(2, 6),
                "overview" => s.overview = yes,
                "colours" => {
                    s.colours = ["auto", "dark", "light"]
                        .iter()
                        .position(|w| *w == value)
                        .unwrap_or(0) as u8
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
                "undo" => s.undo = value.parse::<u8>().unwrap_or(10).min(30),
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
                "overview_space",
                "overview",
                "colours",
                "accent",
                "time",
                "copy_when_done",
                "timestamps",
                "save_to",
                "words_from",
                "undo",
                "tidy_days",
                "history_sort",
                "seen",
                "remember_podcasts",
            ]
            .contains(&s)
                || Rain::KEYS.contains(&s)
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
            .filter(|l| l.split_once('=').is_none_or(|(key, _)| !mine(key.trim())))
            .map(str::to_string)
            .collect();
        let onoff = |b: bool| if b { "on" } else { "off" };
        lines.extend([
            format!("icons = {}", self.icons.word()),
            format!("space_between = {}", onoff(self.spaced)),
            format!("pinned_label = {}", self.pin_label),
            format!("pinned_most = {}", self.pins_most),
            format!("videos_shown = {}", self.shown),
            format!("overview_space = {}", self.gap),
            format!("overview = {}", if self.overview { "show" } else { "hide" }),
            format!(
                "colours = {}",
                ["auto", "dark", "light"][self.colours.min(2) as usize]
            ),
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
            format!("undo = {}", self.undo),
            format!("tidy_days = {}", self.tidy),
            format!("history_sort = {}", self.sort),
            format!("seen = {}", self.seen),
            format!("remember_podcasts = {}", self.remember.map_or("ask", onoff)),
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
            gap: 6,
            overview: false,
            colours: 2,
            accent: Accent::Pink,
            clock24: false,
            copy: false,
            stamps: 2,
            save_to: 3,
            here: true,
            undo: 30,
            tidy: 90,
            sort: 7,
            seen: "layout-1".into(),
            remember: Some(true),
            rain,
        }
    }

    /// It's a record of what someone listens to, so nothing but a yes is one.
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
            "pinned_most = 99\nvideos_shown = 1\noverview_space = 100\nundo = 200\n\
             accent = purple\ncolours = sepia\npinned_label = a label much longer than twenty\n\
             no equals sign\n",
        )
        .unwrap();
        let s = Settings::read(&path);
        assert_eq!(s.pins_most, 10);
        assert_eq!(s.shown, 3);
        assert_eq!(s.gap, 6);
        assert_eq!(s.undo, 30);
        assert_eq!(s.accent, Accent::Green);
        assert_eq!(s.colours, 0);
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
        assert!(Settings::default().write(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"mine = \xff\xfe\n");
    }

    /// Each row steps round its choices both ways, and r puts it back.
    #[test]
    fn every_row_steps_round_and_resets() {
        for item in Item::ALL {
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
        s.step(Item::Undo, false);
        assert_eq!(s.value(Item::Undo), "5 seconds");
        s.step(Item::Undo, false);
        assert_eq!(s.value(Item::Undo), "Off");
        s.step(Item::Undo, false);
        assert_eq!(s.value(Item::Undo), "30 seconds");
        s.step(Item::Shown, true);
        assert_eq!(s.value(Item::Shown), "3 videos");
        s.step(Item::Tidy, false);
        assert_eq!(s.value(Item::Tidy), "1 year");
    }

    /// Restoring the defaults leaves how History is sorted and what's been
    /// seen, which aren't settings.
    #[test]
    fn restore_keeps_the_sort_and_whats_new() {
        let mut s = changed();
        s.reset(Item::Restore);
        // The rain's as it starts, and its profiles are still there.
        assert!(s.rain.on && s.rain.has("Mine"));
        assert_eq!(s.rain.dials(), Dials::default());
        s.rain = Rain::default();
        assert_eq!(
            s,
            Settings {
                sort: 7,
                seen: "layout-1".into(),
                remember: Some(true),
                ..Settings::default()
            }
        );
    }

    #[test]
    fn every_row_but_restore_is_in_a_section() {
        let sections: Vec<_> = Item::ALL.iter().filter_map(|i| i.section()).collect();
        assert_eq!(sections.len(), Item::ALL.len() - 1);
        assert_eq!(Item::Restore.section(), None);
        // The sections come one after another.
        let mut seen: Vec<&str> = Vec::new();
        for s in sections {
            if seen.last() != Some(&s) {
                assert!(!seen.contains(&s), "{s}");
                seen.push(s);
            }
        }
        assert_eq!(seen, ["Front screen", "Look", "Transcripts", "Your data"]);
    }
}
