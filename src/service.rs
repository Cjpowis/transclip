//! Choosing what transcribes: "TRANSCRIBE WITH", and for ElevenLabs its key,
//! its settings, and the price before anything is sent.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use anyhow::Result;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::{DefaultTerminal, Frame};

use crate::field::Field;
use crate::look::{self, AMBER, ENTER, Hint, MORE, MUTED, capped, green, marker};
use crate::question::{self, Answer};
use crate::scribe::{self, Key, MOST_SPEAKERS, Model, Numbers, Scribe};
use crate::settings::Settings;
use crate::{HERE, cleanup, text, typing, viewer};

/// How a page was left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Left {
    Back,
    /// What the page is for was done.
    Done,
    Quit,
}

/// One of these pages.
trait Page {
    fn draw(&self, f: &mut Frame);
    /// `alone`: whether it came on its own, as a key that's pressed does.
    fn take(&mut self, event: Event, alone: bool) -> Option<Left>;

    /// Whether Return would pay for something just now.
    fn pays(&self) -> bool {
        false
    }

    /// Whether to take no notice of this: a Return that would pay, but came
    /// with other keys or too soon after one (`quiet` is how long there's been
    /// none), so it may have been meant for what was there before.
    fn too_soon(&self, event: &Event, alone: bool, quiet: Duration) -> bool {
        self.pays()
            && matches!(event, Event::Key(k) if k.code == KeyCode::Enter)
            && (!alone || quiet < question::SETTLE)
    }

    fn ask(&mut self, terminal: &mut DefaultTerminal) -> Result<Left> {
        let mut waiting: VecDeque<(Event, bool)> = VecDeque::new();
        // How long it has listened and heard no key.
        let mut quiet = Duration::ZERO;
        loop {
            cleanup::draw(terminal, |f| self.draw(f))?;
            let Some((event, alone)) = waiting.pop_front() else {
                let listening = Instant::now();
                let heard = event::poll(Duration::from_millis(250))?;
                quiet += listening.elapsed();
                if heard {
                    let first = typing::read()?;
                    waiting.extend(typing::arrived_alone(first, &mut typing::right_behind));
                }
                continue;
            };
            let since = quiet;
            if matches!(event, Event::Key(_) | Event::Paste(_)) {
                quiet = Duration::ZERO;
            }
            if self.too_soon(&event, alone, since) {
                continue;
            }
            // It's held down, or something else was meant (see `Question::ask`).
            if self.pays()
                && matches!(&event, Event::Key(k) if k.code == KeyCode::Enter)
                && let Some(next) = typing::right_behind(typing::HELD)
            {
                waiting.push_front((next, true));
                continue;
            }
            if let Event::Key(k) = &event
                && k.kind == KeyEventKind::Press
                && viewer::is_ctrl_c(k)
            {
                return Ok(Left::Quit);
            }
            if let Some(left) = self.take(event, alone) {
                return Ok(left);
            }
        }
    }
}

/// Choose the model to use from now on. Done, if one was.
pub fn choose(terminal: &mut DefaultTerminal, settings: &mut Settings) -> Result<Left> {
    let mut page = Choose::new(settings.model.usable(), scribe::has_key());
    page.version = settings.scribe.version();
    loop {
        match page.ask(terminal)? {
            Left::Done => {}
            other => return Ok(other),
        }
        if page.settings {
            if edit(terminal, settings)? == Left::Quit {
                return Ok(Left::Quit);
            }
            // The key may have been taken away there.
            page = Choose::new(settings.model.usable(), scribe::has_key());
            page.version = settings.scribe.version();
            continue;
        }
        let model = [Model::Parakeet, Model::ElevenLabs][page.at];
        if model == Model::ElevenLabs && !page.has_key {
            match add_key(terminal, settings)? {
                Left::Back => continue,
                other => return Ok(other),
            }
        }
        settings.model = model;
        return Ok(Left::Done);
    }
}

/// ElevenLabs' settings, or first its key.
pub fn open(terminal: &mut DefaultTerminal, settings: &mut Settings) -> Result<Left> {
    match scribe::has_key() {
        true => edit(terminal, settings),
        false => add_key(terminal, settings),
    }
}

/// Add a key, look over the settings, and use it from now on.
fn add_key(terminal: &mut DefaultTerminal, settings: &mut Settings) -> Result<Left> {
    match AddKey::default().ask(terminal)? {
        Left::Done => {}
        other => return Ok(other),
    }
    settings.model = Model::ElevenLabs;
    let mut page = Edit::new(settings.scribe.clone(), For::First);
    let left = page.ask(terminal)?;
    settings.scribe = page.scribe;
    Ok(match left {
        Left::Back => Left::Done,
        other => other,
    })
}

fn edit(terminal: &mut DefaultTerminal, settings: &mut Settings) -> Result<Left> {
    let mut page = Edit::new(settings.scribe.clone(), For::Usual);
    loop {
        let left = page.ask(terminal)?;
        settings.scribe = page.scribe.clone();
        if std::mem::take(&mut page.forgotten) {
            match scribe::forget_key() {
                Ok(()) => {
                    settings.model = Model::Parakeet;
                    return Ok(left);
                }
                Err(e) => page.said = Some(format!("It couldn't be deleted: {e:#}")),
            }
            continue;
        }
        if !std::mem::take(&mut page.its_key) {
            return Ok(left);
        }
        match change_key(terminal)? {
            Changed::Not => {}
            Changed::Replaced => {
                page.said = Some("Your new key is in use from now on.".into());
            }
            Changed::Removed => {
                settings.model = Model::Parakeet;
                return Ok(Left::Done);
            }
            Changed::Quit => return Ok(Left::Quit),
        }
    }
}

/// What came of looking at the key.
enum Changed {
    Not,
    Replaced,
    Removed,
    Quit,
}

/// Put another key in place of the one there is, or take it away.
fn change_key(terminal: &mut DefaultTerminal) -> Result<Changed> {
    let mut page = ItsKey::default();
    loop {
        match page.ask(terminal)? {
            Left::Done => {}
            Left::Back => return Ok(Changed::Not),
            Left::Quit => return Ok(Changed::Quit),
        }
        if page.removes() {
            match scribe::forget_key() {
                Ok(()) => return Ok(Changed::Removed),
                Err(e) => page.said = Some(format!("It couldn't be deleted: {e:#}")),
            }
            continue;
        }
        // The old one stays until there's another.
        let mut add = AddKey {
            replaces: true,
            ..AddKey::default()
        };
        match add.ask(terminal)? {
            Left::Done => return Ok(Changed::Replaced),
            Left::Back => {}
            Left::Quit => return Ok(Changed::Quit),
        }
    }
}

/// What was said to sending one.
pub enum Before {
    Send(Scribe),
    Back,
    Quit,
}

/// Before anything's sent: what it costs, and with which settings. `free`: how
/// to have the words for nothing, if there may be a way.
pub fn before(
    terminal: &mut DefaultTerminal,
    title: &str,
    seconds: Option<f64>,
    free: Option<String>,
    settings: &mut Settings,
) -> Result<Before> {
    loop {
        let usual = &settings.scribe;
        let mut question = question::before_sending(
            title,
            seconds.map(text::clock).as_deref(),
            &usual.price(seconds),
            free.clone(),
            &told(usual),
            usual.v2,
        );
        match question.ask(terminal, None)? {
            Answer::Picked(0) => return Ok(Before::Send(usual.clone())),
            Answer::Picked(1) => {
                let mut page = Edit::new(usual.clone(), For::Once(seconds));
                match page.ask(terminal)? {
                    Left::Done => return Ok(Before::Send(page.scribe)),
                    Left::Back => {}
                    Left::Quit => return Ok(Before::Quit),
                }
            }
            Answer::Picked(_) => {
                if edit(terminal, settings)? == Left::Quit {
                    return Ok(Before::Quit);
                }
                let _ = settings.keep_model();
                if !scribe::has_key() {
                    return Ok(Before::Back);
                }
            }
            Answer::Back => return Ok(Before::Back),
            Answer::Quit => return Ok(Before::Quit),
        }
    }
}

/// The settings, in a line each.
fn told(s: &Scribe) -> Vec<String> {
    let mut all = vec![
        format!(
            "Language: {}",
            s.language
                .as_deref()
                .map_or("it works it out".into(), scribe::language)
        ),
        format!(
            "Speakers: {}",
            match (s.apart, s.names) {
                (false, _) => "not told apart",
                (true, true) => "told apart, with names where it can",
                (true, false) => "told apart",
            }
        ),
        format!(
            "Ums and false starts: {}",
            if s.tidy { "left out" } else { "left in" }
        ),
    ];
    if s.sounds && !s.tidy {
        all.push("Sounds like (laughter): marked".into());
    }
    if !s.words.is_empty() {
        all.push(format!("Names and words to get right: {}", s.words.len()));
    }
    all
}

// ---- Which model -------------------------------------------------------

struct Choose {
    at: usize,
    now: Model,
    has_key: bool,
    version: &'static str,
    /// Its settings were asked for.
    settings: bool,
}

impl Choose {
    fn new(now: Model, has_key: bool) -> Choose {
        Choose {
            at: now as usize,
            now,
            has_key,
            version: "Scribe v3",
            settings: false,
        }
    }
}

impl Page for Choose {
    fn take(&mut self, event: Event, alone: bool) -> Option<Left> {
        let Event::Key(k) = event else {
            return None;
        };
        if k.kind != KeyEventKind::Press || (!alone && typing::typed(&k).is_some()) {
            return None;
        }
        match k.code {
            KeyCode::Esc | KeyCode::Backspace => return Some(Left::Back),
            KeyCode::Up => self.at = 0,
            KeyCode::Down => self.at = 1,
            KeyCode::Char(c @ ('1' | '2')) => {
                self.at = usize::from(c == '2');
                return Some(Left::Done);
            }
            KeyCode::Char('s' | 'S') if self.has_key => {
                self.settings = true;
                return Some(Left::Done);
            }
            KeyCode::Enter if !with_esc(&k) => return Some(Left::Done),
            _ => {}
        }
        None
    }

    fn draw(&self, f: &mut Frame) {
        let area = look::above_keys(capped(f.area()));
        let width = area.width.saturating_sub(4) as usize;
        let muted = Style::new().fg(MUTED);
        let mut lines = vec![Line::default()];
        let all = [
            (
                "Parakeet".to_string(),
                format!("On {HERE}. Free and private. English only"),
            ),
            (
                format!("ElevenLabs ({})", self.version),
                match self.has_key {
                    true => "Online. $0.20 an hour. Over 90 languages",
                    false => "Online and paid. Needs a key from ElevenLabs",
                }
                .to_string(),
            ),
        ];
        for (i, (name, about)) in all.into_iter().enumerate() {
            let on = self.at == i;
            let mut spans = vec![
                marker(on),
                Span::styled(format!(" {}  ", i + 1), muted),
                Span::styled(name, chosen(on)),
            ];
            if self.now as usize == i {
                spans.push(Span::styled("  in use", Style::new().fg(look::GO)));
            }
            lines.push(Line::from(spans));
            for l in textwrap::wrap(&about, width.saturating_sub(5).max(1)) {
                lines.push(Line::styled(format!("     {l}"), muted));
            }
            lines.push(Line::default());
        }
        under(
            &mut lines,
            "Captions and publisher transcripts still come first. A model is only for what has neither.",
            muted,
            width,
        );
        lines.push(Line::default());
        let mut keys: Vec<Hint> = vec![(ENTER, "Use it")];
        if self.has_key {
            keys.push(("S", "Settings"));
        }
        show(f, "Transcribe with", lines, 1 + 3 * self.at, &keys);
    }
}

// ---- The key -----------------------------------------------------------

#[derive(Default)]
struct AddKey {
    /// What's been pasted. It's never drawn.
    pasted: String,
    /// There's one already, which this is to take the place of.
    replaces: bool,
    said: Option<String>,
}

impl Page for AddKey {
    fn take(&mut self, event: Event, _: bool) -> Option<Left> {
        let k = match event {
            Event::Paste(words) => {
                (self.pasted, self.said) = (words.trim().to_string(), None);
                return None;
            }
            Event::Key(k) if k.kind == KeyEventKind::Press => k,
            _ => return None,
        };
        match (k.code, typing::typed(&k)) {
            (KeyCode::Esc, _) => return Some(Left::Back),
            (KeyCode::Backspace, _) => {
                self.pasted.pop();
            }
            (KeyCode::Enter, _) if self.pasted.is_empty() || with_esc(&k) => {}
            (KeyCode::Enter, _) => match Key::read(&self.pasted) {
                Some(key) => match scribe::keep_key(&key) {
                    Ok(()) => return Some(Left::Done),
                    Err(e) => self.said = Some(format!("It couldn't be kept: {e:#}")),
                },
                None => {
                    self.pasted.clear();
                    self.said = Some("That doesn't look like a key. Copy it again.".into());
                }
            },
            (_, Some(c)) => {
                self.pasted.push(c);
                self.said = None;
            }
            _ => {}
        }
        None
    }

    fn draw(&self, f: &mut Frame) {
        let area = look::above_keys(capped(f.area()));
        let width = area.width.saturating_sub(4) as usize;
        let muted = Style::new().fg(MUTED);
        let edge = Style::new().fg(green());
        let mut lines = vec![Line::default()];
        under(
            &mut lines,
            match self.replaces {
                false => "Paste your API key, from your ElevenLabs account",
                true => "Paste your new API key, from your ElevenLabs account",
            },
            look::text(),
            width,
        );
        let inner = width.saturating_sub(4);
        let shown = match self.pasted.chars().count() {
            0 => Span::styled(look::cut("Paste the key…", inner.saturating_sub(2)), muted),
            n => Span::styled("•".repeat(n.min(inner.saturating_sub(2))), look::text()),
        };
        let gap = inner.saturating_sub(2 + shown.width());
        lines.push(Line::styled(format!("  ╭{}╮", "─".repeat(inner)), edge));
        lines.push(Line::from(vec![
            Span::styled("  │  ", edge),
            shown,
            Span::raw(" ".repeat(gap)),
            Span::styled("│", edge),
        ]));
        lines.push(Line::styled(format!("  ╰{}╯", "─".repeat(inner)), edge));
        lines.push(Line::default());
        if let Some(said) = &self.said {
            under(&mut lines, said, Style::new().fg(AMBER), width);
        }
        under(
            &mut lines,
            &format!(
                "It stays on {HERE}, in a file only you can read. It's never shown, logged or put in a report. Nothing is sent until you transcribe something."
            ),
            muted,
            width,
        );
        lines.push(Line::default());
        let title = match self.replaces {
            false => "Add ElevenLabs",
            true => "Replace your API key",
        };
        show(f, title, lines, 3, &[(ENTER, "Keep it")]);
    }
}

/// What to do with the key there is. It only asks: see `change_key`.
#[derive(Default)]
struct ItsKey {
    at: usize,
    /// Return has been pressed once on taking it away.
    sure: bool,
    said: Option<String>,
}

impl ItsKey {
    fn removes(&self) -> bool {
        self.at == 1
    }
}

impl Page for ItsKey {
    fn take(&mut self, event: Event, alone: bool) -> Option<Left> {
        let Event::Key(k) = event else {
            return None;
        };
        if k.kind != KeyEventKind::Press || (!alone && typing::typed(&k).is_some()) {
            return None;
        }
        // Held down, the Return that came here would go on to take it away.
        let held = typing::repeats(&k) && k.code == KeyCode::Enter;
        let sure = std::mem::take(&mut self.sure);
        self.said = None;
        if with_esc(&k) {
            return None;
        }
        match k.code {
            KeyCode::Esc | KeyCode::Backspace => return Some(Left::Back),
            KeyCode::Up | KeyCode::Char('1') => self.at = 0,
            KeyCode::Down | KeyCode::Char('2') => self.at = 1,
            KeyCode::Enter if !self.removes() => return Some(Left::Done),
            KeyCode::Enter if held => self.sure = sure,
            KeyCode::Enter if sure => return Some(Left::Done),
            KeyCode::Enter => self.sure = true,
            _ => {}
        }
        if self.sure {
            self.said = Some(format!("Press Return again to take it off {HERE}."));
        }
        None
    }

    fn draw(&self, f: &mut Frame) {
        let area = look::above_keys(capped(f.area()));
        let width = area.width.saturating_sub(4) as usize;
        let muted = Style::new().fg(MUTED);
        let mut lines = vec![Line::default()];
        let all = [
            (
                "Replace it",
                "The old one's used until you've pasted another".to_string(),
            ),
            (
                "Remove it",
                format!("Takes it off {HERE}. Parakeet is used instead"),
            ),
        ];
        for (i, (name, about)) in all.into_iter().enumerate() {
            let on = self.at == i;
            lines.push(Line::from(vec![
                marker(on),
                Span::styled(format!(" {}  ", i + 1), muted),
                Span::styled(name, chosen(on)),
            ]));
            for l in textwrap::wrap(&about, width.saturating_sub(5).max(1)) {
                lines.push(Line::styled(format!("     {l}"), muted));
            }
            lines.push(Line::default());
        }
        match &self.said {
            Some(said) => under(&mut lines, said, Style::new().fg(AMBER), width),
            None => under(
                &mut lines,
                "Neither changes your ElevenLabs account. To stop a key working anywhere, delete it there as well.",
                muted,
                width,
            ),
        }
        lines.push(Line::default());
        show(f, "Your API key", lines, 1 + 3 * self.at, &[(ENTER, "Go")]);
    }
}

// ---- Its settings ------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
enum For {
    /// From now on.
    Usual,
    /// The same, with the key only just added.
    First,
    /// One this long, if that's known.
    Once(Option<f64>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    /// What's done with the key there is.
    Key,
    Language,
    Others,
    Apart,
    Most,
    Names,
    /// The way to the rest.
    More,
    Tidy,
    Sounds,
    Numbers,
    Words,
    Version,
}

/// Some rows, under a heading, or none.
type Part = (&'static str, &'static [Row]);

/// What's most often changed, and then the rest. The key is only there where
/// it's the usual settings that are changed.
const FIRST: [Part; 4] = [
    ("", &[Row::Key]),
    ("LANGUAGE", &[Row::Language, Row::Others]),
    ("SPEAKERS", &[Row::Apart, Row::Most, Row::Names]),
    ("", &[Row::More]),
];
const REST: [Part; 2] = [
    (
        "WORDING",
        &[Row::Tidy, Row::Sounds, Row::Numbers, Row::Words],
    ),
    ("MODEL", &[Row::Version]),
];

impl Row {
    fn name(self) -> &'static str {
        match self {
            Row::Key => "API key",
            Row::Language => "Main language",
            Row::Others => "Also spoken",
            Row::Apart => "Label each speaker",
            Row::Most => "How many people",
            Row::Names => "Use their names if they're mentioned",
            Row::More => "More settings",
            Row::Tidy => "Remove \"um\" and false starts",
            Row::Sounds => "Show sounds, like (laughter)",
            Row::Numbers => "Numbers",
            Row::Words => "Tricky names and spellings",
            Row::Version => "Version",
        }
    }

    /// What it does, in plain words.
    fn says(self) -> &'static str {
        match self {
            Row::Key => "Return replaces it, or takes it off this computer. It's never shown.",
            Row::Language => {
                "The language that's mostly spoken. Type one, or use the arrows. It's good at detecting it."
            }
            Row::Others => {
                "Other languages in the same recording, such as English with some Welsh. Type them with commas. Leave it at None if there's only one."
            }
            Row::Apart => "Says who's speaking in front of what they say.",
            Row::Most => {
                "The most people there are to tell apart. Type how many, or leave it to detect them."
            }
            Row::Names => {
                "When somebody says a speaker's name, it's used in place of \"Speaker 1\"."
            }
            Row::More => "How the words are written, and which version of the model.",
            Row::Tidy => {
                "Leaves out ums, repeats and false starts, so it reads well. Sounds are left out with them."
            }
            Row::Sounds => "Notes sounds that aren't words, such as laughter or music.",
            Row::Numbers => "Whether numbers are written in figures or in words.",
            Row::Words => {
                "Names it might get wrong. Type them with commas, spelt the way you want them. They add 20% to the price."
            }
            Row::Version => {
                "The newest is best for most things. The older one is there if you prefer it."
            }
        }
    }
}

struct Edit {
    scribe: Scribe,
    why: For,
    /// On the page of the rest.
    rest: bool,
    at: usize,
    typing: Option<Field>,
    said: Option<String>,
    /// The key's page was asked for.
    its_key: bool,
    /// Del has been pressed once.
    forgetting: bool,
    /// And again, so it's to be taken away: see `edit`, which does it.
    forgotten: bool,
    help: bool,
}

impl Edit {
    fn new(scribe: Scribe, why: For) -> Edit {
        Edit {
            scribe,
            why,
            rest: false,
            at: 0,
            typing: None,
            said: None,
            its_key: false,
            forgetting: false,
            forgotten: false,
            help: false,
        }
    }

    fn parts(&self) -> &'static [Part] {
        match (self.rest, self.why) {
            (true, _) => &REST,
            (false, For::Usual) => &FIRST,
            (false, _) => &FIRST[1..],
        }
    }

    /// The rows that do anything, as the rest are set.
    fn rows(&self) -> Vec<Row> {
        let all = self.parts().iter().flat_map(|(_, rows)| *rows);
        all.copied().filter(|r| self.uses(*r)).collect()
    }

    fn row(&self) -> Row {
        let rows = self.rows();
        rows[self.at.min(rows.len() - 1)]
    }

    fn uses(&self, row: Row) -> bool {
        let s = &self.scribe;
        match row {
            // Only the newest can.
            Row::Others | Row::Numbers => !s.v2,
            Row::Most | Row::Names => s.apart,
            // They're left out with the ums.
            Row::Sounds => !s.tidy,
            _ => true,
        }
    }

    fn value(&self, row: Row) -> String {
        let s = &self.scribe;
        let onoff = |b: bool| if b { "On" } else { "Off" }.to_string();
        match row {
            Row::Key => "Added ›".into(),
            Row::More => "›".into(),
            Row::Version if s.v2 => s.version().into(),
            Row::Version => format!("{}, the newest", s.version()),
            Row::Language => s
                .language
                .as_deref()
                .map_or("Detect automatically".into(), scribe::language),
            Row::Others if s.others.is_empty() => "None".into(),
            Row::Others => {
                let all: Vec<String> = s.others.iter().map(|c| scribe::language(c)).collect();
                all.join(", ")
            }
            Row::Apart => onoff(s.apart),
            Row::Most => s
                .most
                .map_or("Detect automatically".into(), |n| n.to_string()),
            Row::Names => onoff(s.names),
            Row::Tidy => onoff(s.tidy),
            Row::Sounds => onoff(s.sounds),
            Row::Numbers => match s.numbers {
                Numbers::Automatic => "Automatic",
                Numbers::Digits => "12, not twelve",
                Numbers::Words => "Twelve, not 12",
            }
            .into(),
            Row::Words if s.words.is_empty() => "None".into(),
            Row::Words => s.words.join(", "),
        }
    }

    /// What it costs, for the top of the page. What one that's about to be sent
    /// does is said on the page itself.
    fn price(&self) -> String {
        match self.why {
            For::Once(_) => String::new(),
            _ => format!("{} an hour", self.scribe.by_the_hour()),
        }
    }

    fn step(&mut self, forward: bool) {
        let row = self.row();
        let s = &mut self.scribe;
        match row {
            Row::More => (self.rest, self.at) = (true, 0),
            Row::Version => s.v2 = !s.v2,
            Row::Language => s.next_language(forward),
            Row::Apart => s.apart = !s.apart,
            // Two to as many as it can tell apart, and then not saying.
            Row::Most => {
                s.most = match (s.most, forward) {
                    (None, true) => Some(2),
                    (None, false) => Some(MOST_SPEAKERS),
                    (Some(MOST_SPEAKERS), true) | (Some(..=2), false) => None,
                    (Some(n), true) => Some(n + 1),
                    (Some(n), false) => Some(n - 1),
                }
            }
            Row::Names => s.names = !s.names,
            Row::Tidy => s.tidy = !s.tidy,
            Row::Sounds => s.sounds = !s.sounds,
            Row::Numbers => {
                s.numbers = match (s.numbers, forward) {
                    (Numbers::Automatic, true) | (Numbers::Words, false) => Numbers::Digits,
                    (Numbers::Digits, true) | (Numbers::Automatic, false) => Numbers::Words,
                    _ => Numbers::Automatic,
                }
            }
            Row::Others | Row::Words => self.begin(None),
            Row::Key => {}
        }
        // One that's turned off can take others away with it.
        self.at = self.at.min(self.rows().len() - 1);
    }

    /// Whether a row is typed in, as well as or in place of the arrows.
    fn typed_in(&self) -> bool {
        matches!(
            self.row(),
            Row::Language | Row::Others | Row::Most | Row::Words
        )
    }

    /// Start typing: afresh with `first`, or on from what's there.
    fn begin(&mut self, first: Option<&str>) {
        let mut field = Field::new();
        let there = match self.row() {
            Row::Others if !self.scribe.others.is_empty() => self.value(Row::Others),
            Row::Words => self.scribe.words.join(", "),
            _ => String::new(),
        };
        field.insert(first.unwrap_or(&there));
        (self.typing, self.said) = (Some(field), None);
    }

    fn type_in(&mut self, k: &KeyEvent) {
        let row = self.row();
        let Some(field) = &mut self.typing else {
            return;
        };
        self.said = None;
        match (k.code, typing::typed(k)) {
            (KeyCode::Esc, _) => self.typing = None,
            (KeyCode::Enter, _) => {
                let typed = field.text().trim().to_string();
                let done = match row {
                    Row::Language => self.scribe.type_language(&typed),
                    Row::Others => self.scribe.type_others(&typed),
                    Row::Words => self.scribe.type_words(&typed),
                    _ if typed.is_empty() => {
                        self.scribe.most = None;
                        Ok(())
                    }
                    _ => match typed.parse::<u8>() {
                        Ok(n @ 1..=MOST_SPEAKERS) => {
                            self.scribe.most = Some(n);
                            Ok(())
                        }
                        _ => Err("Type a number up to 32."),
                    },
                };
                match done {
                    Ok(()) => self.typing = None,
                    Err(why) => self.said = Some(why.into()),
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
}

impl Page for Edit {
    fn pays(&self) -> bool {
        // Not on the way to the rest of the settings, which it opens.
        matches!(self.why, For::Once(_)) && self.typing.is_none() && self.row() != Row::More
    }

    fn take(&mut self, event: Event, alone: bool) -> Option<Left> {
        let k = match event {
            Event::Paste(words) if self.typed_in() => {
                if self.typing.is_none() {
                    self.begin(Some(""));
                }
                if let Some(field) = &mut self.typing {
                    field.insert(words.trim());
                }
                return None;
            }
            Event::Key(k) if k.kind == KeyEventKind::Press => k,
            _ => return None,
        };
        if self.typing.is_some() {
            self.type_in(&k);
            return None;
        }
        let repeats = typing::repeats(&k);
        if with_esc(&k) {
            (self.forgetting, self.said) = (false, None);
            return None;
        }
        if std::mem::take(&mut self.help) {
            return None;
        }
        let forgetting = std::mem::take(&mut self.forgetting);
        self.said = None;
        // Return counts as typed, but it's a key here.
        if let Some(c) = typing::typed(&k).filter(|c| !c.is_control()) {
            let begins = match self.row() {
                Row::Most => c.is_ascii_digit(),
                _ => c.is_alphanumeric(),
            };
            if c == '?' && alone {
                self.help = true;
            } else if self.typed_in() && begins {
                self.begin(Some(&c.to_string()));
            } else if alone && matches!(c, 'r' | 'R') {
                // Only this row's.
                let start = Scribe::default();
                let row = self.row();
                let s = &mut self.scribe;
                match row {
                    Row::Version => s.v2 = start.v2,
                    Row::Apart => s.apart = start.apart,
                    Row::Names => s.names = start.names,
                    Row::Tidy => s.tidy = start.tidy,
                    Row::Sounds => s.sounds = start.sounds,
                    Row::Numbers => s.numbers = start.numbers,
                    _ => {}
                }
            }
            return None;
        }
        match k.code {
            KeyCode::Esc | KeyCode::Backspace if self.rest => {
                self.rest = false;
                self.at = self.rows().len() - 1;
            }
            KeyCode::Esc | KeyCode::Backspace => return Some(Left::Back),
            KeyCode::Up => self.at = self.at.saturating_sub(1),
            KeyCode::Down => self.at = (self.at + 1).min(self.rows().len() - 1),
            KeyCode::Home => self.at = 0,
            KeyCode::End => self.at = self.rows().len() - 1,
            KeyCode::Enter if self.row() == Row::More => self.step(true),
            KeyCode::Enter if self.row() == Row::Key => {
                self.its_key = true;
                return Some(Left::Done);
            }
            KeyCode::Left => self.step(false),
            KeyCode::Right => self.step(true),
            KeyCode::Enter if self.why != For::Usual => return Some(Left::Done),
            KeyCode::Enter if self.typed_in() => self.begin(None),
            KeyCode::Enter => self.step(true),
            KeyCode::Delete if self.why == For::Usual => {
                // Held down, it's still the first press.
                if !forgetting || repeats {
                    self.forgetting = true;
                    self.said = Some(format!("Press Del again to take your key off {HERE}."));
                } else {
                    self.forgotten = true;
                    return Some(Left::Done);
                }
            }
            _ => {}
        }
        None
    }

    fn draw(&self, f: &mut Frame) {
        let whole = capped(f.area());
        if self.help {
            return look::more(f, whole, &self.what_keys_do());
        }
        let area = look::above_keys(whole);
        let width = area.width.saturating_sub(4) as usize;
        let room = area.height.saturating_sub(2) as usize;
        // What Return would pay is always there, however short the screen is.
        let price = match self.why {
            For::Once(seconds) => {
                let price = text::capital(&self.scribe.price(seconds));
                let price = look::cut(&format!("{price}, for this one"), width.saturating_sub(2));
                Some(Line::styled(format!("  {price}"), chosen(true)))
            }
            _ => None,
        };
        let room = room.saturating_sub(price.iter().len());
        let mut lines = vec![Line::default()];
        let (mut at, mut n) = (0, 0);
        for (heading, rows) in self.parts() {
            if lines.len() > 1 {
                lines.push(Line::default());
            }
            if !heading.is_empty() {
                let heading = Span::styled(format!(" {heading} "), look::label_style());
                lines.push(Line::from(heading));
            }
            for row in rows.iter().filter(|r| self.uses(**r)) {
                let on = n == self.at;
                if on {
                    at = lines.len();
                }
                lines.push(self.line(*row, on, width));
                n += 1;
            }
        }
        lines.extend([Line::default(), look::rule(width)]);
        let (words, style) = match &self.said {
            Some(said) => (said.as_str(), Style::new().fg(AMBER)),
            None => (self.row().says(), look::text()),
        };
        under(&mut lines, words, style, width);
        if lines.len() > room {
            let skip = (at + 2).saturating_sub(room);
            lines.drain(..skip.min(lines.len()));
        }
        lines.splice(0..0, price);
        let note = match (self.rest, self.why) {
            (true, _) => Some("More settings".to_string()),
            (false, For::Once(_)) => Some("just for this one".into()),
            (false, _) => None,
        };
        let frame = look::stepped("ElevenLabs", note, &self.price(), area.width);
        let frame = look::edges(f, area, frame, &self.keys(), ("Esc", "Back"));
        f.render_widget(Paragraph::new(lines).block(frame), area);
    }
}

impl Edit {
    fn line(&self, row: Row, on: bool, width: usize) -> Line<'static> {
        let value = match &self.typing {
            Some(field) if on => format!("{}▏", field.text()),
            _ => self.value(row),
        };
        let room = width.saturating_sub(3);
        // The end of what's being typed, or the start of what's there.
        let value = match &self.typing {
            Some(_) if on => look::cut_start(&value, room.saturating_sub(14).max(4)),
            _ => look::cut(&value, room.saturating_sub(row.name().len() + 2).max(4)),
        };
        let value_w = Span::raw(value.as_str()).width();
        let name = look::cut(row.name(), room.saturating_sub(value_w + 1));
        let gap = room.saturating_sub(Span::raw(name.as_str()).width() + value_w);
        let muted = if on {
            chosen(true)
        } else {
            Style::new().fg(MUTED)
        };
        let spans = vec![
            marker(on),
            Span::raw(" "),
            Span::styled(name, chosen(on)),
            Span::raw(" ".repeat(gap.max(1))),
            Span::styled(value, muted),
            Span::raw(" "),
        ];
        look::banded(spans, on)
    }

    fn keys(&self) -> Vec<Hint<'static>> {
        if self.typing.is_some() {
            return vec![(ENTER, "Keep it")];
        }
        let mut keys = match (self.row(), self.why) {
            (Row::More | Row::Key, _) => vec![(ENTER, "Open")],
            (_, For::Usual) if self.typed_in() => vec![("←→", "Change"), (ENTER, "Type")],
            _ => vec![("←→", "Change")],
        };
        if !matches!(self.row(), Row::More | Row::Key) {
            match self.why {
                For::Usual => {}
                For::First => keys.push((ENTER, "Done")),
                For::Once(_) => keys.push((ENTER, "Transcribe")),
            }
        }
        keys.push(MORE);
        keys
    }

    /// What every key here does, in plain words.
    fn what_keys_do(&self) -> Vec<look::Keys<'static>> {
        let enter = match self.why {
            For::Usual => "Type it, where it's typed",
            For::First => "Done: use it from now on",
            For::Once(_) => "Send it to ElevenLabs, for the price at the top",
        };
        let mut page = vec![
            ("↑↓", "Choose a setting"),
            ("←→", "Change it"),
            (ENTER, enter),
            ("R", "Put it back as it started"),
        ];
        if self.why == For::Usual {
            page.push(("Del", "Take your key off this computer. It's asked twice"));
        }
        vec![("On this page", page), ("Anywhere", vec![("Esc", "Back")])]
    }
}

// ---- What they share ---------------------------------------------------

/// Esc then Return, arriving together as a slow link sends them, is Alt and
/// Return: the Esc was meant, not the Return. So it is with Del.
fn with_esc(k: &KeyEvent) -> bool {
    matches!(k.code, KeyCode::Enter | KeyCode::Delete) && typing::held(k)
}

fn chosen(on: bool) -> Style {
    match on {
        true => Style::new().fg(green()).add_modifier(Modifier::BOLD),
        false => look::text(),
    }
}

fn under(lines: &mut Vec<Line<'static>>, words: &str, style: Style, width: usize) {
    for l in textwrap::wrap(words, width.saturating_sub(2).max(1)) {
        lines.push(Line::styled(format!("  {l}"), style));
    }
}

/// On a short screen, from as far down as shows row `at`.
fn show(f: &mut Frame, title: &str, mut lines: Vec<Line<'static>>, at: usize, keys: &[Hint]) {
    let area = look::above_keys(capped(f.area()));
    let room = area.height.saturating_sub(2) as usize;
    if lines.len() > room {
        let skip = (at + 1).saturating_sub(room);
        lines.drain(..skip.min(lines.len()));
    }
    let frame = look::boxed(title, None);
    let frame = look::edges(f, area, frame, keys, ("Esc", "Back"));
    f.render_widget(Paragraph::new(lines).block(frame), area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn press(page: &mut impl Page, code: KeyCode) -> Option<Left> {
        page.take(Event::Key(code.into()), true)
    }

    fn type_in(page: &mut impl Page, words: &str) {
        for c in words.chars() {
            press(page, KeyCode::Char(c));
        }
    }

    fn screen(page: &impl Page, w: u16, h: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        terminal.draw(|f| page.draw(f)).unwrap();
        terminal.backend().to_string()
    }

    fn go_to(page: &mut Edit, row: Row) {
        page.rest = REST.iter().any(|(_, rows)| rows.contains(&row));
        page.at = page.rows().iter().position(|r| *r == row).unwrap();
    }

    #[test]
    fn parakeet_is_the_one_in_use_until_another_is_chosen() {
        let mut page = Choose::new(Model::Parakeet, false);
        let shown = screen(&page, 59, 24);
        assert!(shown.contains("Parakeet  in use"), "{shown}");
        assert!(shown.contains("Needs a key from ElevenLabs"), "{shown}");
        assert!(!shown.contains("Settings"), "{shown}");
        press(&mut page, KeyCode::Char('s'));
        assert!(!page.settings);
        press(&mut page, KeyCode::Down);
        assert_eq!(press(&mut page, KeyCode::Enter), Some(Left::Done));
        assert_eq!(page.at, 1);
        let shown = screen(&Choose::new(Model::ElevenLabs, true), 59, 24);
        assert!(
            shown.contains("$0.20 an hour") && shown.contains("ettings"),
            "{shown}"
        );
        // Digits in the middle of a paste choose nothing.
        let mut page = Choose::new(Model::Parakeet, true);
        let digit = Event::Key(KeyCode::Char('2').into());
        assert_eq!(page.take(digit, false), None);
    }

    #[test]
    fn the_key_is_never_on_the_screen() {
        let mut page = AddKey::default();
        page.take(Event::Paste("sk_0123456789abcdef0123\n".into()), true);
        type_in(&mut page, "xyz");
        let shown = screen(&page, 59, 24);
        assert!(shown.contains("•••••") && !shown.contains("sk_"), "{shown}");
        assert!(!shown.contains("xyz"), "{shown}");
        let mut page = AddKey::default();
        assert_eq!(press(&mut page, KeyCode::Enter), None);
        type_in(&mut page, "not a key");
        press(&mut page, KeyCode::Enter);
        assert!(screen(&page, 59, 24).contains("doesn't look like a key"));
        assert!(page.pasted.is_empty());
    }

    /// Where one's only just been added, or it's for one that's about to be sent,
    /// there's nothing to do with it.
    #[test]
    fn the_key_has_a_row_only_in_the_usual_settings() {
        let has = |why| Edit::new(Scribe::default(), why).rows().contains(&Row::Key);
        assert!(has(For::Usual) && !has(For::First) && !has(For::Once(None)));
        let mut page = Edit::new(Scribe::default(), For::Usual);
        let shown = screen(&page, 59, 30);
        assert!(
            shown.contains("API key") && shown.contains("Added ›"),
            "{shown}"
        );
        // The arrows and letters do nothing to it.
        for code in [KeyCode::Left, KeyCode::Right, KeyCode::Char('r')] {
            assert_eq!(press(&mut page, code), None);
            assert!(!page.its_key);
        }
        assert_eq!(press(&mut page, KeyCode::Enter), Some(Left::Done));
        assert!(page.its_key && !page.forgotten);
    }

    /// The Return that opened it, still held down, goes no further than asking.
    /// These only ask, so that a test can't take away this person's own.
    #[test]
    fn the_key_is_only_taken_away_by_a_second_press() {
        let mut page = ItsKey::default();
        assert!(!page.removes());
        press(&mut page, KeyCode::Down);
        for _ in 0..30 {
            assert_eq!(press(&mut page, KeyCode::Enter), None);
        }
        assert!(screen(&page, 59, 24).contains("Press Return again"));
        typing::pressed_sooner(typing::Last::ONE_PRESS);
        assert_eq!(press(&mut page, KeyCode::Enter), Some(Left::Done));
        assert!(page.removes());
        // Esc then Return, arriving together as a slow link sends them, is Alt
        // and Return: they were going back.
        let mut page = ItsKey::default();
        press(&mut page, KeyCode::Char('2'));
        press(&mut page, KeyCode::Enter);
        typing::pressed_sooner(typing::Last::ONE_PRESS);
        let both = KeyEvent::new(KeyCode::Enter, event::KeyModifiers::ALT);
        assert_eq!(page.take(Event::Key(both), true), None);
        // It isn't left a press away, either.
        typing::pressed_sooner(typing::Last::ONE_PRESS);
        assert_eq!(press(&mut page, KeyCode::Enter), None);
        // Anything else in between, and it's asked again.
        let mut page = ItsKey::default();
        press(&mut page, KeyCode::Char('2'));
        press(&mut page, KeyCode::Enter);
        press(&mut page, KeyCode::Up);
        press(&mut page, KeyCode::Down);
        assert_eq!(press(&mut page, KeyCode::Enter), None);
    }

    /// Nor does going back save another in its place, or choose what's used.
    #[test]
    fn a_return_that_came_with_esc_saves_and_chooses_nothing() {
        let both = || Event::Key(KeyEvent::new(KeyCode::Enter, event::KeyModifiers::ALT));
        let mut page = AddKey {
            replaces: true,
            // Not one that could be kept, so that this can't touch a real one.
            pasted: "not a key".into(),
            said: None,
        };
        assert_eq!(page.take(both(), true), None);
        assert!(
            !page.pasted.is_empty() && page.said.is_none(),
            "it was tried"
        );
        let mut page = Choose::new(Model::Parakeet, true);
        press(&mut page, KeyCode::Down);
        assert_eq!(page.take(both(), true), None);
    }

    /// The same with Del, from the settings.
    #[test]
    fn del_only_takes_the_key_away_by_a_second_press() {
        let alt = |code| Event::Key(KeyEvent::new(code, event::KeyModifiers::ALT));
        let later = || typing::pressed_sooner(typing::Last::ONE_PRESS);
        let mut page = Edit::new(Scribe::default(), For::Usual);
        for _ in 0..30 {
            assert_eq!(press(&mut page, KeyCode::Delete), None);
        }
        // Esc came with each of these.
        for both in [KeyCode::Delete, KeyCode::Enter] {
            later();
            assert_eq!(page.take(alt(both), true), None);
            later();
            assert_eq!(press(&mut page, KeyCode::Delete), None, "{both:?}");
        }
        later();
        assert_eq!(press(&mut page, KeyCode::Delete), Some(Left::Done));
        assert!(page.forgotten);
    }

    #[test]
    fn every_setting_can_be_changed_with_the_arrows_or_by_typing() {
        let mut page = Edit::new(Scribe::default(), For::Usual);
        go_to(&mut page, Row::Version);
        press(&mut page, KeyCode::Right);
        assert!(page.scribe.v2);
        press(&mut page, KeyCode::Char('r'));
        assert!(!page.scribe.v2);
        go_to(&mut page, Row::Language);
        press(&mut page, KeyCode::Right);
        assert_eq!(page.scribe.language.as_deref(), Some("en"));
        type_in(&mut page, "welsh");
        press(&mut page, KeyCode::Enter);
        assert_eq!(page.scribe.language.as_deref(), Some("cy"));
        type_in(&mut page, "nonsense");
        press(&mut page, KeyCode::Enter);
        assert!(screen(&page, 59, 30).contains("or its code"));
        press(&mut page, KeyCode::Esc);
        assert_eq!(page.scribe.language.as_deref(), Some("cy"));
        go_to(&mut page, Row::Most);
        press(&mut page, KeyCode::Left);
        assert_eq!(page.scribe.most, Some(32));
        press(&mut page, KeyCode::Right);
        assert_eq!(page.scribe.most, None);
        type_in(&mut page, "3");
        press(&mut page, KeyCode::Enter);
        assert_eq!(page.scribe.most, Some(3));
        go_to(&mut page, Row::Words);
        page.take(Event::Paste("Llanelli, Siân Jones".into()), true);
        press(&mut page, KeyCode::Enter);
        assert_eq!(page.scribe.words.len(), 2);
        let shown = screen(&page, 59, 30);
        assert!(shown.contains("$0.24 an hour"), "{shown}");
        assert!(shown.contains("Llanelli, Siân Jones"), "{shown}");
        // More are added to those there.
        press(&mut page, KeyCode::Right);
        type_in(&mut page, ", Elinor");
        press(&mut page, KeyCode::Enter);
        assert_eq!(page.scribe.words, ["Llanelli", "Siân Jones", "Elinor"]);
    }

    #[test]
    fn it_is_in_two_pages_with_what_is_most_often_changed_first() {
        let mut page = Edit::new(Scribe::default(), For::Usual);
        let shown = screen(&page, 59, 30);
        for there in [
            "ElevenLabs",
            "$0.20 an hour",
            " LANGUAGE ",
            "Main language",
            "Detect automatically",
            " SPEAKERS ",
            "Use their names if they're mentioned",
            "More settings",
        ] {
            assert!(shown.contains(there), "{there}\n{shown}");
        }
        press(&mut page, KeyCode::End);
        press(&mut page, KeyCode::Enter);
        let shown = screen(&page, 59, 30);
        for there in [
            "ElevenLabs  More settings",
            " WORDING ",
            "Remove \"um\" and false starts",
            "Tricky names and spellings",
            " MODEL ",
            "Scribe v3, the newest",
        ] {
            assert!(shown.contains(there), "{there}\n{shown}");
        }
        // Esc goes back a page at a time.
        assert_eq!(press(&mut page, KeyCode::Esc), None);
        assert_eq!(page.row(), Row::More);
        assert_eq!(press(&mut page, KeyCode::Esc), Some(Left::Back));
    }

    #[test]
    fn what_cannot_be_used_is_not_there() {
        let mut page = Edit::new(Scribe::default(), For::Usual);
        go_to(&mut page, Row::Tidy);
        assert!(page.scribe.tidy && !page.rows().contains(&Row::Sounds));
        press(&mut page, KeyCode::Right);
        assert!(page.rows().contains(&Row::Sounds));
        go_to(&mut page, Row::Version);
        press(&mut page, KeyCode::Right);
        // Still on it, with one fewer above it.
        assert_eq!(page.row(), Row::Version);
        assert!(!page.rows().contains(&Row::Numbers));
        go_to(&mut page, Row::Apart);
        assert!(!page.rows().contains(&Row::Others));
        press(&mut page, KeyCode::Right);
        assert_eq!(
            page.rows(),
            [Row::Key, Row::Language, Row::Apart, Row::More]
        );
    }

    #[test]
    fn just_for_one_says_what_it_costs_and_enter_sends_it() {
        let mut page = Edit::new(Scribe::default(), For::Once(Some(842.0)));
        assert!(screen(&page, 59, 30).contains("About $0.05, for this one"));
        go_to(&mut page, Row::Words);
        type_in(&mut page, "Elinor");
        press(&mut page, KeyCode::Enter);
        assert_eq!(page.scribe.words, ["Elinor"]);
        assert!(screen(&page, 59, 30).contains("About $0.06, for this one"));
        // The key isn't taken away from here.
        press(&mut page, KeyCode::Delete);
        press(&mut page, KeyCode::Delete);
        assert!(!page.forgotten);
        assert_eq!(press(&mut page, KeyCode::Enter), Some(Left::Done));
        // On the way to the rest of the settings, it only goes there.
        go_to(&mut page, Row::More);
        assert!(!page.pays());
        assert_eq!(press(&mut page, KeyCode::Enter), None);
        assert!(page.rest && page.pays());
        // The price is there on a phone as well, however narrow.
        assert!(screen(&page, 30, 30).contains("About $0.06"));
    }

    /// Held down or pressed twice on the page before, or the end of a paste.
    #[test]
    fn a_return_too_many_never_pays() {
        let enter = Event::Key(KeyCode::Enter.into());
        let long = question::SETTLE;
        let page = Edit::new(Scribe::default(), For::Once(None));
        assert!(page.too_soon(&enter, true, Duration::ZERO));
        assert!(page.too_soon(&enter, false, long));
        assert!(!page.too_soon(&enter, true, long));
        assert!(!page.too_soon(&Event::Key(KeyCode::Down.into()), true, Duration::ZERO));
        // Nothing's sent from the others.
        let page = Edit::new(Scribe::default(), For::Usual);
        assert!(!page.too_soon(&enter, true, Duration::ZERO));
    }

    /// As a slow link sends them: the Esc was meant.
    #[test]
    fn return_right_behind_esc_pays_for_nothing() {
        let mut page = Edit::new(Scribe::default(), For::Once(None));
        let both = KeyEvent::new(KeyCode::Enter, event::KeyModifiers::ALT);
        assert_eq!(page.take(Event::Key(both), true), None);
        assert_eq!(press(&mut page, KeyCode::Enter), Some(Left::Done));
    }

    #[test]
    fn the_price_is_on_the_page_wherever_return_would_pay_it() {
        for in_word in [false, true] {
            look::set_words(look::Words {
                in_word,
                ..look::words()
            });
            for rest in [false, true] {
                let mut page = Edit::new(Scribe::default(), For::Once(Some(842.0)));
                page.rest = rest;
                for at in 0..page.rows().len() {
                    page.at = at;
                    for (w, h) in [24, 45, 59, 200]
                        .into_iter()
                        .flat_map(|w| (4..=30).map(move |h| (w, h)))
                    {
                        let shown = screen(&page, w, h);
                        assert!(shown.contains("About $0.05"), "{w}x{h}\n{shown}");
                    }
                }
            }
        }
    }

    #[test]
    fn they_fit_any_screen_with_the_row_chosen_in_sight() {
        for (w, h) in [(12, 4), (30, 8), (40, 14), (59, 24), (200, 60)] {
            for rest in [false, true] {
                let mut page = Edit::new(Scribe::default(), For::Usual);
                page.rest = rest;
                for (at, row) in page.rows().into_iter().enumerate() {
                    page.at = at;
                    let shown = screen(&page, w, h);
                    assert!(w < 59 || shown.contains(row.name()), "{shown}");
                    assert!(w < 30 || shown.contains(&row.name()[..5]), "{shown}");
                }
                page.help = true;
                screen(&page, w, h);
            }
            screen(&Choose::new(Model::Parakeet, true), w, h);
            screen(&AddKey::default(), w, h);
        }
    }
}
