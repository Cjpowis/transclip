//! Options, from the home screen: a live preview at the top of what the
//! chosen setting changes, and the settings under it, scrolling.

use std::collections::VecDeque;
use std::time::Duration;

use anyhow::Result;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Padding, Paragraph};
use ratatui::{DefaultTerminal, Frame};

use crate::home::{Home, Recent};
use crate::look::{self, AMBER, ENTER, INK, LINK, MUTED, boxed, capped, green, keys_on_edge};
use crate::settings::{Item, Settings};
use crate::text;
use crate::typing::{self, typed};
use crate::{cleanup, leaving, platform, rain_page, sources, viewer};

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
    /// Which of `Item::ALL` is chosen.
    chosen: usize,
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
    /// Rain on exit is to be.
    opening_rain: bool,
}

/// The preview's height inside its box, at most.
const PREVIEW: usize = 15;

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
            chosen: 0,
            recent,
            count,
            words,
            info,
            asks: Asks::default(),
            step: None,
            done: None,
            opening: false,
            opening_rain: false,
        }
    }

    /// Show Options until it's left. `sources` opens Podcast sources.
    pub fn ask(&mut self, terminal: &mut DefaultTerminal, sources: Sources) -> Result<Left> {
        let mut waiting: VecDeque<(Event, bool)> = VecDeque::new();
        loop {
            cleanup::draw(terminal, |f| self.draw(f))?;
            let Some((event, alone)) = waiting.pop_front() else {
                if event::poll(Duration::from_millis(250))? {
                    let first = event::read()?;
                    waiting.extend(typing::arrived_alone(first, &mut typing::right_behind));
                }
                continue;
            };
            if let Some(left) = self.take(event, alone) {
                return Ok(left);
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

    fn item(&self) -> Item {
        Item::ALL[self.chosen]
    }

    /// Whether letters typed now are words, not keys.
    fn typing(&self) -> bool {
        self.item() == Item::PinLabel || matches!(self.step, Some(Step::AllType(_)))
    }

    /// `alone`: whether it came on its own, as a key that's pressed does.
    fn take(&mut self, event: Event, alone: bool) -> Option<Left> {
        match event {
            Event::Paste(text) if self.typing() => {
                self.type_in(&text);
                None
            }
            Event::Key(k) if alone || typed(&k).is_none() || self.typing() => self.key(&k),
            _ => None,
        }
    }

    fn type_in(&mut self, text: &str) {
        let words = text.chars().filter(|c| !c.is_control());
        match &mut self.step {
            Some(Step::AllType(typed)) => typed.extend(words.take(20)),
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
        self.done = None;
        let rains = self.settings.rain.count();
        let last = Item::ALL.len() - 1;
        let item = self.item();
        match (k.code, typed(k)) {
            (KeyCode::Esc, _) if self.tidy_asks() => {
                self.step = Some(Step::Tidy);
                return None;
            }
            (KeyCode::Esc, _) => return Some(self.left(true)),
            (KeyCode::Up, _) => self.chosen = self.chosen.saturating_sub(1),
            (KeyCode::Down, _) => self.chosen = (self.chosen + 1).min(last),
            (KeyCode::Home, _) => self.chosen = 0,
            (KeyCode::End, _) => self.chosen = last,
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
                Item::Rain => self.opening_rain = true,
                Item::DeleteAll if self.count > 0 && !self.asks.delete_all => {
                    self.step = Some(Step::AllSure)
                }
                Item::OlderCopies if self.info.copies > 0 => self.step = Some(Step::Copies),
                Item::SpeechModel if self.info.model.is_some() => self.step = Some(Step::Model),
                _ => {}
            },
            (KeyCode::Backspace, _) if item == Item::PinLabel => {
                self.settings.pin_label.pop();
            }
            (_, Some(c)) if item == Item::PinLabel && !typing::held(k) => {
                self.type_in(&c.to_string());
            }
            (_, Some('r' | 'R')) if !typing::held(k) && item == Item::RememberPodcasts => {
                if self.settings.remember == Some(true) {
                    self.turn_remembering();
                }
            }
            (_, Some('r' | 'R')) if !typing::held(k) => self.settings.reset(item),
            _ => {}
        }
        // Changing how fast it rains can keep what wasn't saved.
        if self.done.is_none() {
            self.done = self.settings.rain.says_kept(rains);
        }
        // Colours and the clock show at once, here too. What it does waits
        // until Options is left.
        self.settings.apply_look();
        None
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

    /// Whether Enter does something on a row, rather than ←→.
    fn action(item: Item) -> bool {
        matches!(
            item,
            Item::DeleteAll | Item::OlderCopies | Item::SpeechModel | Item::Restore
        )
    }

    fn draw(&self, f: &mut Frame) {
        let area = capped(f.area());
        let left: Vec<(&str, &str)> = match (&self.step, self.item()) {
            (Some(Step::AllType(t)), _) if t == "DELETE ALL" => vec![(ENTER, "Delete everything")],
            (Some(Step::AllType(_)), _) => vec![("A–Z", "Type DELETE ALL")],
            (Some(Step::AllSure), _) => vec![(ENTER, "Yes, go on")],
            (Some(Step::Tidy), _) => vec![(ENTER, "Delete them and leave")],
            (Some(Step::Forget), _) => vec![(ENTER, "Forget them")],
            (Some(_), _) => vec![(ENTER, "Delete")],
            (None, Item::PinLabel) => vec![("↑↓", "Choose"), ("a–z", "Type")],
            (None, Item::Restore) => vec![("↑↓", "Choose"), (ENTER, "Restore")],
            (None, Item::Podcasts) => vec![("↑↓", "Choose"), (ENTER, "Open")],
            (None, Item::Rain) => vec![("←→", "On/off"), (ENTER, "Open")],
            (None, Item::DeleteAll) => vec![("↑↓", "Choose"), (ENTER, "Delete all…")],
            (None, Item::OlderCopies | Item::SpeechModel) => {
                vec![("↑↓", "Choose"), (ENTER, "Delete")]
            }
            _ => vec![("↑↓", "Choose"), ("←→", "Change"), ("r", "Reset")],
        };
        let right = if self.step.is_some() {
            ("Esc", "Keep them")
        } else {
            ("Esc", "Done")
        };
        let mut done = look::keys(&[right], 0).spans;
        done.extend([
            Span::raw(" "),
            Span::styled("─", Style::new().fg(look::quiet())),
        ]);
        let frame = boxed("OPTIONS", None)
            .title_bottom(keys_on_edge(&left))
            .title_bottom(Line::from(done).right_aligned());
        let inner = frame.inner(area);
        f.render_widget(frame, area);
        if inner.height < 4 {
            return;
        }
        // The preview, if there's room for it and a few settings.
        let preview = PREVIEW.min((inner.height as usize).saturating_sub(10));
        // Without that room, a question before deleting takes the settings'
        // place, so nothing is deleted without saying what.
        if preview < 8 && self.step.is_some() {
            let width = inner.width.saturating_sub(2) as usize;
            let rect = Rect {
                x: inner.x + 1,
                width: inner.width.saturating_sub(2),
                ..inner
            };
            f.render_widget(Paragraph::new(self.about(width)), rect);
            return;
        }
        let mut y = inner.y + 1;
        if preview >= 8 {
            f.render_widget(
                Paragraph::new(Line::styled(
                    "  LIVE PREVIEW",
                    Style::new().fg(look::faint()),
                )),
                Rect {
                    y,
                    height: 1,
                    ..inner
                },
            );
            y += 1;
            let rect = Rect {
                x: inner.x,
                y,
                width: inner.width,
                height: preview as u16 + 2,
            };
            let width = rect.width.saturating_sub(4) as usize;
            let lines = match self.item().section() {
                // A question, wherever it was asked from.
                _ if self.step.is_some() => self.about(width),
                Some("Transcripts") if self.item() != Item::Podcasts => self.copied(width),
                Some("Transcripts") => self.about(width),
                Some("Your data") => self.about(width),
                _ if matches!(self.item(), Item::Rain | Item::RainSpeed) => self.about(width),
                _ => {
                    let mut home = Home::new();
                    home.set_settings(self.settings.clone());
                    home.show_recent(self.recent.clone());
                    home.choose_first();
                    home.page(width, preview, None, true)
                }
            };
            let block = Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(Style::new().fg(look::quiet()))
                .padding(Padding::horizontal(1));
            f.render_widget(Paragraph::new(lines).block(block), rect);
            y += rect.height + 1;
        }
        let list = Rect {
            y,
            height: (inner.y + inner.height).saturating_sub(y),
            ..inner
        };
        self.draw_list(f, list, area);
    }

    /// For Transcripts: a sample of what's copied, as the settings make it.
    fn copied(&self, width: usize) -> Vec<Line<'static>> {
        let s = &self.settings;
        let faint = Style::new().fg(look::faint());
        let words = look::text();
        let mut lines = vec![
            Line::styled(
                if s.copy {
                    "  What's copied when it's ready"
                } else {
                    "  Copied only when you press c"
                },
                faint,
            ),
            Line::default(),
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
        let tick = Style::new().fg(green());
        match self.settings.save_folder() {
            Some(_) => lines.push(Line::from(vec![
                Span::styled(concat!("  ", tick!(), " "), tick),
                Span::styled(
                    format!("Also saved to {}", self.settings.value(Item::SaveTo)),
                    faint,
                ),
            ])),
            None => lines.push(Line::default()),
        }
        lines.push(Line::styled(
            if s.here {
                "  Words from: this computer, always"
            } else {
                "  Words from: captions first, else this computer"
            },
            faint,
        ));
        lines
    }

    /// For Your data: what the setting does, and any step before deleting.
    fn about(&self, width: usize) -> Vec<Line<'static>> {
        let bold = look::text().bold();
        let faint = Style::new().fg(look::faint());
        let wrap = |s: &str, style: Style| -> Vec<Line<'static>> {
            textwrap::wrap(s, width.saturating_sub(4))
                .into_iter()
                .map(|l| Line::styled(format!("  {l}"), style))
                .collect()
        };
        let count = text::thousands(self.count);
        let mut lines = Vec::new();
        match (&self.step, self.item()) {
            (Some(Step::AllSure), _) => {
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
            (Some(Step::AllType(typed)), _) => {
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
            (Some(Step::Copies), _) => {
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
            (Some(Step::Tidy), _) => {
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
            (Some(Step::Forget), _) => {
                let question = format!("Forget {}?", self.used_podcasts());
                lines.extend(wrap(&question, Style::new().fg(AMBER).bold()));
                lines.push(Line::default());
                lines.extend(wrap(
                    "Podcasts you've added or changed stay. History stays too.",
                    look::text(),
                ));
            }
            (Some(Step::Model), _) => {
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
            (None, item) => {
                lines.push(Line::styled(format!("  {}", item.name()), bold));
                lines.push(Line::default());
                let (what, more) = match item {
                    Item::KeepHistory => (
                        format!("{count} transcripts kept on this computer."),
                        "On: each new transcript is kept, to open, search and pin later. Off: new ones aren't kept; the ones you have stay until you delete them.",
                    ),
                    Item::Podcasts => (
                        "Where Transclip looks for transcripts that podcasts publish themselves.".into(),
                        "Found automatically when you paste an episode. Open this to see them, test one or turn one off.",
                    ),
                    Item::RememberPodcasts => (
                        "Keep a list of the podcasts you use, and where each one publishes its transcripts.".into(),
                        "It's separate from History. Podcasts you add yourself are always kept.",
                    ),
                    Item::Rain => (
                        "Green code rains Transclip away as you leave it.".into(),
                        "Open this to change how it looks, play it, and save profiles of your own.",
                    ),
                    Item::RainSpeed => (
                        "How fast it rains as you leave. Higher is faster.".into(),
                        "To see it, open Rain on exit and press p.",
                    ),
                    Item::Undo => (
                        "How long you can bring back what you've just deleted in History.".into(),
                        "Leaving History before then finishes deleting it.",
                    ),
                    Item::DeleteAll => (
                        format!(
                            "{count} transcripts · {} words",
                            text::thousands(self.words)
                        ),
                        "Deletes every transcript on this computer, pinned ones too. Your settings and podcasts stay.",
                    ),
                    Item::Tidy if self.older() > 0 && self.settings.tidy != self.tidy_was => (
                        format!(
                            "{} older than this, asked about as you leave Options.",
                            match self.older() {
                                1 => "1 transcript is".to_string(),
                                n => format!("{} transcripts are", text::thousands(n)),
                            }
                        ),
                        "Then those older than this are deleted each time Transclip starts. Pinned videos are never tidied away.",
                    ),
                    Item::Tidy => (
                        "Delete transcripts older than this, each time Transclip starts.".into(),
                        "Pinned videos are never tidied away.",
                    ),
                    Item::OlderCopies => (
                        format!(
                            "{} copies that aren't a video's ⭐ default.",
                            self.info.copies
                        ),
                        "When you've done a video more than once, this keeps the copy you use and deletes the rest.",
                    ),
                    _ => (
                        self.info.model.map_or("Not downloaded.".into(), |b| {
                            format!("Parakeet · {} MB · on this computer", b / 1_000_000)
                        }),
                        "Used when a video has no captions to use. Deleting frees the space; it downloads again the next time a video needs it.",
                    ),
                };
                lines.extend(wrap(&what, look::text()));
                lines.push(Line::default());
                lines.extend(wrap(more, faint));
            }
        }
        if let Some(done) = &self.done {
            lines.push(Line::default());
            lines.extend(wrap(done, Style::new().fg(AMBER)));
        }
        lines
    }

    /// The settings, close together, scrolled to keep the one chosen in
    /// sight, with a bar on the frame's right edge saying where they are.
    fn draw_list(&self, f: &mut Frame, list: Rect, area: Rect) {
        let width = list.width as usize;
        let mut lines: Vec<Line<'static>> = Vec::new();
        let mut at = 0;
        let mut section = None;
        for (i, item) in Item::ALL.into_iter().enumerate() {
            if item.section() != section {
                if !lines.is_empty() {
                    lines.push(Line::default());
                }
                if let Some(name) = item.section() {
                    lines.push(heading(name, width));
                }
                section = item.section();
            }
            if i == self.chosen {
                at = lines.len();
            }
            lines.push(self.row(item, i == self.chosen, width));
        }
        let view = list.height as usize;
        let start = at.saturating_sub(3).min(lines.len().saturating_sub(view));
        let shown: Vec<Line<'static>> = lines.iter().skip(start).take(view).cloned().collect();
        f.render_widget(Paragraph::new(shown), list);
        look::scroll_bar(f, area, list.y, view, start, lines.len());
    }

    fn row(&self, item: Item, chosen: bool, width: usize) -> Line<'static> {
        let mark = if chosen {
            Span::styled("▌", Style::new().fg(green()))
        } else {
            Span::raw(" ")
        };
        if item == Item::Restore {
            let style = if chosen {
                picked()
            } else {
                Style::new().fg(LINK)
            };
            return banded(
                vec![
                    mark,
                    Span::raw("  "),
                    Span::styled(format!("› {}", item.name()), style),
                ],
                chosen,
                width,
            );
        }
        let name_style = if chosen { picked() } else { look::text() };
        let mut value = self.value(item);
        if item == Item::Rain {
            // A profile's name can be long, on a phone.
            value = look::cut(&value, width.saturating_sub(item.name().len() + 16));
        }
        let right: Vec<Span<'static>> = match (item, chosen) {
            (Item::PinLabel, true) => vec![
                Span::styled(value, picked()),
                Span::styled(" ", Style::new().fg(INK).bg(green())),
            ],
            (Item::PinLabel, false) if value.is_empty() => {
                vec![Span::styled("none", Style::new().fg(MUTED))]
            }
            (i, true) if Options::action(i) => vec![
                Span::styled(format!("{value}  "), Style::new().fg(MUTED)),
                Span::styled(format!("{ENTER} Delete"), picked()),
            ],
            (Item::Podcasts | Item::Rain, true) => vec![
                Span::styled(format!("{value}  "), Style::new().fg(MUTED)),
                Span::styled(format!("{ENTER} Open"), picked()),
            ],
            (_, true) => vec![
                Span::styled("‹", Style::new().fg(MUTED)),
                Span::styled(format!("  {value}  "), picked()),
                Span::styled("›", Style::new().fg(MUTED)),
            ],
            (_, false) => vec![Span::styled(value, Style::new().fg(MUTED))],
        };
        let used = 4 + item.name().len() + right.iter().map(Span::width).sum::<usize>() + 1;
        let gap = width.saturating_sub(used);
        let mut spans = vec![
            mark,
            Span::raw("   "),
            Span::styled(item.name().to_string(), name_style),
            Span::raw(" ".repeat(gap)),
        ];
        spans.extend(right);
        banded(spans, chosen, width)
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
        assert!(shown.contains("It's separate from History."));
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
        assert!(shown.contains("⏎  Forget them") || cfg!(windows), "{shown}");
        assert!(shown.contains("Esc  Keep them"));
        press(&mut o, KeyCode::Esc);
        let Some(Left::Done(settings, asks)) = press(&mut o, KeyCode::Esc) else {
            panic!("not left");
        };
        assert_eq!((settings.remember, asks), (Some(false), Asks::default()));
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

    fn type_in(o: &mut Options, words: &str) {
        for c in words.chars() {
            assert_eq!(press(o, KeyCode::Char(c)), None);
        }
    }

    fn go_to(o: &mut Options, item: Item) {
        o.chosen = Item::ALL.iter().position(|i| *i == item).unwrap();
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
        let Some(Left::Done(_, asks)) = press(&mut o, KeyCode::Esc) else {
            panic!("not left");
        };
        assert_eq!(
            asks,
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
        let Some(Left::Done(chosen, asks)) = press(&mut o, KeyCode::Esc) else {
            panic!("not left");
        };
        assert_eq!((chosen.tidy, asks.tidy), (365, false));
    }

    /// With nothing kept, the preview has made-up videos, but nothing says
    /// there are any to delete.
    #[test]
    fn the_made_up_preview_is_only_a_preview() {
        let mut o = Options::new(Settings::default(), Recent::default(), Info::default());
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
        assert!(shown.contains("On · Default  ⏎ Open"), "{shown}");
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
        assert!(screen(&o, 43, 30).contains("…  ⏎ Open"));
    }

    #[cfg(not(windows))]
    #[test]
    fn how_fast_it_rains_is_changed_here_too() {
        let mut o = options();
        go_to(&mut o, Item::RainSpeed);
        let shown = screen(&o, 43, 30);
        assert!(shown.contains("‹  105%  ›"), "{shown}");
        assert!(shown.contains("Higher is faster."), "{shown}");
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
    #[test]
    fn each_section_has_its_preview() {
        let mut o = options();
        let front = screen(&o, 80, 44);
        assert!(front.contains("LIVE PREVIEW"), "{front}");
        assert!(front.contains("Your newest video"), "{front}");
        assert!(front.contains("─ Front screen ─"), "{front}");
        go_to(&mut o, Item::Stamps);
        press(&mut o, KeyCode::Right);
        let copied = screen(&o, 80, 44);
        assert!(copied.contains("[0:00]"), "{copied}");
        assert!(copied.contains("─ Transcripts ─"), "{copied}");
        go_to(&mut o, Item::SpeechModel);
        let data = screen(&o, 80, 44);
        assert!(data.contains("5 transcripts"), "{data}");
        // Too short for a preview, the list alone, still in sight.
        let short = screen(&o, 80, 14);
        assert!(!short.contains("LIVE PREVIEW"), "{short}");
        assert!(short.contains("Speech model"), "{short}");
        // But a question before deleting is always shown.
        go_to(&mut o, Item::OlderCopies);
        press(&mut o, KeyCode::Enter);
        for h in [6, 10, 14] {
            let asked = screen(&o, 80, h);
            assert!(asked.contains("Delete the older copies?"), "{asked}");
        }
    }
}
