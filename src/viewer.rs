//! One video on the full screen: while the work goes on, a VIDEO box filling
//! in as each place the words can come from is tried; then the same box saying
//! where they came from, a scrollable TRANSCRIPT box, and the keys. c copies
//! again, s saves, q quits, and Esc goes back to the home screen if that's
//! where the video was started. A saved transcript opens on the same screen,
//! at the words that were searched for if it was found by a search.

use std::collections::VecDeque;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use ratatui::crossterm::event::{
    self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEventKind,
};
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::{DefaultTerminal, Frame};

use crate::history::Place;
use crate::icons::PLAY;
use crate::library::Kind;
use crate::look::{
    self, AMBER, BAR_REST, DIM, INK, LINK, MUTED, RED, boxed, boxed_warning, capped, cut, green,
    keys_to_fit, label_style,
};
use crate::platform::{Site, capitalised};
use crate::progress::{CROSS, SPINNER, TICK};

use crate::show::{Going, Job, JobState, Live, SourceState, Stage, StageState, Which};
use crate::transcribe::Tense;
use crate::video::{Link, Looking};
use crate::{Source, Transcript, cleanup, clipboard, made, save, text, transcribe, typing};

/// The speech model on this Mac, as the VIDEO box names it.
/// The speech model, saying less on a narrow screen, but always its language.
const MODEL: [&str; 3] = [
    "Model: NVIDIA Parakeet 0.6B, English",
    "Model: Parakeet 0.6B, English",
    "Parakeet 0.6B, English",
];

/// Under the model, when the site doesn't say what language the video is in:
/// the model makes nonsense of any but English. Shorter on a narrow screen.
fn unknown_language(site: &Site) -> [String; 2] {
    [
        format!(
            "! {} didn't say the language; the model only understands English",
            capitalised(site.called())
        ),
        "! Language not given; English-only model".into(),
    ]
}

/// And when a podcast says it's in another.
fn other_language(language: &str) -> [String; 2] {
    [
        format!("! The podcast says it's in '{language}'; the model only understands English"),
        format!("! It's in '{language}'; English-only model"),
    ]
}

/// The same, on the TRANSCRIPT box's edge, when a short screen leaves the
/// model out.
const UNKNOWN_LANGUAGE_SHORT: &str = "! language unknown";
const OTHER_LANGUAGE_SHORT: &str = "! not in English";

/// How one of the places the words can come from went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The words came from here.
    Used,
    /// Not tried, because an earlier one worked.
    NotNeeded,
    /// Gave nothing, and why in a word or two ("none", "no punctuation").
    Nothing(&'static str),
}

/// The three places the words can come from, in the order they're tried.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trail {
    pub captions: Outcome,
    pub auto: Outcome,
    pub mac: Outcome,
}

/// More about how a podcast's own transcript went, for the line under it.
#[derive(Clone, Debug, PartialEq)]
pub struct Under {
    /// The longest first. The first that fits is shown.
    pub forms: Vec<String>,
    /// Whether it's something to notice.
    pub warns: bool,
}

pub struct Options {
    pub text_only: bool,
    pub timestamps: bool,
    pub trail: Trail,
    pub under: Option<Under>,
    /// Where an episode can be watched, and one that may be found yet.
    pub videos: Vec<Link>,
    pub looking: Option<Looking>,
    /// How many seconds transcribing on this Mac took, when it did.
    pub transcribed_in: Option<f64>,
    /// Where `s` saves: the `--save` folder, or Downloads when that's None.
    pub save_dir: Option<PathBuf>,
    /// What `--save` did before the viewer opened, if it was used.
    pub saved: Option<Result<PathBuf, String>>,
    /// It was made by listening on this Mac to a video the site doesn't say
    /// the language of, so it may not be English, the only one the model knows.
    pub unknown_language: bool,
    /// The language a podcast says it's in, when it was transcribed here and
    /// that isn't English.
    pub other_language: Option<String>,
    /// It's in History, so Del can put it in the bin.
    pub kept: bool,
    /// It has a page of its own, for i to go to.
    pub info: bool,
    /// How far down it's been read, for when it's shown again.
    pub read: usize,
    /// Its audio and its video, if they're to be asked about: how big each is.
    pub offers: [Option<String>; 2],
    /// What came of keeping either, a line each, and whether it's a problem.
    pub keeping: Vec<(String, bool)>,
}

#[cfg(test)]
impl Options {
    fn for_tests() -> Options {
        Options {
            text_only: false,
            timestamps: false,
            trail: Trail {
                captions: Outcome::Used,
                auto: Outcome::NotNeeded,
                mac: Outcome::NotNeeded,
            },
            under: None,
            videos: Vec::new(),
            looking: None,
            transcribed_in: None,
            save_dir: None,
            saved: None,
            unknown_language: false,
            other_language: None,
            kept: false,
            info: false,
            read: 0,
            offers: [None, None],
            keeping: Vec::new(),
        }
    }
}

/// A saved transcript, rather than one that's just been made.
#[derive(Clone)]
pub struct FromHistory {
    /// When it was made.
    pub when: String,
    /// The speech model that made it, if one did.
    pub model: Option<String>,
    pub matches: Option<Matches>,
}

/// What was searched for, and where it is.
#[derive(Clone)]
pub struct Matches {
    pub said: String,
    /// Which block, and which part of its text.
    pub at: Vec<(usize, Range<usize>)>,
}

struct App<'a> {
    t: &'a Transcript,
    opts: Options,
    from_history: Option<FromHistory>,
    /// Which match was gone to last.
    at_match: usize,
    /// Whether to go to it once it's known where on the screen that is.
    go_to_match: bool,
    /// It hasn't been scrolled away from since.
    on_match: bool,
    /// Which of the videos is chosen, while they're shown.
    video: Option<usize>,
    /// What came of copying one's link.
    link_copied: Option<(String, Color)>,
    /// A link was copied last, not the transcript.
    link_last: bool,
    scroll: usize,
    wrapped_for: u16,
    lines: Vec<Wrapped>,
    page: usize,
    status: (String, Color),
    /// Whether it's been copied, by itself or with `c`.
    copied: bool,
    /// Saved with `s` while the viewer was open.
    saved_here: Option<PathBuf>,
    /// Whether there's a home screen for Esc to go back to.
    has_home: bool,
}

/// A line of the transcript, as it's wrapped for the screen.
#[derive(Default)]
struct Wrapped {
    words: String,
    /// A chapter's heading, which is bold.
    heading: bool,
    /// The parts that match what was searched for, and which match each is.
    lit: Vec<(Range<usize>, usize)>,
}

impl Wrapped {
    fn line(&self, at_match: usize) -> Line<'_> {
        let mut spans = Vec::new();
        let mut at = 0;
        for (part, which) in &self.lit {
            spans.push(Span::raw(&self.words[at..part.start]));
            let style = if *which == at_match {
                Style::new().fg(INK).bg(AMBER)
            } else {
                Style::new().fg(AMBER)
            };
            spans.push(Span::styled(&self.words[part.clone()], style.bold()));
            at = part.end;
        }
        spans.push(Span::raw(&self.words[at..]));
        let line = Line::from(spans);
        if self.heading { line.bold() } else { line }
    }
}

impl App<'_> {
    fn rewrap(&mut self, width: u16) {
        if width == self.wrapped_for {
            return;
        }
        self.wrapped_for = width;
        self.lines.clear();
        // Where the match gone to is has changed. It stays in view, unless it
        // has been scrolled away from.
        self.go_to_match |= self.on_match;
        let w = width.max(1) as usize;
        let matches = self.from_history.as_ref().and_then(|h| h.matches.as_ref());
        let matches = matches.map_or(&[][..], |m| &m.at);
        for (i, b) in self.t.blocks.iter().enumerate() {
            if i > 0 {
                self.lines.push(Wrapped::default());
            }
            let (before, heading) = match b {
                text::Block::Para { start, .. } if self.opts.timestamps => {
                    (format!("[{}] ", text::clock(f64::from(*start))), false)
                }
                text::Block::Para { .. } => (String::new(), false),
                text::Block::Heading(_) => (String::new(), true),
            };
            // They're in order, so this block's are together.
            let from = matches.partition_point(|(block, _)| *block < i);
            let to = matches.partition_point(|(block, _)| *block <= i);
            let here = &matches[from..to];
            let s = before.clone() + b.words();
            // Each line is the next part of it, with the space between left
            // out.
            let mut done = 0;
            let lines = textwrap::wrap(&s, w)
                .into_iter()
                .flat_map(|l| fitting(&l, w));
            for line in lines {
                let at = done + s[done..].find(line.as_str()).unwrap_or(0);
                let end = at + line.len();
                let lit = here
                    .iter()
                    .enumerate()
                    .filter_map(|(which, (_, part))| {
                        let start = (part.start + before.len()).max(at);
                        let stop = (part.end + before.len()).min(end);
                        (start < stop).then(|| (start - at..stop - at, from + which))
                    })
                    .collect();
                self.lines.push(Wrapped {
                    words: line,
                    heading,
                    lit,
                });
                done = end.min(s.len());
            }
        }
    }

    fn matches(&self) -> Option<&Matches> {
        let matches = self.from_history.as_ref()?.matches.as_ref()?;
        (!matches.at.is_empty()).then_some(matches)
    }

    fn next_match(&mut self) {
        if let Some(n) = self.matches().map(|m| m.at.len()) {
            self.at_match = (self.at_match + 1) % n;
            self.go_to_match = true;
        }
    }

    /// Put the match gone to last a little way down the screen, so that what
    /// comes before it can be read too.
    fn scroll_to_match(&mut self) {
        let which = self.at_match;
        let here = |l: &Wrapped| l.lit.iter().any(|(_, w)| *w == which);
        if let Some(line) = self.lines.iter().position(here) {
            self.on_match = true;
            self.scroll = line.saturating_sub(self.page / 4).min(self.max_scroll());
        }
    }

    /// Whether this puts it in the bin. `alone`: not part of a paste.
    fn deletes(&self, k: &KeyEvent, alone: bool) -> bool {
        self.opts.kept
            && match k.code {
                KeyCode::Delete | KeyCode::Backspace => true,
                KeyCode::Char('x' | 'X') => alone && !typing::held(k),
                _ => false,
            }
    }

    fn save(&mut self) {
        let already = match &self.opts.saved {
            Some(Ok(p)) => Some(p.clone()),
            _ => self.saved_here.clone(),
        };
        if let Some(p) = already {
            self.status = (
                format!("{TICK} Already saved to {}", save::display(&p)),
                green(),
            );
            return;
        }
        let dir = self.opts.save_dir.clone().unwrap_or_else(save::default_dir);
        let text = self.t.clipboard_text(false, self.opts.timestamps);
        self.status =
            match save::ready(dir, false).and_then(|d| save::write(&d, &self.t.title, &text)) {
                Ok(p) => {
                    let s = (format!("{TICK} Saved to {}", save::display(&p)), green());
                    self.saved_here = Some(p);
                    s
                }
                Err(e) => (format!("{CROSS} Couldn't save: {e:#}"), RED),
            };
    }

    /// Add the video that was being looked for, if it's been found. It's the
    /// one that's been checked, so it goes first.
    fn see_video(&mut self) {
        if let Some(link) = self.opts.looking.as_mut().and_then(Looking::found) {
            self.opts.videos.insert(0, link);
            self.video = self.video.map(|chosen| chosen + 1);
        }
    }

    fn choose_video(&mut self, from: usize, to: usize) {
        self.video = Some(to);
        // What was copied was the other's.
        if from != to {
            self.link_copied = None;
        }
    }

    /// A key while the videos are shown. Says how it leaves the whole screen,
    /// if it does.
    fn video_key(&mut self, k: &KeyEvent, chosen: usize) -> Option<Left> {
        match k.code {
            _ if is_ctrl_c(k) => return Some(Left::Quit),
            KeyCode::Char('q') => return Some(Left::Quit),
            KeyCode::Esc | KeyCode::Backspace | KeyCode::Char('v') => self.video = None,
            KeyCode::Down | KeyCode::Char('j') => {
                self.choose_video(chosen, (chosen + 1).min(self.opts.videos.len() - 1));
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.choose_video(chosen, chosen.saturating_sub(1));
            }
            KeyCode::Enter | KeyCode::Char('c') => {
                let copied = clipboard::copy(&self.opts.videos[chosen].url);
                self.link_copied = Some(match copied {
                    Ok(()) => {
                        self.link_last = true;
                        // It's no longer the transcript that's there.
                        let now = format!("{TICK} Link copied. Press c to copy the transcript");
                        self.status = (now, green());
                        (format!("{TICK} Link copied to your clipboard"), green())
                    }
                    Err(e) => (format!("{CROSS} Couldn't copy: {e}"), RED),
                });
            }
            _ => {}
        }
        None
    }

    fn max_scroll(&self) -> usize {
        self.lines.len().saturating_sub(self.page.max(1))
    }

    fn scroll_by(&mut self, delta: isize) {
        self.on_match = false;
        let next = self.scroll as isize + delta;
        self.scroll = next.clamp(0, self.max_scroll() as isize) as usize;
    }

    fn copy(&mut self) {
        let text = self
            .t
            .clipboard_text(self.opts.text_only, self.opts.timestamps);
        let chars = text.chars().count();
        let copied = clipboard::copy(&text);
        self.status = match &copied {
            Ok(()) => (
                format!(
                    "{TICK} {} ({} characters)",
                    copied_words(self.copied),
                    text::thousands(chars)
                ),
                green(),
            ),
            Err(e) => (format!("{CROSS} Couldn't copy: {e}"), RED),
        };
        self.copied |= copied.is_ok();
        self.link_last &= copied.is_err();
    }
}

/// `line` as it is, or in several if it would be drawn wider than `width`:
/// textwrap takes some emoji (❤️, 1️⃣) for half as wide as they're drawn.
fn fitting(line: &str, width: usize) -> Vec<String> {
    let mut lines = vec![line.to_string()];
    for narrower in (1..width).rev() {
        if lines
            .iter()
            .all(|l| Line::from(l.as_str()).width() <= width)
        {
            break;
        }
        lines = textwrap::wrap(line, narrower)
            .into_iter()
            .map(|l| l.into_owned())
            .collect();
    }
    lines
}

/// What's said of copying with `c`, by whether it's been copied `before`.
fn copied_words(before: bool) -> &'static str {
    if before {
        "Copied again"
    } else {
        "Copied to your clipboard"
    }
}

/// How the work on one video ended.
pub enum Worked<T> {
    Done(T),
    Failed(anyhow::Error),
    /// Stopped, to go back to the home screen. Nothing is left of it.
    Stopped,
}

/// How the finished screen was left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Left {
    Back,
    /// It's to go in the bin.
    Deleted,
    /// Its audio or its video is to be kept, and then it's shown again.
    Keep(Kind),
    /// Its own page is wanted, and then it's shown again.
    Info,
    Quit,
}

/// A program that can't be made to stop isn't waited for any longer than this.
const IMMOVABLE: Duration = Duration::from_secs(6);
/// How often to see which programs the work has started.
const SEE_PROGRAMS: Duration = Duration::from_secs(1);

/// Where a video was started from: nowhere, with `transclip <link>`.
#[derive(Clone, Default)]
pub struct Start<'a> {
    /// The home screen, which Esc goes back to.
    pub home: bool,
    /// What to leave in the terminal about the videos before this one, if the
    /// run ends here.
    pub earlier: &'a str,
    /// A key pressed there that was meant for the video.
    pub pressed: Option<Event>,
}

/// Do `work` with the live screen showing how it's going. q and Ctrl-C stop
/// the whole run, as Ctrl-C does anywhere. Esc does too, unless there's a home
/// screen to go back to: then only the work stops, and this returns once it
/// has.
pub fn work<T: Send>(
    terminal: &mut DefaultTerminal,
    live: &Mutex<Live>,
    start: Start,
    work: impl FnOnce() -> Result<T> + Send,
) -> Result<Worked<T>> {
    let Start {
        home: has_home,
        earlier,
        mut pressed,
    } = start;
    let done = std::thread::scope(|s| {
        let worker = std::thread::Builder::new()
            .spawn_scoped(s, work)
            .map_err(|e| anyhow!("couldn't start working: {e}"))?;
        let started = Instant::now();
        let frame = |terminal: &mut DefaultTerminal| {
            let now = live.lock().unwrap_or_else(PoisonError::into_inner).clone();
            let tick = (started.elapsed().as_millis() / 100) as usize;
            let _ = cleanup::draw(terminal, |f| draw_working(f, &now, tick, has_home));
        };
        let mut stopping: Option<Instant> = None;
        let mut seen = started;
        loop {
            frame(terminal);
            // The work can end before every program it started has.
            let mut running = false;
            if let Some(since) = stopping {
                let waited = since.elapsed();
                running = cleanup::stop_programs(waited > cleanup::STUBBORN) && waited < IMMOVABLE;
            } else if seen.elapsed() > SEE_PROGRAMS {
                cleanup::see_programs();
                seen = Instant::now();
            }
            // A key that came before it began is seen to first.
            if worker.is_finished() && !running && pressed.is_none() {
                break;
            }
            let event = match pressed.take() {
                Some(event) => event,
                None if event::poll(Duration::from_millis(100)).unwrap_or(false) => {
                    let Ok(event) = typing::read() else {
                        continue;
                    };
                    event
                }
                None => continue,
            };
            for event in typing::arrived(event, &mut typing::right_behind) {
                let Event::Key(k) = event else {
                    continue;
                };
                // With History off, what's ready is only here, and quitting would
                // lose it: it's stopped first, and shown.
                let loose = live.lock().unwrap_or_else(PoisonError::into_inner).loose;
                match working_key(&k, has_home) {
                    WorkingKey::Quit if !loose || is_ctrl_c(&k) => {
                        // The work reports each step here, so holding this
                        // makes it wait at its next step rather than start
                        // something new.
                        let _hold = live.lock().unwrap_or_else(PoisonError::into_inner);
                        // Stopping begins first, so nothing is saved once
                        // "Stopped." is said (audit B1).
                        cleanup::stop_after(|| {
                            cleanup::close_screen();
                            eprint!("{earlier}Stopped.");
                            if stopping.is_some() {
                                // These were asked already.
                                cleanup::stop_programs(true);
                            }
                            // One that's paid for goes on without this.
                            if let Some(later) = crate::paid::quitting() {
                                eprint!("\n{later}");
                            }
                        });
                    }
                    WorkingKey::Quit | WorkingKey::Back => {
                        let mut live = live.lock().unwrap_or_else(PoisonError::into_inner);
                        if live.going == Going::Yes {
                            live.going = Going::Stopping;
                            stopping = Some(Instant::now());
                        }
                    }
                    WorkingKey::Other => {}
                }
            }
        }
        // Once more, for how the work left it (copying under way).
        frame(terminal);
        worker
            .join()
            .map_err(|_| anyhow!("Transclip stopped unexpectedly"))
    })?;
    let going = live.lock().unwrap_or_else(PoisonError::into_inner).going;
    if going == Going::Stopping {
        cleanup::stopped_one();
        return Ok(Worked::Stopped);
    }
    Ok(match done {
        Ok(got) => Worked::Done(got),
        Err(e) => Worked::Failed(e),
    })
}

#[derive(Debug, PartialEq, Eq)]
enum WorkingKey {
    /// Stop everything and leave.
    Quit,
    /// Stop this video and go back to the home screen.
    Back,
    Other,
}

fn working_key(k: &KeyEvent, has_home: bool) -> WorkingKey {
    if k.kind != KeyEventKind::Press {
        return WorkingKey::Other;
    }
    if is_ctrl_c(k) {
        return WorkingKey::Quit;
    }
    match k.code {
        KeyCode::Char('q') => WorkingKey::Quit,
        KeyCode::Esc | KeyCode::Backspace if has_home => WorkingKey::Back,
        KeyCode::Esc | KeyCode::Backspace => WorkingKey::Quit,
        _ => WorkingKey::Other,
    }
}

pub fn is_ctrl_c(k: &KeyEvent) -> bool {
    k.modifiers.contains(KeyModifiers::CONTROL) && k.code == KeyCode::Char('c')
}

/// How the finished screen went.
pub struct Shown {
    pub left: Left,
    /// Where the transcript was saved with `s`, if it was.
    pub saved: Option<PathBuf>,
    /// The last thing copied was the link to a video.
    pub link_copied: bool,
    /// To show it again with.
    pub opts: Options,
}

/// The finished screen, until it's left: by q, or by Esc, which goes back to
/// the home screen if there is one (`has_home`). `copied`: None if auto-copy
/// was turned off, otherwise whether it worked. Returns how it was left, and
/// where the transcript was saved with `s`, if it was.
pub fn finished(
    terminal: &mut DefaultTerminal,
    t: &Transcript,
    copied: Option<bool>,
    opts: Options,
    from_history: Option<FromHistory>,
    has_home: bool,
) -> Result<Shown> {
    let status = said_when_finished(copied, &opts.saved);
    let read = opts.read;
    let mut app = App {
        t,
        opts,
        from_history,
        at_match: 0,
        go_to_match: read == 0,
        on_match: false,
        video: None,
        link_copied: None,
        link_last: false,
        scroll: read,
        wrapped_for: 0,
        lines: Vec::new(),
        page: 1,
        status,
        copied: copied == Some(true),
        saved_here: None,
        has_home,
    };
    let left = event_loop(terminal, &mut app)?;
    app.opts.read = app.scroll;
    Ok(Shown {
        left,
        saved: app.saved_here,
        link_copied: app.link_last,
        opts: app.opts,
    })
}

/// What's said first on the finished screen: whether it was copied, and
/// saved, with neither left out when both went wrong.
fn said_when_finished(
    copied: Option<bool>,
    saved: &Option<Result<PathBuf, String>>,
) -> (String, Color) {
    match (copied, saved) {
        (Some(false), Some(Err(e))) => (
            format!("{CROSS} Couldn't copy (press c to try again) or save: {e}"),
            RED,
        ),
        (_, Some(Err(e))) => (format!("{CROSS} Couldn't save: {e}"), RED),
        (copied, saved) => {
            let (words, colour) = match copied {
                Some(true) => (format!("{TICK} Copied to your clipboard"), green()),
                Some(false) => ("! Couldn't copy. Press c to try again".to_string(), AMBER),
                None => ("Press c to copy".to_string(), MUTED),
            };
            match saved {
                Some(Ok(p)) => (format!("{words}, saved to {}", save::display(p)), colour),
                _ => (words, colour),
            }
        }
    }
}

fn event_loop(terminal: &mut DefaultTerminal, app: &mut App) -> Result<Left> {
    let mut waiting = VecDeque::new();
    loop {
        app.see_video();
        cleanup::draw(terminal, |f| draw(f, app))?;
        let (event, alone) = match waiting.pop_front() {
            Some(event) => event,
            None if event::poll(Duration::from_millis(500))? => {
                let first = typing::read()?;
                waiting.extend(typing::arrived_alone(first, &mut typing::right_behind));
                continue;
            }
            None => continue,
        };
        let page = app.page.saturating_sub(2).max(1) as isize;
        match event {
            Event::Key(k) if k.kind == KeyEventKind::Press && app.video.is_some() => {
                let chosen = app.video.unwrap_or(0);
                if let Some(left) = app.video_key(&k, chosen) {
                    return Ok(left);
                }
            }
            Event::Key(k) if k.kind == KeyEventKind::Press => {
                // If it's held down, the list behind this has to know.
                typing::repeats(&k);
                if app.deletes(&k, alone) {
                    return Ok(Left::Deleted);
                }
                if let Some(left) = leaving(&k, app.has_home) {
                    return Ok(left);
                }
                match k.code {
                    KeyCode::Char('c') => app.copy(),
                    KeyCode::Char('s') => app.save(),
                    KeyCode::Char('n') => app.next_match(),
                    KeyCode::Char('a' | 'A') if alone && app.opts.offers[0].is_some() => {
                        return Ok(Left::Keep(Kind::Audio));
                    }
                    KeyCode::Char('v' | 'V') if alone && app.opts.offers[1].is_some() => {
                        return Ok(Left::Keep(Kind::Video));
                    }
                    KeyCode::Char('i' | 'I') if alone && app.opts.info => {
                        return Ok(Left::Info);
                    }
                    KeyCode::Char('v') if !app.opts.videos.is_empty() => {
                        app.video = Some(0);
                        app.link_copied = None;
                    }
                    KeyCode::Down | KeyCode::Char('j') => app.scroll_by(1),
                    KeyCode::Up | KeyCode::Char('k') => app.scroll_by(-1),
                    KeyCode::PageDown | KeyCode::Char(' ') | KeyCode::Char('f') => {
                        app.scroll_by(page)
                    }
                    KeyCode::PageUp | KeyCode::Char('b') => app.scroll_by(-page),
                    KeyCode::Home | KeyCode::Char('g') => app.scroll_by(isize::MIN / 2),
                    KeyCode::End | KeyCode::Char('G') => app.scroll_by(isize::MAX / 2),
                    _ => {}
                }
            }
            // Not the transcript, unseen behind the videos.
            Event::Mouse(_) if app.video.is_some() => {}
            Event::Mouse(m) => match m.kind {
                MouseEventKind::ScrollDown => app.scroll_by(3),
                MouseEventKind::ScrollUp => app.scroll_by(-3),
                _ => {}
            },
            _ => {}
        }
    }
}

/// How this key leaves the finished screen, if it does.
fn leaving(k: &KeyEvent, has_home: bool) -> Option<Left> {
    if is_ctrl_c(k) {
        return Some(Left::Quit);
    }
    match k.code {
        KeyCode::Char('q') => Some(Left::Quit),
        KeyCode::Esc | KeyCode::Backspace if has_home => Some(Left::Back),
        KeyCode::Esc | KeyCode::Backspace => Some(Left::Quit),
        _ => None,
    }
}

/// One of the three places: number, mark, name, and how it went on the
/// right. On a narrow screen how it went moves to its own line underneath;
/// `keep` is the room it keeps for how it went (see `spread`).
fn source_row(
    n: u8,
    name: &str,
    outcome: Outcome,
    width: usize,
    keep: usize,
) -> Vec<Line<'static>> {
    let (mark, right, style) = match outcome {
        Outcome::Used => (
            TICK,
            Span::styled(" USED ", label_style()),
            Style::new().add_modifier(Modifier::BOLD),
        ),
        Outcome::NotNeeded => ("–", Span::raw("not needed"), Style::new().fg(MUTED)),
        Outcome::Nothing(why) => (CROSS, Span::raw(why), Style::new().fg(MUTED)),
    };
    spread(format!("{n} {mark} {name}"), right, style, width, keep)
}

/// The site, the channel and the video's length, under the title, on one
/// line if they fit. A long channel name would push the length off the end,
/// so then they get a line each, the site and the channel together if they
/// fit.
fn details_lines(
    site: &Site,
    channel: Option<&str>,
    duration: Option<f64>,
    width: usize,
) -> Vec<Line<'static>> {
    let fits = |s: &str| textwrap::core::display_width(s) <= width;
    let length = duration.map(text::clock);
    // "Made from 3 files" says that it's theirs.
    let name = (*site != Site::Own || channel.is_none()).then(|| site.name());
    let mut details: Vec<String> = [name, channel, length.as_deref()]
        .into_iter()
        .flatten()
        .map(str::to_string)
        .collect();
    let joined = details.join(" · ");
    if fits(&joined) {
        details = vec![joined];
    } else if let (Some(name), Some(channel)) = (name, channel) {
        let together = format!("{name} · {channel}");
        if fits(&together) {
            details = [Some(together), length].into_iter().flatten().collect();
        }
    }
    details
        .iter()
        .flat_map(|d| textwrap::wrap(d, width))
        .map(|l| Line::from(l.into_owned()).fg(MUTED))
        .collect()
}

/// The most room a source row's result needs while the work goes on
/// ("no punctuation", "couldn't fetch"), so a row that has to split on a
/// narrow screen does so from the start, and the box keeps its size.
const RESULT_ROOM: usize = 14;

/// `left` at the left and `right` at the right edge, or on the line
/// underneath when they won't fit side by side, keeping at least `keep`
/// columns for `right`.
fn spread(
    left: String,
    right: Span<'static>,
    style: Style,
    width: usize,
    keep: usize,
) -> Vec<Line<'static>> {
    let left = Span::raw(left);
    let room = width.saturating_sub(left.width() + right.width().max(keep));
    if room >= 1 {
        let room = width.saturating_sub(left.width() + right.width());
        return vec![Line::from(vec![left, Span::raw(" ".repeat(room)), right]).style(style)];
    }
    // The name wraps too, so nothing on the end of it (the language) is cut
    // off on a very narrow screen.
    let wrap = textwrap::Options::new(width.max(8)).subsequent_indent("    ");
    let mut out: Vec<Line<'static>> = textwrap::wrap(&left.content, wrap)
        .into_iter()
        .map(|l| Line::from(l.into_owned()).style(style))
        .collect();
    let pad = width.saturating_sub(right.width()).max(4);
    out.push(Line::from(vec![Span::raw(" ".repeat(pad)), right]).style(style));
    out
}

/// How a stage that's working is getting on, from the most said to the
/// least, so the most that fits can be shown on one line.
fn working_details(share: Option<f64>, detail: &str) -> Vec<Vec<Span<'static>>> {
    let short = detail.split(" · ").next().unwrap_or("");
    let words = |d: &str| {
        if d.is_empty() {
            vec![]
        } else {
            vec![Span::raw(format!(" {d}"))]
        }
    };
    let Some(share) = share else {
        return vec![words(detail), words(short), vec![]];
    };
    let n = (share.clamp(0.0, 1.0) * 10.0).round() as usize;
    let bar = vec![
        Span::styled("█".repeat(n), Style::new().fg(green())),
        Span::styled("░".repeat(10 - n), Style::new().fg(BAR_REST)),
    ];
    let pct = Span::raw(format!("{:>4}%", (share * 100.0).round() as u32));
    let with = |extra: Vec<Span<'static>>| {
        let mut v = bar.clone();
        v.push(pct.clone());
        v.extend(extra);
        v
    };
    vec![
        with(words(detail)),
        with(words(short)),
        with(vec![]),
        vec![pct.clone()],
        vec![],
    ]
}

/// One stage of listening on this Mac. Always one line, so the box doesn't
/// change size as the stages go by: what's said on the right shrinks to fit.
fn stage_row(stage: Stage, state: &StageState, width: usize) -> Line<'static> {
    let [todo, doing, did] = stage.words();
    let (mark, label, style, choices) = match state {
        StageState::Waiting => ("○", todo, Style::new().fg(DIM), vec![vec![]]),
        StageState::Working { share, detail } => (
            "▸",
            doing,
            Style::new().add_modifier(Modifier::BOLD),
            working_details(*share, detail),
        ),
        StageState::Done(d) if d.is_empty() => (TICK, did, Style::new(), vec![vec![]]),
        StageState::Done(d) => (
            TICK,
            did,
            Style::new(),
            vec![
                vec![Span::styled(d.clone(), Style::new().fg(MUTED))],
                vec![],
            ],
        ),
    };
    let left = Span::raw(format!("    {mark} {label}"));
    let room = width.saturating_sub(left.width() + 1);
    let right = choices
        .into_iter()
        .find(|c| c.iter().map(Span::width).sum::<usize>() <= room)
        .unwrap_or_default();
    let pad = width.saturating_sub(left.width() + right.iter().map(Span::width).sum::<usize>());
    let mut spans = vec![left, Span::raw(" ".repeat(pad))];
    spans.extend(right);
    Line::from(spans).style(style)
}

/// The VIDEO box while the work goes on. One spinner at a time: on the title
/// while the video is looked up, then on the place being tried. On
/// "Transcribing locally" it stays put while its stages tick by, the one being
/// worked on marked ▸. `compact` leaves out the extras on a short screen.
fn working_lines(live: &Live, width: usize, tick: usize, compact: bool) -> Vec<Line<'static>> {
    let spin = SPINNER[tick % SPINNER.len()];
    // The title and the channel get a line each, cut short if need be (the
    // finished screen shows them whole), so the box doesn't change size when
    // they arrive.
    let title = match &live.title {
        Some(title) => cut(title, width),
        None => format!("{spin} Looking up the {}…", live.site.noun()),
    };
    let mut out: Vec<Line<'static>> = vec![Line::from(title).bold()];
    if !compact {
        let length = live.duration.map(text::clock);
        let from = live.title.as_ref().map(|_| live.site.name());
        let channel = match (from, &live.channel) {
            (Some(site), Some(c)) => Some(format!("{site} · {c}")),
            (Some(site), None) => Some(site.to_string()),
            (None, _) => None,
        };
        let details = match (channel, length) {
            (Some(c), Some(l)) => {
                let room = width.saturating_sub(textwrap::core::display_width(&l) + 3);
                format!("{} · {l}", cut(&c, room))
            }
            (Some(c), None) => cut(&c, width),
            (None, Some(l)) => l,
            (None, None) => String::new(),
        };
        out.push(Line::from(details).fg(MUTED));
        out.push(Line::default());
    }
    let label = match live.keeping {
        Some(Kind::Audio) => " GETTING THE AUDIO ",
        Some(Kind::Video) => " GETTING THE VIDEO ",
        None => " CREATING THE TRANSCRIPT ",
    };
    out.push(Line::from(Span::styled(label, label_style())));

    let total = live.stages.len();
    let step = live
        .stages
        .iter()
        .position(|(_, s)| !matches!(s, StageState::Done(_)))
        .map_or(total, |i| i + 1);
    let auto = capitalised(&live.site.automatic_transcript());
    let online = live.stages.iter().any(|(s, _)| *s == Stage::Online);
    let tense = match &live.sources[Which::Mac as usize] {
        SourceState::Checking => Tense::Now,
        SourceState::Done(Outcome::Used) => Tense::Done,
        _ => Tense::Ahead,
    };
    let here = match (online, tense) {
        (false, tense) => transcribe::locally(tense),
        (true, Tense::Done) => "Transcribed by ElevenLabs",
        (true, _) => "Transcribing with ElevenLabs",
    };
    let own = capitalised(live.site.own_words());
    let places = match live.keeping {
        Some(_) => &[][..],
        None => live.site.places(),
    };
    if live.keeping.is_some() {
        for (stage, state) in &live.stages {
            out.push(stage_row(*stage, state, width));
        }
    }
    for (n, place) in (1..).zip(places) {
        let name = match place {
            Place::Captions => &own,
            Place::Auto => &auto,
            Place::Here => here,
        };
        let state = &live.sources[*place as usize];
        out.extend(match state {
            SourceState::Done(outcome) => source_row(n, name, *outcome, width, RESULT_ROOM),
            SourceState::Waiting => spread(
                format!("{n} ○ {name}"),
                Span::raw(match place {
                    Place::Here => "if needed",
                    _ => "waiting",
                }),
                Style::new().fg(DIM),
                width,
                RESULT_ROOM,
            ),
            SourceState::Checking => {
                let right = if *place == Place::Here && total > 0 {
                    format!("step {step} of {total}")
                } else {
                    "checking…".to_string()
                };
                spread(
                    format!("{n} {spin} {name}"),
                    Span::raw(right),
                    Style::new().add_modifier(Modifier::BOLD),
                    width,
                    RESULT_ROOM,
                )
            }
        });
        if *place == Place::Captions && matches!(state, SourceState::Done(_)) && !compact {
            out.extend(under_lines(live.under.as_ref(), width));
        }
    }
    if !live.stages.is_empty() {
        if !compact {
            const PAID: [&str; 2] = [
                "Once it's sent it's paid for, so it carries on if you leave.",
                "Once sent, it carries on if you leave.",
            ];
            out.extend(match online {
                true => indented(&PAID, width),
                false => indented(&MODEL, width),
            });
        }
        out.extend(live.stages.iter().map(|(s, st)| stage_row(*s, st, width)));
    }
    out
}

/// A line under a source, set in: the first of `forms` that fits, or the last
/// on as many lines as it takes, so that none of it is cut off.
fn indented(forms: &[&str], width: usize) -> Vec<Line<'static>> {
    const INDENT: &str = "    ";
    let room = width.saturating_sub(INDENT.len()).max(1);
    let fits = |form: &&&str| textwrap::core::display_width(form) <= room;
    let form = forms.iter().find(fits).or(forms.last());
    form.map_or_else(Vec::new, |form| textwrap::wrap(form, room))
        .into_iter()
        .map(|l| Line::from(format!("{INDENT}{l}")).fg(MUTED))
        .collect()
}

/// The line under a podcast's own transcript.
fn under_lines(under: Option<&Under>, width: usize) -> Vec<Line<'static>> {
    under.map_or_else(Vec::new, |under| {
        let colour = if under.warns { AMBER } else { MUTED };
        let forms: Vec<&str> = under.forms.iter().map(String::as_str).collect();
        let lines = indented(&forms, width);
        lines.into_iter().map(|l| l.fg(colour)).collect()
    })
}

/// What the box about it is headed: "VIDEO" or "EPISODE".
fn box_name(site: &Site) -> String {
    site.noun().to_uppercase()
}

/// The live screen: the VIDEO box filling in, with the keys just under it.
/// The TRANSCRIPT box comes with the transcript.
fn draw_working(f: &mut Frame, live: &Live, tick: usize, has_home: bool) {
    if !live.jobs.is_empty() || live.reading > 0 {
        return draw_several(f, live, tick);
    }
    let area = capped(f.area());
    let width = area.width.saturating_sub(4).max(10) as usize;
    let mut video = working_lines(live, width, tick, false);
    if video.len() as u16 + 2 + 1 > area.height {
        video = working_lines(live, width, tick, true);
    }
    let [video_area, keys_area, _] = Layout::vertical([
        Constraint::Length(video.len() as u16 + 2),
        Constraint::Length(1),
        Constraint::Min(0),
    ])
    .areas(area);
    f.render_widget(
        Paragraph::new(video).block(boxed(&box_name(&live.site), None)),
        video_area,
    );
    let keys = if live.going == Going::Stopping {
        Line::from(" Stopping…").fg(MUTED)
    } else {
        working_keys(keys_area.width as usize, has_home)
    };
    f.render_widget(Paragraph::new(keys), keys_area);
}

/// The same, for several things or files.
fn draw_several(f: &mut Frame, live: &Live, tick: usize) {
    let area = look::above_keys(capped(f.area()));
    let (width, room) = (
        area.width.saturating_sub(4) as usize,
        area.height.saturating_sub(2) as usize,
    );
    let spin = SPINNER[tick % SPINNER.len()];
    let stopping = live.going == Going::Stopping;
    let (label, note, lines) = match live.reading {
        0 => {
            let done = |j: &&Job| matches!(j.state, JobState::Done(_) | JobState::Failed(_));
            let (n, all) = (live.jobs.iter().filter(done).count(), live.jobs.len());
            let sent = live.stages.iter().any(|(s, _)| *s == Stage::Online);
            (
                "Making",
                Some(format!("{} of {all}", (n + 1).min(all))),
                made::making(&live.jobs, spin, stopping, sent, !live.loose, (width, room)),
            )
        }
        n => {
            let (label, words) = match n {
                1 => ("Your file", "Looking at it…".to_string()),
                n => ("Your files", format!("Looking at {n} files…")),
            };
            let line = Line::from(format!("  {spin} {words}")).fg(MUTED);
            (label, None, vec![Line::default(), line, Line::default()])
        }
    };
    let frame = look::boxed(label, note);
    let frame = look::edges(f, area, frame, &[], look::STOP);
    f.render_widget(Paragraph::new(lines).block(frame), area);
}

/// The live screen's keys, saying less on a narrow screen.
fn working_keys(width: usize, has_home: bool) -> Line<'static> {
    let quit: &[(&str, &str)] = &[("q", "Stop and quit")];
    if !has_home {
        return keys_to_fit(&[quit, &[("q", "Quit")]], width);
    }
    keys_to_fit(
        &[
            &[("Esc", "Stop and go back"), ("q", "Stop and quit")],
            &[("Esc", "Back"), ("q", "Quit")],
            &[("q", "Quit")],
        ],
        width,
    )
}

/// How much the VIDEO box shows, so a short screen still has room to read.
#[derive(Clone, Copy, PartialEq)]
enum Fit {
    /// Everything.
    Full,
    /// All but that there's a video, which the keys say too.
    Most,
    /// Just the title, the heading, the source that was used and the status.
    Short,
    /// As Short, without the heading.
    Tiny,
}

/// The VIDEO box's lines.
fn video_lines(app: &App, width: usize, fit: Fit) -> Vec<Line<'static>> {
    let compact = !matches!(fit, Fit::Full | Fit::Most);
    let t = app.t;
    let trail = app.opts.trail;
    let mut out: Vec<Line<'static>> = textwrap::wrap(&t.title, width)
        .into_iter()
        .take(if compact { 1 } else { 2 })
        .map(|l| Line::from(l.into_owned()).bold())
        .collect();
    let history = app.from_history.as_ref();
    let site = crate::show::site_of(&t.url);
    if !compact {
        out.extend(details_lines(
            &site,
            t.channel.as_deref(),
            t.duration,
            width,
        ));
        if let Some(history) = history {
            let words = format!("From your history: {}", history.when);
            out.extend(
                textwrap::wrap(&words, width)
                    .into_iter()
                    .map(|l| Line::from(l.into_owned()).fg(MUTED)),
            );
        }
        out.push(Line::default());
    }

    let heading = if trail.mac == Outcome::Used {
        "CREATED USING"
    } else {
        "TRANSCRIPTION TAKEN FROM"
    };
    if fit != Fit::Tiny {
        out.push(Line::from(Span::styled(
            format!(" {heading} "),
            label_style(),
        )));
    }
    // YouTube marks the speaker's own automatic transcript "en-orig"; just
    // the language is clearer.
    let lang = match &t.source {
        Source::Captions(l) | Source::AutoCaptions(l) => Some(l.trim_end_matches("-orig")),
        Source::Parakeet | Source::Online { .. } | Source::Joined(_) => None,
    }
    // Not every podcast says.
    .filter(|l| !l.is_empty());
    let own = capitalised(site.own_words());
    let auto = capitalised(&site.automatic_transcript());
    // Not by listening here.
    let elsewhere = match &t.source {
        Source::Online { model, .. } => Some(model.clone()),
        Source::Joined(files) => Some(transcribe::joined_model(*files)),
        _ => None,
    };
    let online = elsewhere.as_deref();
    let here = match trail.mac {
        Outcome::Used => {
            let model = history.and_then(|h| h.model.as_deref());
            transcribe::made_locally(online.or(model))
        }
        _ => transcribe::locally(Tense::Ahead).to_string(),
    };
    for (n, place) in (1..).zip(site.places()) {
        let (name, outcome) = match place {
            Place::Captions => (&own, trail.captions),
            Place::Auto => (&auto, trail.auto),
            Place::Here => (&here, trail.mac),
        };
        // How the others went isn't kept in the history.
        if (compact || history.is_some()) && outcome != Outcome::Used {
            continue;
        }
        let name = match (outcome, lang) {
            (Outcome::Used, Some(l)) if *place != Place::Here => format!("{name} ({l})"),
            _ => name.to_string(),
        };
        out.extend(source_row(n, &name, outcome, width, 0));
        if *place == Place::Captions && !compact {
            out.extend(under_lines(app.opts.under.as_ref(), width));
        }
    }
    if trail.mac == Outcome::Used && !compact {
        match history.and_then(|h| h.model.as_deref()) {
            // That says which already.
            _ if online.is_some() => {}
            // Made by another model: that one, by the name it was saved under.
            Some(model) if model != transcribe::MODEL => {
                let named = format!("Model: {model}");
                out.extend(indented(&[named.as_str(), model], width));
            }
            _ => out.extend(indented(&MODEL, width)),
        }
        let warning = match &app.opts.other_language {
            Some(language) => Some(other_language(language)),
            None => app.opts.unknown_language.then(|| unknown_language(&site)),
        };
        if let Some([long, short]) = warning {
            let warning = indented(&[long.as_str(), short.as_str()], width);
            out.extend(warning.into_iter().map(|l| l.fg(AMBER)));
        }
        if let Some(took) = app.opts.transcribed_in {
            let took = text::clock(took);
            let short = format!("Transcribed in {took}");
            out.extend(match t.duration.map(text::clock) {
                Some(d) => {
                    let full = format!("Transcribed {d} of audio in {took}");
                    let less = format!("Transcribed {d} in {took}");
                    indented(&[full.as_str(), less.as_str(), short.as_str()], width)
                }
                None => indented(&[short.as_str()], width),
            });
        }
    }
    if !compact {
        out.push(Line::default());
        if !app.opts.videos.is_empty() && fit == Fit::Full {
            let there = match app.opts.videos.iter().any(|v| v.checked) {
                true => "Video available",
                false => "Video listed by the podcast",
            };
            out.push(Line::from(format!("{PLAY} {there}")).fg(LINK));
        }
    }

    // The status can be long (a saved file's path), so it wraps.
    let (status, colour) = (app.status.0.as_str(), app.status.1);
    out.extend(
        textwrap::wrap(status, width)
            .into_iter()
            .map(|l| Line::from(l.into_owned()).fg(colour)),
    );
    let mut say = |words: &str, colour: Color| {
        for l in textwrap::wrap(words, width) {
            out.push(Line::from(l.into_owned()).fg(colour));
        }
    };
    for (words, wrong) in &app.opts.keeping {
        say(words, if *wrong { RED } else { green() });
    }
    if let Some(asks) = asks_to_keep(&app.opts.offers) {
        say(&asks, look::waits());
    }
    out
}

/// "Keep the audio (12 MB) or the video (231 MB) too?", for what's offered.
fn asks_to_keep(offers: &[Option<String>; 2]) -> Option<String> {
    let each: Vec<String> = ["audio", "video"]
        .iter()
        .zip(offers)
        .filter_map(|(what, size)| {
            let size = size.as_deref()?;
            Some(match size {
                "" => format!("the {what}"),
                size => format!("the {what} ({size})"),
            })
        })
        .collect();
    (!each.is_empty()).then(|| format!("Keep {} too?", each.join(" or ")))
}

/// A saved transcript's keys. Scroll goes first on a narrow screen, then what
/// can be done again elsewhere.
fn saved_keys(app: &App, width: usize) -> Line<'static> {
    let (copy, scroll) = (("c", "Copy"), ("↑↓", "Scroll"));
    let (next, delete, quit) = (("n", "Next match"), look::DEL, ("q", "Quit"));
    let out = if app.has_home {
        vec![("Esc", "Back"), quit]
    } else {
        vec![quit]
    };
    let does = if app.matches().is_some() {
        vec![
            vec![copy, scroll, next, delete],
            vec![copy, next, delete],
            vec![copy, ("n", "Next"), delete],
        ]
    } else {
        vec![vec![copy, scroll, delete], vec![copy, delete]]
    };
    // The first way out is on it whatever else there's room for.
    let mut choices: Vec<_> = does.iter().map(|d| [d.as_slice(), &out].concat()).collect();
    choices.extend(
        does.iter()
            .skip(1)
            .map(|d| [d.as_slice(), &out[..1]].concat()),
    );
    choices.push(out[..1].to_vec());
    let choices: Vec<&[(&str, &str)]> = choices.iter().map(Vec::as_slice).collect();
    keys_to_fit(&choices, width)
}

/// The keys of one that's just been made. It's in History already, if that's
/// on (`kept`), so Del is there in place of Save.
///
/// With smaller gaps on a narrow screen, then without Scroll,
/// then just the ways out, so Quit is never cut off.
fn keys_line(width: usize, has_home: bool, video: bool, opts: &Options) -> Line<'static> {
    let (copy, scroll) = (("c", "Copy"), ("↑↓", "Scroll"));
    let save = if opts.kept { look::DEL } else { ("s", "Save") };
    let mut watch: Vec<(&str, &str)> = Vec::new();
    if opts.offers[0].is_some() {
        watch.push(("a", "Audio"));
    }
    if video || opts.offers[1].is_some() {
        watch.push(("v", "Video"));
    }
    if opts.info {
        watch.push(("i", "Info"));
    }
    let watch = &watch[..];
    let quit = [("q", "Quit")];
    let out: &[(&str, &str)] = match has_home {
        true => &[("Esc", "Back"), ("q", "Quit")],
        false => &quit,
    };
    let mut choices = vec![
        [&[copy], watch, &[save, scroll], out].concat(),
        [&[copy], watch, &[save], out].concat(),
        [&[copy], watch, &[save], &out[..1]].concat(),
    ];
    if !watch.is_empty() {
        choices.push([&[copy], watch, out].concat());
        choices.push([watch, out].concat());
    }
    choices.extend([out.to_vec(), quit.to_vec()]);
    let choices: Vec<&[(&str, &str)]> = choices.iter().map(Vec::as_slice).collect();
    keys_to_fit(&choices, width)
}

/// Where an episode can be watched, one of them `chosen`: each with what's
/// known of it, and its whole link. `room` is how many lines there are.
fn draw_videos(f: &mut Frame, app: &App, chosen: usize) {
    let area = look::above_keys(capped(f.area()));
    let width = area.width.saturating_sub(4).max(10) as usize;
    let room = area.height.saturating_sub(2) as usize;
    let all = &app.opts.videos;
    // Each line, and the link it's part of.
    let mut lines = videos_lines(app, chosen, 0..all.len(), width, false);
    if lines.len() > room {
        lines = videos_lines(app, chosen, 0..all.len(), width, true);
    }
    if lines.len() > room {
        lines = videos_lines(app, chosen, chosen..chosen + 1, width, true);
    }
    let copy = (look::ENTER, "Copy link");
    let does: &[(&str, &str)] = match all.len() {
        0 | 1 => &[copy],
        _ => &[("↑↓", "Choose"), copy],
    };
    let mut back = look::keys(&[("Esc", "Back")], 0).spans;
    back.extend([
        Span::raw(" "),
        Span::styled("─", Style::new().fg(look::quiet())),
    ]);
    let back = Line::from(back);
    let mut frame = boxed("VIDEO", None);
    if look::in_word() {
        let page = look::fitting(area, lines.len());
        look::keys_under(f, page, &[(does, &[])]);
    } else {
        let does = look::keys_on_edge(does);
        // The way back is on it whatever else there's room for.
        if does.width() + back.width() + 3 <= area.width as usize {
            frame = frame.title_bottom(does);
        }
        frame = frame.title_bottom(back.right_aligned());
    }
    let inside = frame.inner(area);
    let (lines, links): (Vec<_>, Vec<_>) = lines.into_iter().unzip();
    let marks: Vec<(u16, u16, usize)> = (inside.y..inside.bottom())
        .zip(lines.iter().zip(&links))
        .filter_map(|(y, (line, link))| Some((y, line.width() as u16, (*link)?)))
        .collect();
    look::fitted(f, area, frame, lines);
    let indent = VIDEO_INDENT.len() as u16;
    for (y, width, link) in marks {
        let at = (inside.x + indent, y);
        look::link(f.buffer_mut(), at, width - indent, &all[link].url);
    }
}

/// How far in what's said of a video is.
const VIDEO_INDENT: &str = "   ";

/// The lines for the videos in `which`, saying less where it's `compact`, each
/// with which one's link it's part of, if it is.
fn videos_lines(
    app: &App,
    chosen: usize,
    which: Range<usize>,
    width: usize,
    compact: bool,
) -> Vec<(Line<'static>, Option<usize>)> {
    const INDENT: &str = VIDEO_INDENT;
    let room = width.saturating_sub(INDENT.len() + 1).max(1);
    let gap = || (!compact).then(|| (Line::default(), None));
    let mut out: Vec<(Line<'static>, Option<usize>)> = Vec::new();
    out.extend(gap());
    let title = format!("  {}", cut(&app.t.title, width.saturating_sub(2)));
    out.push((Line::from(title).bold(), None));
    out.extend(gap());
    for (i, link) in app.opts.videos.iter().enumerate() {
        if !which.contains(&i) {
            continue;
        }
        let (tag, colour, about) = match link.checked {
            true => (
                format!("{TICK} full length"),
                green(),
                "The episode's own page. Checked: it has a picture and is about as long as the episode.",
            ),
            false => (
                "not checked".to_string(),
                AMBER,
                "Listed by the podcast. It may be shorter or edited.",
            ),
        };
        let row = video_row(link.site, &tag, colour, width, i == chosen);
        out.push((row, None));
        if !compact {
            out.extend(
                textwrap::wrap(about, room)
                    .into_iter()
                    .map(|l| (Line::from(format!("{INDENT}{l}")).fg(MUTED), None)),
            );
        }
        // All of it, so that it can be read, on as many lines as it takes.
        let url: Vec<char> = link.url.chars().collect();
        out.extend(url.chunks(room).map(|part| {
            let part: String = part.iter().collect();
            (Line::from(format!("{INDENT}{part}")).fg(LINK), Some(i))
        }));
        out.extend(gap());
    }
    let (said, colour) = app.link_copied.clone().unwrap_or_else(|| {
        let how = "Copy a link, or tap it if your terminal opens links.";
        (how.to_string(), MUTED)
    });
    out.extend(
        textwrap::wrap(&said, width.saturating_sub(2).max(1))
            .into_iter()
            .map(|l| (Line::from(format!("  {l}")).fg(colour), None)),
    );
    out
}

/// A video's site, and whether it's been checked. The one chosen is on a soft
/// band, with the key that copies it.
fn video_row(site: &str, tag: &str, colour: Color, width: usize, chosen: bool) -> Line<'static> {
    let name = match chosen {
        true => Style::new().fg(green()).bold(),
        false => look::text(),
    };
    let mut spans = vec![
        Span::styled(if chosen { "▌" } else { " " }, Style::new().fg(green())),
        Span::raw("  "),
        Span::styled(site.to_string(), name),
        Span::styled(format!("  {tag}"), Style::new().fg(colour)),
    ];
    if chosen {
        let key = Span::styled(format!("{} Copy ", look::ENTER), name);
        let used: usize = spans.iter().map(Span::width).sum();
        let left = width.saturating_sub(used);
        spans.push(match left > key.width() {
            true => Span::raw(" ".repeat(left - key.width())),
            false => Span::raw(" ".repeat(left)),
        });
        if left > key.width() {
            spans.push(key);
        }
        for span in &mut spans {
            span.style = span.style.bg(look::band());
        }
    }
    Line::from(spans)
}

fn draw(f: &mut Frame, app: &mut App) {
    if let Some(chosen) = app.video {
        return draw_videos(f, app, chosen);
    }
    let area = capped(f.area());
    // Each box has a border and a column of padding on each side.
    let width = area.width.saturating_sub(4).max(10) as usize;
    // Keep at least four lines of transcript in view (six rows with the
    // TRANSCRIPT box's edges), plus the keys, and a gap when there's room.
    let mut fit = Fit::Full;
    let mut video = video_lines(app, width, fit);
    if video.len() as u16 + 2 + 1 + 6 + 1 > area.height {
        fit = Fit::Most;
        video = video_lines(app, width, fit);
    }
    if video.len() as u16 + 2 + 1 + 6 + 1 > area.height {
        fit = Fit::Short;
        video = video_lines(app, width, fit);
    }
    if fit == Fit::Short && video.len() as u16 + 2 + 6 + 1 > area.height {
        fit = Fit::Tiny;
        video = video_lines(app, width, fit);
    }
    let compact = !matches!(fit, Fit::Full | Fit::Most);
    let site = crate::show::site_of(&app.t.url);
    let [video_area, gap_area, body_area, keys_area] = Layout::vertical([
        Constraint::Length(video.len() as u16 + 2),
        Constraint::Length(if compact { 0 } else { 1 }),
        Constraint::Min(3),
        Constraint::Length(1),
    ])
    .areas(area);

    f.render_widget(
        Paragraph::new(video).block(boxed(&box_name(&site), None)),
        video_area,
    );

    let note = match app.matches() {
        Some(m) => {
            let n = text::thousands(m.at.len());
            let at = text::thousands(app.at_match + 1);
            let matches = if m.at.len() == 1 { "match" } else { "matches" };
            format!("{at} of {n} {matches} for {}", m.said)
        }
        None => format!("{} words", text::thousands(app.t.words())),
    };
    // With no room for the model, the warning goes on the edge, after the
    // note if there's room for both, or instead of it: the note is about the
    // words, which may not make sense.
    let room = width.saturating_sub(14);
    let wide = textwrap::core::display_width;
    let warning = match &app.opts.other_language {
        Some(_) => Some(OTHER_LANGUAGE_SHORT),
        None => app.opts.unknown_language.then_some(UNKNOWN_LANGUAGE_SHORT),
    }
    .filter(|_| compact);
    let body = match warning {
        Some(w) if wide(&note) + wide(" · ") + wide(w) <= room => {
            boxed_warning("TRANSCRIPT", Some(note), Some(w))
        }
        Some(w) if wide(w) <= room => boxed_warning("TRANSCRIPT", None, Some(w)),
        _ => boxed("TRANSCRIPT", Some(cut(&note, room))),
    };
    let inner = body.inner(body_area);
    app.rewrap(inner.width);
    // A different height moves it too.
    app.go_to_match |= app.on_match && app.page != inner.height as usize;
    app.page = inner.height as usize;
    if std::mem::take(&mut app.go_to_match) {
        app.scroll_to_match();
    }
    app.scroll = app.scroll.min(app.max_scroll());
    let pct = if app.max_scroll() == 0 {
        100
    } else {
        app.scroll * 100 / app.max_scroll()
    };
    let visible: Vec<Line> = app
        .lines
        .iter()
        .skip(app.scroll)
        .take(inner.height as usize)
        .map(|l| l.line(app.at_match))
        .collect();
    // Over what it scrolls, if there's more than fits, and a row for it.
    if look::in_word() && app.max_scroll() > 0 && gap_area.height > 0 {
        f.render_widget(Paragraph::new(look::scroll_hint()), gap_area);
    }
    let body = body.title_bottom(Line::from(format!(" {pct}% ")).right_aligned().fg(MUTED));
    f.render_widget(Paragraph::new(visible).block(body), body_area);

    let keys = if app.from_history.is_some() {
        saved_keys(app, keys_area.width as usize)
    } else {
        let video = !app.opts.videos.is_empty();
        keys_line(keys_area.width as usize, app.has_home, video, &app.opts)
    };
    f.render_widget(Paragraph::new(keys), keys_area);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Neither is left out when both went wrong, and each is said alone.
    #[test]
    fn what_went_wrong_at_the_end_is_all_said() {
        let full = Some(Err("the disk is full".to_string()));
        let (both, colour) = said_when_finished(Some(false), &full);
        assert!(
            both.contains("Couldn't copy") && both.contains("press c"),
            "{both}"
        );
        assert!(both.contains("save: the disk is full"), "{both}");
        assert_eq!(colour, RED);
        let (saving, _) = said_when_finished(Some(true), &full);
        assert_eq!(saving, format!("{CROSS} Couldn't save: the disk is full"));
        let (copying, colour) = said_when_finished(Some(false), &None);
        assert_eq!(copying, "! Couldn't copy. Press c to try again");
        assert_eq!(colour, AMBER);
        let here = Some(Ok(PathBuf::from("/tmp/A video.txt")));
        let (both_went, colour) = said_when_finished(Some(true), &here);
        assert!(
            both_went.starts_with(&format!("{TICK} Copied to your clipboard, saved to ")),
            "{both_went}"
        );
        assert_eq!(colour, green());
        assert_eq!(said_when_finished(None, &None).0, "Press c to copy");
    }
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn transcript(source: Source) -> Transcript {
        Transcript {
            title: "How bridges hold themselves up".into(),
            channel: Some("Channel name".into()),
            url: "https://youtu.be/x".into(),
            duration: Some(900.0),
            source,
            blocks: vec![text::Block::Para {
                start: 0.0,
                text: "A bridge is always doing two jobs at once.".into(),
            }],
            spoken: Default::default(),
        }
    }

    /// The screen as text, `w` columns by `h` rows, started with a link.
    fn screen(t: &Transcript, trail: Trail, took: Option<f64>, w: u16, h: u16) -> String {
        screen_from(t, trail, took, w, h, false)
    }

    fn screen_from(
        t: &Transcript,
        trail: Trail,
        took: Option<f64>,
        w: u16,
        h: u16,
        has_home: bool,
    ) -> String {
        let opts = Options {
            offers: [None, None],
            keeping: Vec::new(),
            kept: false,
            info: false,
            read: 0,
            text_only: false,
            timestamps: false,
            trail,
            transcribed_in: took,
            save_dir: None,
            saved: None,
            unknown_language: false,
            other_language: None,
            under: None,
            videos: Vec::new(),
            looking: None,
        };
        screen_of(t, opts, w, h, has_home)
    }

    /// The same for an episode, with what's said under its first row, and the
    /// language the podcast says it's in.
    fn screen_with(
        t: &Transcript,
        trail: Trail,
        under: Option<Under>,
        other_language: Option<&str>,
        w: u16,
    ) -> String {
        let opts = Options {
            offers: [None, None],
            keeping: Vec::new(),
            kept: false,
            info: false,
            read: 0,
            text_only: false,
            timestamps: false,
            trail,
            transcribed_in: None,
            save_dir: None,
            saved: None,
            unknown_language: false,
            other_language: other_language.map(str::to_string),
            under,
            videos: Vec::new(),
            looking: None,
        };
        screen_of(t, opts, w, 40, false)
    }

    fn screen_of(t: &Transcript, opts: Options, w: u16, h: u16, has_home: bool) -> String {
        let mut app = App {
            t,
            opts,
            from_history: None,
            at_match: 0,
            go_to_match: true,
            on_match: false,
            video: None,
            link_copied: None,
            link_last: false,
            scroll: 0,
            wrapped_for: 0,
            lines: Vec::new(),
            page: 1,
            status: (format!("{TICK} Copied to your clipboard"), green()),
            copied: true,
            saved_here: None,
            has_home,
        };
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| draw(f, &mut app)).unwrap();
        as_text(&term)
    }

    /// The live screen as text, `w` columns by `h` rows, started with a link.
    fn working_screen(live: &Live, w: u16, h: u16) -> String {
        working_screen_from(live, w, h, false)
    }

    fn working_screen_from(live: &Live, w: u16, h: u16, has_home: bool) -> String {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| draw_working(f, live, 0, has_home)).unwrap();
        as_text(&term)
    }

    fn as_text(term: &Terminal<TestBackend>) -> String {
        let buf = term.backend().buffer();
        let a = buf.area;
        (0..a.height)
            .map(|y| {
                (0..a.width)
                    .map(|x| {
                        // Without the mark that makes it part of a link.
                        let symbol = buf[(x, y)].symbol();
                        let plain = symbol.split("\x1b\\").nth(1).unwrap_or(symbol);
                        plain.split('\x1b').next().unwrap_or(plain).to_string()
                    })
                    .collect()
            })
            .collect::<Vec<String>>()
            .join("\n")
    }

    /// How many rows the VIDEO box takes, edges included.
    fn video_box_rows(s: &str) -> usize {
        s.lines()
            .position(|r| r.trim_start().starts_with('╰'))
            .unwrap()
            + 1
    }

    /// Made on this Mac: two places tried, three stages done, loading.
    fn listening() -> Live {
        Live {
            going: Going::Yes,
            site: Site::Known(crate::platform::Platform::YouTube),
            title: Some("How bridges hold themselves up".into()),
            channel: Some("Channel name".into()),
            duration: Some(900.0),
            sources: [
                SourceState::Done(Outcome::Nothing("none")),
                SourceState::Done(Outcome::Nothing("no punctuation")),
                SourceState::Checking,
            ],
            stages: vec![
                (Stage::Audio, StageState::Done("12 MB".into())),
                (Stage::Prepare, StageState::Done(String::new())),
                (
                    Stage::Load,
                    StageState::Working {
                        share: None,
                        detail: String::new(),
                    },
                ),
                (Stage::Transcribe, StageState::Waiting),
                (Stage::Copy, StageState::Waiting),
            ],
            keeping: None,
            jobs: Vec::new(),
            loose: false,
            reading: 0,
            notes: Vec::new(),
            under: None,
        }
    }

    fn podcast(source: Source) -> Transcript {
        Transcript {
            url: "https://podcasts.apple.com/gb/podcast/x/id77?i=12".into(),
            duration: Some(3452.0),
            ..transcript(source)
        }
    }

    fn incomplete() -> Under {
        Under {
            forms: vec!["It stops at 8:54 of 57:32, so it wasn't used.".into()],
            warns: true,
        }
    }

    /// Two rows, and more about the first under it, while it's worked on.
    #[test]
    fn an_episodes_two_places_fit_a_phone() {
        let mut live = Live {
            site: Site::Known(crate::platform::Platform::ApplePodcasts),
            sources: [
                SourceState::Checking,
                SourceState::Waiting,
                SourceState::Waiting,
            ],
            stages: Vec::new(),
            ..listening()
        };
        let row = |s: &str, starts: &str, ends: &str| {
            let row = s.lines().find(|l| l.contains(starts));
            let row = row.unwrap_or_else(|| panic!("no {starts:?} in:\n{s}"));
            assert!(row.trim_end_matches([' ', '│']).ends_with(ends), "{row}");
        };
        let s = working_screen(&live, 59, 40);
        row(&s, " The publisher's transcript", "checking…");
        row(&s, "2 ○ Transcribe locally with Parakeet", "if needed");
        // What's under it isn't said before it's been looked at.
        live.under = Some(incomplete());
        assert_eq!(working_screen(&live, 59, 40), s);
        live.sources[0] = SourceState::Done(Outcome::Nothing("incomplete"));
        live.sources[2] = SourceState::Checking;
        live.stages = listening().stages;
        let s = working_screen(&live, 59, 40);
        row(
            &s,
            concat!("1 ", cross!(), " The publisher's transcript"),
            "incomplete",
        );
        row(
            &s,
            "    It stops at 8:54 of 57:32, so it wasn't used.",
            "used.",
        );
        row(&s, " Transcribing locally with Parakeet", "step 3 of 5");
        // Left out with the model on a short screen, but not the stages.
        let s = working_screen(&live, 59, 13);
        assert!(!s.contains("It stops") && !s.contains("Model:"), "{s}");
        assert!(s.contains("○ Copy to your clipboard"), "{s}");
    }

    #[test]
    fn a_publishers_transcript_says_how_far_it_runs() {
        let t = podcast(Source::Captions("en".into()));
        let trail = Trail {
            captions: Outcome::Used,
            auto: Outcome::NotNeeded,
            mac: Outcome::NotNeeded,
        };
        let runs = Under {
            forms: vec![
                "Published by the podcast. Runs to 1:57:12 of 1:57:32.".into(),
                "Runs to 1:57:12 of 1:57:32.".into(),
            ],
            warns: false,
        };
        for (width, language) in [(59, "en"), (120, "en"), (59, "")] {
            let t = Transcript {
                source: Source::Captions(language.into()),
                ..t.clone()
            };
            let s = screen_with(&t, trail, Some(runs.clone()), None, width);
            let name = match language {
                "" => "The publisher's transcript  ",
                _ => "The publisher's transcript (en)  ",
            };
            for want in [
                "EPISODE",
                "TRANSCRIPTION TAKEN FROM",
                &format!("1 {TICK} {name}"),
                match width {
                    59 => "    Runs to 1:57:12 of 1:57:32. ",
                    _ => "    Published by the podcast. Runs to 1:57:12 of 1:57:32. ",
                },
                "2 – Transcribe locally with Parakeet ",
            ] {
                assert!(s.contains(want), "missing {want:?} in:\n{s}");
            }
            for not in ["captions", "automatic", "Model:", "()"] {
                assert!(!s.contains(not), "{not:?} in:\n{s}");
            }
        }
    }

    fn on_apple() -> Link {
        Link {
            site: "Apple Podcasts",
            url: "https://podcasts.apple.com/gb/podcast/harbour-lights-radio/id1200000001?i=1000812345678".into(),
            checked: true,
        }
    }

    /// The finished screen for an episode that can be watched here, and which
    /// of them is chosen, if they're being shown.
    fn watching(videos: Vec<Link>, video: Option<usize>, w: u16, h: u16) -> Terminal<TestBackend> {
        let t = podcast(Source::Captions("en".into()));
        let used = |used| {
            if used {
                Outcome::Used
            } else {
                Outcome::NotNeeded
            }
        };
        let opts = Options {
            offers: [None, None],
            keeping: Vec::new(),
            kept: false,
            info: false,
            read: 0,
            text_only: false,
            timestamps: false,
            trail: Trail {
                captions: used(true),
                auto: used(false),
                mac: used(false),
            },
            transcribed_in: None,
            save_dir: None,
            saved: None,
            unknown_language: false,
            other_language: None,
            under: None,
            videos,
            looking: None,
        };
        let mut app = App {
            t: &t,
            opts,
            from_history: None,
            at_match: 0,
            go_to_match: false,
            on_match: false,
            video,
            link_copied: None,
            link_last: false,
            scroll: 0,
            wrapped_for: 0,
            lines: Vec::new(),
            page: 1,
            status: (format!("{TICK} Copied to your clipboard"), green()),
            copied: true,
            saved_here: None,
            has_home: true,
        };
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| draw(f, &mut app)).unwrap();
        term
    }

    #[test]
    fn an_episode_with_video_says_so_and_one_without_does_not() {
        let listed = Link::listed("abc123XYZ_0");
        for w in [59, 100] {
            for (videos, says) in [
                (vec![on_apple()], "Video available"),
                (vec![on_apple(), listed.clone()], "Video available"),
                (vec![listed.clone()], "Video listed by the podcast"),
            ] {
                let s = as_text(&watching(videos, None, w, 40));
                assert!(s.contains(&format!("{PLAY} {says} ")), "{s}");
                let keys = s.trim_end().lines().last().unwrap();
                for key in ["c  Copy", "s  Save", "v  Video", "Esc  Back", "q  Quit"] {
                    assert!(keys.contains(key), "{w}, {key}: {keys}");
                }
            }
            let s = as_text(&watching(vec![], None, w, 40));
            assert!(!s.contains("Video") && !s.contains(" v "), "{s}");
        }
        // Where there's little room, the key alone, and nothing else is left
        // out for it.
        for h in 10..30 {
            let with = as_text(&watching(vec![on_apple()], None, 59, h));
            let without = as_text(&watching(vec![], None, 59, h));
            assert!(with.contains("v  Video"), "{h}: {with}");
            for line in ["Apple Podcasts · ", "TRANSCRIPTION TAKEN FROM"] {
                assert_eq!(with.contains(line), without.contains(line), "{h}: {with}");
            }
        }
        for w in 20..60 {
            let s = as_text(&watching(vec![on_apple()], None, w, 40));
            let keys = s.trim_end().lines().last().unwrap();
            assert!(
                keys.contains("Quit") || keys.contains("Back"),
                "{w}: {keys}"
            );
            assert_eq!(keys.contains("Copy"), w >= 38, "{w}: {keys}");
        }
    }

    #[test]
    fn checked_and_listed_videos_are_told_apart() {
        let both = vec![on_apple(), Link::listed("abc123XYZ_0")];
        for w in [59, 100] {
            let s = as_text(&watching(both.clone(), Some(0), w, 40));
            let row = |starts: &str| s.lines().find(|l| l.contains(starts)).unwrap();
            assert!(row(" VIDEO ").contains('╭'));
            assert!(s.contains("How bridges hold themselves up"), "{s}");
            let apple = row("Apple Podcasts");
            assert!(
                apple.contains(&format!("▌  Apple Podcasts  {TICK} full length")),
                "{s}"
            );
            assert!(apple.contains("Copy"), "{s}");
            assert!(s.contains("The episode's own page. Checked:"), "{s}");
            let youtube = row("YouTube  ");
            assert!(youtube.contains("YouTube  not checked"), "{s}");
            assert!(!youtube.contains("Copy"), "{s}");
            assert!(
                s.contains("Listed by the podcast. It may be shorter or edited."),
                "{s}"
            );
            assert!(s.contains("https://youtu.be/abc123XYZ_0"), "{s}");
            assert!(
                s.contains("Choose") && s.contains("Copy link") && s.contains("Esc  Back"),
                "{s}"
            );
        }
        let s = as_text(&watching(both, Some(1), 59, 40));
        assert!(s.contains("▌  YouTube  not checked"), "{s}");
        // With one there's nothing to choose.
        let s = as_text(&watching(vec![on_apple()], Some(0), 59, 40));
        assert!(!s.contains("Choose") && s.contains("Copy link"), "{s}");
    }

    /// However little room there is, down to a very small screen.
    #[test]
    fn the_whole_link_can_be_read_on_a_phone() {
        let both = vec![on_apple(), Link::listed("abc123XYZ_0")];
        for (w, h) in [
            (59, 40),
            (59, 16),
            (59, 11),
            (59, 8),
            (40, 20),
            (30, 12),
            (120, 40),
        ] {
            for (chosen, link) in both.iter().enumerate() {
                let s = as_text(&watching(both.clone(), Some(chosen), w, h));
                let inside = |l: &str| l.trim_matches(['│', ' ']).to_string();
                let joined: String = s.lines().map(inside).collect();
                assert!(joined.contains(&link.url), "{w}x{h}, {chosen}:\n{s}");
                assert!(s.contains("Back"), "{w}x{h}:\n{s}");
            }
        }
    }

    /// Both rows of one that's in two.
    #[test]
    fn each_piece_of_a_link_opens_all_of_it() {
        let link = on_apple();
        let term = watching(vec![link.clone()], Some(0), 59, 40);
        let buf = term.backend().buffer();
        let mark = format!("\x1b]8;;{}\x1b\\", link.url);
        let mut opened = String::new();
        let mut rows = Vec::new();
        for (x, y) in (0..40).flat_map(|y| (0..59).map(move |x| (x, y))) {
            if let Some(letter) = buf[(x, y)].symbol().strip_prefix(&mark) {
                opened.push_str(letter.split('\x1b').next().unwrap());
                rows.push(y);
            }
        }
        assert_eq!(opened, link.url);
        rows.dedup();
        assert_eq!(rows.len(), 2);
        // The words are where they'd be without.
        let s = as_text(&term);
        assert!(s.lines().all(|l| l.chars().count() == 59), "{s}");
    }

    #[test]
    fn why_a_publishers_transcript_was_not_used_stays_on_the_screen() {
        let t = podcast(Source::Parakeet);
        let trail = Trail {
            captions: Outcome::Nothing("incomplete"),
            auto: Outcome::NotNeeded,
            mac: Outcome::Used,
        };
        let s = screen_with(&t, trail, Some(incomplete()), None, 59);
        for want in [
            concat!("1 ", cross!(), " The publisher's transcript "),
            "    It stops at 8:54 of 57:32, so it wasn't used.",
            concat!("2 ", tick!(), " Transcribed locally by Parakeet"),
        ] {
            assert!(s.contains(want), "missing {want:?} in:\n{s}");
        }
        // The podcast says it isn't in English, which the model needs.
        let s = screen_with(&t, trail, None, Some("de"), 80);
        let long = "! The podcast says it's in 'de'; the model only understands English";
        assert!(s.contains(long), "{s}");
        let s = screen_with(&t, trail, None, Some("de"), 59);
        assert!(s.contains("! It's in 'de'; English-only model"), "{s}");
        // On the edge of the transcript's box, on a short screen.
        let opts = Options {
            offers: [None, None],
            keeping: Vec::new(),
            kept: false,
            info: false,
            read: 0,
            text_only: false,
            timestamps: false,
            trail,
            transcribed_in: None,
            save_dir: None,
            saved: None,
            unknown_language: false,
            other_language: Some("de".into()),
            under: None,
            videos: Vec::new(),
            looking: None,
        };
        let s = screen_of(&t, opts, 80, 12, false);
        assert!(s.contains("! not in English"), "{s}");
        assert!(!s.contains("The podcast says"), "{s}");
    }

    #[test]
    fn the_live_screen_starts_with_every_place_waiting() {
        let s = working_screen(&Live::default(), 59, 40);
        for want in [
            "VIDEO",
            "Looking up the video…",
            "CREATING THE TRANSCRIPT",
            "1 ○ The video's own captions",
            "waiting",
            "3 ○ Transcribe locally with Parakeet",
            "if needed",
            "q  Stop and quit",
        ] {
            assert!(s.contains(want), "missing {want:?} in:\n{s}");
        }
        assert!(!s.contains("Model:"), "{s}");
    }

    #[test]
    fn there_is_no_transcript_box_until_there_is_a_transcript() {
        for (w, h) in [(59, 40), (100, 40), (59, 18)] {
            for live in [Live::default(), listening()] {
                let s = working_screen_from(&live, w, h, true);
                assert!(!s.contains("─ TRANSCRIPT "), "{s}");
                assert!(!s.contains("working…"), "{s}");
                // The keys are just under the VIDEO box, and nothing's below.
                let rows: Vec<&str> = s.lines().collect();
                let keys = video_box_rows(&s);
                assert!(rows[keys].contains("Esc  Stop and go back"), "{s}");
                assert!(rows[keys].contains("q  Stop and quit"), "{s}");
                assert!(rows[keys + 1..].iter().all(|r| r.trim().is_empty()), "{s}");
            }
        }
    }

    #[test]
    fn started_with_a_link_there_is_nowhere_to_go_back_to() {
        let s = working_screen(&listening(), 59, 40);
        assert!(!s.contains("go back"), "{s}");
        let t = transcript(Source::AutoCaptions("en".into()));
        let s = screen(&t, youtube_trail(), None, 59, 40);
        assert!(!s.contains("Back"), "{s}");
        assert!(s.contains("q  Quit"), "{s}");
    }

    #[test]
    fn keys_in_their_words_leave_scroll_over_the_transcript() {
        look::set_words(look::Words {
            in_word: true,
            ..look::words()
        });
        let mut t = transcript(Source::AutoCaptions("en".into()));
        let s = screen_from(&t, youtube_trail(), None, 59, 30, true);
        // It all fits, so there's nowhere to scroll to.
        assert!(!s.contains("Scroll"), "{s}");
        t.blocks = vec![t.blocks[0].clone(); 60];
        let s = screen_from(&t, youtube_trail(), None, 59, 30, true);
        let rows: Vec<&str> = s.lines().collect();
        let scroll = rows.iter().position(|r| r.contains("↑↓ Scroll")).unwrap();
        assert!(rows[scroll].trim_start().starts_with('↑') && rows[scroll].ends_with("Scroll "));
        assert!(rows[scroll + 1].contains("TRANSCRIPT"), "{s}");
        let keys = " Copy    Save                                          Esc ";
        assert_eq!(rows.last(), Some(&keys), "{s}");
        // Started with a link, Esc is the way out just the same.
        let s = screen(&t, youtube_trail(), None, 59, 30);
        assert_eq!(s.lines().last(), Some(keys), "{s}");
        let s = working_screen(&listening(), 59, 40);
        assert!(s.contains("Esc") && !s.contains("quit"), "{s}");
        for (w, h) in [(12, 8), (24, 12), (59, 14), (120, 40)] {
            let s = screen_from(&t, youtube_trail(), None, w, h, true);
            assert!(s.contains("Esc"), "{s}");
        }
    }

    #[test]
    fn started_from_home_the_finished_screen_goes_back() {
        let t = transcript(Source::AutoCaptions("en".into()));
        for w in [59, 100] {
            let s = screen_from(&t, youtube_trail(), None, w, 40, true);
            for want in ["c  Copy", "s  Save", "Scroll", "Esc  Back", "q  Quit"] {
                assert!(s.contains(want), "missing {want:?} in:\n{s}");
            }
        }
        for w in [24, 12] {
            let s = screen_from(&t, youtube_trail(), None, w, 40, true);
            assert!(s.contains("q  Quit"), "{s}");
        }
    }

    #[test]
    fn while_it_stops_the_keys_say_so() {
        let mut live = listening();
        live.going = Going::Stopping;
        let s = working_screen_from(&live, 59, 40, true);
        assert!(s.contains("Stopping…"), "{s}");
        assert!(!s.contains("go back"), "{s}");
    }

    fn press(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn q_always_quits_and_esc_goes_back_only_if_there_is_somewhere() {
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        for has_home in [true, false] {
            for quit in [press(KeyCode::Char('q')), ctrl_c] {
                assert_eq!(working_key(&quit, has_home), WorkingKey::Quit);
                assert_eq!(leaving(&quit, has_home), Some(Left::Quit));
            }
            for other in [KeyCode::Char('c'), KeyCode::Enter, KeyCode::Down] {
                assert_eq!(working_key(&press(other), has_home), WorkingKey::Other);
                assert_eq!(leaving(&press(other), has_home), None);
            }
        }
        for back in [KeyCode::Esc, KeyCode::Backspace] {
            assert_eq!(working_key(&press(back), true), WorkingKey::Back);
            assert_eq!(working_key(&press(back), false), WorkingKey::Quit);
            assert_eq!(leaving(&press(back), true), Some(Left::Back));
            assert_eq!(leaving(&press(back), false), Some(Left::Quit));
        }
    }

    #[test]
    fn checking_youtube_keeps_the_box_the_same_size() {
        let mut live = Live {
            title: Some("How bridges hold themselves up".into()),
            channel: Some("Channel name".into()),
            duration: Some(900.0),
            ..Live::default()
        };
        let looking_up = video_box_rows(&working_screen(&Live::default(), 59, 40));
        let before = video_box_rows(&working_screen(&live, 59, 40));
        assert_eq!(before, looking_up);
        live.sources[0] = SourceState::Done(Outcome::Nothing("none"));
        live.sources[1] = SourceState::Checking;
        let s = working_screen(&live, 59, 40);
        for want in [
            concat!("1 ", cross!(), " The video's own captions"),
            "none",
            concat!("2 ", spin0!(), " YouTube's automatic transcript"),
            "checking…",
            "Channel name · 15:00",
        ] {
            assert!(s.contains(want), "missing {want:?} in:\n{s}");
        }
        assert_eq!(video_box_rows(&s), before, "{s}");
    }

    #[test]
    fn listening_on_this_mac_shows_every_stage_and_one_spinner() {
        let s = working_screen(&listening(), 59, 40);
        for want in [
            concat!("3 ", spin0!(), " Transcribing locally with Parakeet"),
            "step 3 of 5",
            "Model: NVIDIA Parakeet 0.6B, English",
            concat!(tick!(), " Downloaded audio"),
            "12 MB",
            concat!(tick!(), " Prepared audio"),
            "▸ Loading speech model",
            "○ Transcribe",
            "○ Copy to your clipboard",
        ] {
            assert!(s.contains(want), "missing {want:?} in:\n{s}");
        }
        assert_eq!(s.matches(SPINNER[0]).count(), 1, "{s}");
    }

    #[test]
    fn a_narrow_phone_keeps_each_stage_on_one_line() {
        let mut live = listening();
        live.stages[2].1 = StageState::Done(String::new());
        live.stages[3].1 = StageState::Working {
            share: Some(0.4),
            detail: "0:13 left · 3:20 of 15:00".into(),
        };
        let wide = video_box_rows(&working_screen(&live, 59, 40));
        let s = working_screen(&live, 45, 40);
        for want in ["▸ Transcribing", "40%", "step 4 of 5", "q  Stop and quit"] {
            assert!(s.contains(want), "missing {want:?} in:\n{s}");
        }
        // Only the sources whose result moved underneath add rows.
        let narrow = video_box_rows(&s);
        assert!(narrow <= wide + 3, "{s}");
        let row = s.lines().find(|r| r.contains("▸ Transcribing")).unwrap();
        assert!(row.contains("40%"), "{row:?}");
    }

    #[test]
    fn on_narrow_phones_the_box_keeps_its_size_until_listening() {
        for w in [43, 45] {
            let mut live = Live::default();
            let size = video_box_rows(&working_screen(&live, w, 40));
            live.title = Some("A title long enough to need two lines on a phone".into());
            live.channel = Some("A channel name that is very long indeed".into());
            live.duration = Some(900.0);
            live.sources[0] = SourceState::Checking;
            let s = working_screen(&live, w, 40);
            assert_eq!(video_box_rows(&s), size, "{s}");
            assert!(s.contains("…"), "{s}");
            assert!(s.contains("15:00"), "{s}");
            live.sources[0] = SourceState::Done(Outcome::Nothing("couldn't fetch"));
            live.sources[1] = SourceState::Checking;
            assert_eq!(video_box_rows(&working_screen(&live, w, 40)), size);
            live.sources[1] = SourceState::Done(Outcome::Nothing("no punctuation"));
            let s = working_screen(&live, w, 40);
            assert_eq!(video_box_rows(&s), size, "{s}");
            for want in ["couldn't fetch", "no punctuation"] {
                assert!(s.contains(want), "missing {want:?} at {w}:\n{s}");
            }
        }
    }

    #[test]
    fn a_short_screen_still_shows_every_stage_and_stop() {
        let s = working_screen(&listening(), 59, 14);
        for want in [
            "▸ Loading speech model",
            "○ Copy to your clipboard",
            "q  Stop and quit",
        ] {
            assert!(s.contains(want), "missing {want:?} in:\n{s}");
        }
        assert!(!s.contains("Model:"), "{s}");
    }

    #[test]
    fn says_where_youtube_words_came_from_at_phone_width() {
        let t = transcript(Source::AutoCaptions("en-orig".into()));
        let trail = Trail {
            captions: Outcome::Nothing("none"),
            auto: Outcome::Used,
            mac: Outcome::NotNeeded,
        };
        let s = screen(&t, trail, None, 59, 40);
        for want in [
            "VIDEO",
            "TRANSCRIPTION TAKEN FROM",
            concat!("1 ", cross!(), " The video's own captions"),
            concat!("2 ", tick!(), " YouTube's automatic transcript (en)"),
            "USED",
            "3 – Transcribe locally with Parakeet",
            "not needed",
            concat!(tick!(), " Copied to your clipboard"),
            "TRANSCRIPT",
            "9 words",
            "A bridge is always doing two jobs at once.",
            "Copy",
            "Quit",
        ] {
            assert!(s.contains(want), "missing {want:?} in:\n{s}");
        }
        assert!(!s.contains("Model:"), "{s}");
    }

    #[test]
    fn names_the_model_when_made_on_this_mac() {
        let t = transcript(Source::Parakeet);
        let trail = Trail {
            captions: Outcome::Nothing("none"),
            auto: Outcome::Nothing("no punctuation"),
            mac: Outcome::Used,
        };
        let s = screen(&t, trail, Some(30.0), 59, 40);
        for want in [
            "CREATED USING",
            "no punctuation",
            concat!("3 ", tick!(), " Transcribed locally by Parakeet"),
            "Model: NVIDIA Parakeet 0.6B, English",
            "Transcribed 15:00 of audio in 0:30",
        ] {
            assert!(s.contains(want), "missing {want:?} in:\n{s}");
        }
    }

    #[test]
    fn a_short_screen_keeps_room_to_read() {
        let t = transcript(Source::AutoCaptions("en".into()));
        let trail = Trail {
            captions: Outcome::Nothing("none"),
            auto: Outcome::Used,
            mac: Outcome::NotNeeded,
        };
        let s = screen(&t, trail, None, 59, 18);
        assert!(s.contains("USED"), "{s}");
        assert!(!s.contains("not needed"), "{s}");
        assert!(
            s.contains("A bridge is always doing two jobs at once."),
            "{s}"
        );
    }

    #[test]
    fn a_narrow_phone_moves_how_it_went_underneath_and_keeps_quit() {
        let t = transcript(Source::Parakeet);
        let trail = Trail {
            captions: Outcome::Nothing("couldn't fetch"),
            auto: Outcome::Nothing("no punctuation"),
            mac: Outcome::Used,
        };
        let s = screen(&t, trail, Some(30.0), 45, 40);
        for want in ["couldn't fetch", "no punctuation", "USED", "Quit"] {
            assert!(s.contains(want), "missing {want:?} in:\n{s}");
        }
    }

    #[test]
    fn a_wide_desktop_window_keeps_a_readable_width_in_the_middle() {
        let t = transcript(Source::AutoCaptions("en".into()));
        let trail = Trail {
            captions: Outcome::Nothing("none"),
            auto: Outcome::Used,
            mac: Outcome::NotNeeded,
        };
        let s = screen(&t, trail, None, 200, 40);
        let top = s.lines().next().unwrap();
        let left = top.chars().take_while(|c| *c == ' ').count();
        assert_eq!(left, 50, "{top:?}");
        assert_eq!(top.trim_end().chars().count(), 150, "{top:?}");
    }

    fn youtube_trail() -> Trail {
        Trail {
            captions: Outcome::Nothing("none"),
            auto: Outcome::Used,
            mac: Outcome::NotNeeded,
        }
    }

    #[test]
    fn a_very_narrow_screen_still_shows_the_language() {
        let t = transcript(Source::AutoCaptions("en-orig".into()));
        let s = screen(&t, youtube_trail(), None, 39, 40);
        for want in ["(en)", "USED"] {
            assert!(s.contains(want), "missing {want:?} in:\n{s}");
        }
    }

    #[test]
    fn a_long_channel_name_keeps_the_length_in_view() {
        let mut t = transcript(Source::AutoCaptions("en".into()));
        t.channel = Some("A channel name that is very long indeed xx".into());
        let s = screen(&t, youtube_trail(), None, 45, 40);
        for want in ["very long indeed", "15:00"] {
            assert!(s.contains(want), "missing {want:?} in:\n{s}");
        }
    }

    #[test]
    fn the_tiniest_screen_still_shows_quit_whole() {
        let t = transcript(Source::AutoCaptions("en".into()));
        let s = screen(&t, youtube_trail(), None, 24, 40);
        let keys = s.lines().last().unwrap();
        assert!(keys.contains("q  Quit"), "{keys:?}");
    }

    #[test]
    fn a_very_short_screen_still_keeps_four_lines_to_read() {
        let t = transcript(Source::AutoCaptions("en".into()));
        let s = screen(&t, youtube_trail(), None, 59, 12);
        let rows: Vec<&str> = s.lines().collect();
        let top = rows.iter().position(|r| r.contains("TRANSCRIPT")).unwrap();
        let bottom = rows.iter().rposition(|r| r.starts_with('╰')).unwrap();
        // Rows strictly between the TRANSCRIPT box's top and bottom edges.
        let inside = bottom - top - 1;
        assert!(inside >= 4, "{s}");
        assert!(s.contains("USED"), "{s}");
    }

    /// A saved one, on the finished screen.
    struct SavedOne {
        t: Transcript,
        matches: Vec<(usize, Range<usize>)>,
        said: &'static str,
        timestamps: bool,
        has_home: bool,
    }

    impl SavedOne {
        fn new() -> SavedOne {
            let mut t = transcript(Source::AutoCaptions("en".into()));
            let para = |start, text: &str| text::Block::Para {
                start,
                text: text.into(),
            };
            t.blocks = vec![
                text::Block::Heading("What cables are for".into()),
                para(
                    0.0,
                    "So the first question an engineer asks is where the weight wants to go. On a beam bridge it presses straight down into the piers.",
                ),
                para(
                    190.0,
                    "Suspension bridges turn the whole idea around. The deck hangs from cables, the cables pull on the towers, and the towers push the load down into the rock.",
                ),
                para(400.0, &"Wind is the part people forget. ".repeat(40)),
                para(700.0, "And that is why the cables matter."),
            ];
            SavedOne {
                matches: find(&t, "cables"),
                t,
                said: "\"cables\"",
                timestamps: false,
                has_home: true,
            }
        }

        fn with<T>(&self, then: impl FnOnce(&mut App) -> T) -> T {
            let mut app = App {
                t: &self.t,
                opts: Options {
                    text_only: false,
                    timestamps: self.timestamps,
                    trail: Trail {
                        captions: Outcome::NotNeeded,
                        auto: Outcome::Used,
                        mac: Outcome::NotNeeded,
                    },
                    transcribed_in: None,
                    save_dir: None,
                    saved: None,
                    unknown_language: false,
                    other_language: None,
                    under: None,
                    videos: Vec::new(),
                    looking: None,
                    kept: true,
                    info: false,
                    read: 0,
                    offers: [None, None],
                    keeping: Vec::new(),
                },
                from_history: Some(FromHistory {
                    when: "Mon 23rd November 2026, 15:02".into(),
                    model: None,
                    matches: Some(Matches {
                        said: self.said.into(),
                        at: self.matches.clone(),
                    }),
                }),
                at_match: 0,
                go_to_match: true,
                on_match: false,
                video: None,
                link_copied: None,
                link_last: false,
                scroll: 0,
                wrapped_for: 0,
                lines: Vec::new(),
                page: 1,
                status: (format!("{TICK} Copied to your clipboard"), green()),
                copied: true,
                saved_here: None,
                has_home: self.has_home,
            };
            then(&mut app)
        }
    }

    /// Every place with this word in it.
    fn find(t: &Transcript, word: &str) -> Vec<(usize, Range<usize>)> {
        let mut at = Vec::new();
        for (i, block) in t.blocks.iter().enumerate() {
            at.extend(
                block
                    .words()
                    .match_indices(word)
                    .map(|(from, _)| (i, from..from + word.len())),
            );
        }
        at
    }

    /// The screen, and what's on it in amber: on its own, and behind words.
    fn drawn(app: &mut App, w: u16, h: u16) -> (String, String, String) {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| draw(f, app)).unwrap();
        let buf = term.backend().buffer();
        let all = || (0..h).flat_map(|y| (0..w).map(move |x| (x, y)));
        let amber = all()
            .filter(|at| buf[*at].fg == AMBER)
            .map(|at| buf[at].symbol())
            .collect();
        let behind = all()
            .filter(|at| buf[*at].bg == AMBER)
            .map(|at| buf[at].symbol())
            .collect();
        (as_text(&term), amber, behind)
    }

    #[test]
    fn a_saved_one_says_so_and_shows_only_where_it_came_from() {
        let mut one = SavedOne::new();
        one.matches.clear();
        one.with(|app| {
            let (s, _, _) = drawn(app, 59, 40);
            for want in [
                "How bridges hold themselves up",
                "Channel name · 15:00",
                "From your history: Mon 23rd November 2026, 15:02",
                "TRANSCRIPTION TAKEN FROM",
                concat!("2 ", tick!(), " YouTube's automatic transcript (en)"),
                "USED",
                "Copied to your clipboard",
                // Found by its title alone, or not by a search at all.
                "words",
                "Delete",
                "Back",
                "Quit",
            ] {
                assert!(s.contains(want), "missing {want:?} in:\n{s}");
            }
            for not in ["own captions", "locally", "Next match", "matches"] {
                assert!(!s.contains(not), "{not:?} in:\n{s}");
            }
        });
    }

    /// One made by listening here, to a video of unknown language: just
    /// made (`saved` false) or opened from the history.
    fn unknown_language(app: &mut App, saved: bool) {
        app.opts.trail.auto = Outcome::NotNeeded;
        app.opts.trail.mac = Outcome::Used;
        app.opts.unknown_language = true;
        app.from_history.as_mut().unwrap().matches = None;
        if !saved {
            app.from_history = None;
        }
    }

    const UNKNOWN: &str = "! YouTube didn't say the language; the model only understands English";
    const UNKNOWN_NARROW: &str = "! Language not given; English-only model";
    const UNKNOWN_SHORT: &str = "! language unknown";

    #[test]
    fn an_unknown_language_is_warned_about_under_the_model() {
        for saved in [false, true] {
            let one = SavedOne::new();
            one.with(|app| {
                unknown_language(app, saved);
                for (w, h, want) in [
                    (80, 24, UNKNOWN),
                    (100, 30, UNKNOWN),
                    (50, 30, UNKNOWN_NARROW),
                ] {
                    let (s, amber, _) = drawn(app, w, h);
                    let rows: Vec<&str> = s.lines().collect();
                    let model = rows
                        .iter()
                        .position(|r| r.contains("Parakeet 0.6B"))
                        .unwrap();
                    assert!(rows[model + 1].contains(want), "{saved} {w}x{h}:\n{s}");
                    assert_eq!(s.matches('!').count(), 1, "{saved} {w}x{h}:\n{s}");
                    assert_eq!(
                        amber.replace(' ', ""),
                        want.replace(' ', ""),
                        "{saved} {w}x{h}:\n{s}"
                    );
                    let top = rows.iter().find(|r| r.contains("TRANSCRIPT")).unwrap();
                    assert!(!top.contains("language"), "{saved} {w}x{h}:\n{s}");
                }
            });
        }
    }

    /// Too narrow for either: the narrow one wraps, and none of it is lost.
    #[test]
    fn a_very_narrow_screen_wraps_the_warning() {
        let one = SavedOne::new();
        one.with(|app| {
            unknown_language(app, false);
            let (s, amber, _) = drawn(app, 30, 40);
            assert_eq!(
                amber.replace(' ', ""),
                UNKNOWN_NARROW.replace(' ', ""),
                "{s}"
            );
        });
    }

    /// A short screen leaves the model out, so the warning goes on the
    /// TRANSCRIPT box's top edge, after what's there, and takes no row.
    #[test]
    fn a_short_screen_warns_on_the_transcript_s_edge() {
        for saved in [false, true] {
            for h in [16, 13] {
                let one = SavedOne::new();
                let shown = |warn: bool| {
                    one.with(|app| {
                        unknown_language(app, saved);
                        app.opts.unknown_language = warn;
                        drawn(app, 50, h)
                    })
                };
                let (s, amber, _) = shown(true);
                let (without, _, _) = shown(false);
                let words = text::thousands(one.t.words());
                let top = s.lines().find(|r| r.contains("TRANSCRIPT")).unwrap();
                let edge = format!("TRANSCRIPT  {words} words · {UNKNOWN_SHORT} ─");
                assert!(top.contains(&edge), "{saved} {h}:\n{s}");
                assert_eq!(
                    amber.replace(' ', ""),
                    UNKNOWN_SHORT.replace(' ', ""),
                    "{saved} {h}:\n{s}"
                );
                assert!(!s.contains("Parakeet 0.6B"), "{saved} {h}:\n{s}");
                // Nothing else moved.
                let rest = |s: &str| -> Vec<String> {
                    s.lines()
                        .filter(|r| !r.contains("TRANSCRIPT"))
                        .map(String::from)
                        .collect()
                };
                assert_eq!(rest(&s), rest(&without), "{saved} {h}:\n{s}");
            }
        }
    }

    /// Room for the warning but not for what's there too: the warning, as
    /// what's there is about the words, which may not make sense.
    #[test]
    fn a_short_narrow_screen_keeps_the_warning_on_the_edge() {
        let one = SavedOne::new();
        one.with(|app| {
            unknown_language(app, true);
            let (s, amber, _) = drawn(app, 36, 16);
            let top = s.lines().find(|r| r.contains("TRANSCRIPT")).unwrap();
            assert!(
                top.contains(&format!("TRANSCRIPT  {UNKNOWN_SHORT} ─")),
                "{s}"
            );
            assert_eq!(
                amber.replace(' ', ""),
                UNKNOWN_SHORT.replace(' ', ""),
                "{s}"
            );
        });
    }

    /// Opened from a search on a short screen: the matches and the warning
    /// when there's room for both, else the warning, else what was there.
    #[test]
    fn a_short_screen_from_a_search_keeps_what_fits_on_the_edge() {
        for (w, matches, warned) in [(100, true, true), (50, false, true), (35, true, false)] {
            let one = SavedOne::new();
            one.with(|app| {
                let found = app.from_history.as_mut().unwrap().matches.take();
                unknown_language(app, true);
                app.from_history.as_mut().unwrap().matches = found;
                let (s, amber, _) = drawn(app, w, 16);
                let top = s.lines().find(|r| r.contains("TRANSCRIPT")).unwrap();
                assert_eq!(top.contains("of 4 matches"), matches, "{w}:\n{s}");
                assert_eq!(top.contains(UNKNOWN_SHORT), warned, "{w}:\n{s}");
                assert!(!s.contains("Parakeet 0.6B"), "{w}:\n{s}");
                if !warned {
                    assert!(!s.contains('!'), "{w}:\n{s}");
                    assert!(top.contains("1 of 4"), "{w}:\n{s}");
                    assert!(!amber.contains('!'), "{w}:\n{s}");
                }
            });
        }
    }

    #[test]
    fn a_known_language_is_not_warned_about() {
        for saved in [false, true] {
            for (w, h) in [(80, 24), (50, 30), (50, 16)] {
                let one = SavedOne::new();
                one.with(|app| {
                    unknown_language(app, saved);
                    app.opts.unknown_language = false;
                    let (s, amber, _) = drawn(app, w, h);
                    assert!(!s.contains('!'), "{saved} {w}x{h}:\n{s}");
                    assert!(!s.contains("language"), "{saved} {w}x{h}:\n{s}");
                    assert_eq!(amber, "", "{saved} {w}x{h}:\n{s}");
                });
            }
        }
    }

    #[test]
    fn one_made_here_names_the_model_that_made_it() {
        let one = SavedOne::new();
        one.with(|app| {
            app.opts.trail.auto = Outcome::NotNeeded;
            app.opts.trail.mac = Outcome::Used;
            for (model, want, by) in [
                (transcribe::MODEL, MODEL[0], "locally by Parakeet"),
                (
                    "an-older-model",
                    "Model: an-older-model",
                    "locally by an-older-model",
                ),
            ] {
                app.from_history.as_mut().unwrap().model = Some(model.into());
                let (s, _, _) = drawn(app, 59, 40);
                assert!(s.contains(want), "{s}");
                assert!(s.contains(by), "{s}");
                assert!(s.contains("CREATED USING"), "{s}");
            }
        });
    }

    #[test]
    fn opens_at_the_first_match_and_n_goes_to_the_next() {
        for (w, h, timestamps) in [
            (59, 40, false),
            (59, 24, true),
            (100, 30, true),
            (30, 20, false),
        ] {
            let one = SavedOne {
                timestamps,
                ..SavedOne::new()
            };
            assert_eq!(one.matches.len(), 4);
            one.with(|app| {
                for at in [1, 2, 3, 4, 1] {
                    let (s, amber, behind) = drawn(app, w, h);
                    if w >= 59 {
                        let note = format!("{at} of 4 matches for \"cables\"");
                        assert!(s.contains(&note), "{s}");
                    }
                    // The one gone to stands out, and is in view.
                    assert_eq!(behind, "cables", "{w}x{h}, {at}: {s}");
                    let others = amber.matches("cables").count();
                    assert_eq!(amber.len(), others * "cables".len(), "{amber}");
                    app.next_match();
                }
            });
        }
    }

    #[test]
    fn the_match_stays_in_view_when_the_window_changes_until_it_is_scrolled_away_from() {
        let one = SavedOne::new();
        one.with(|app| {
            for _ in 0..3 {
                app.next_match();
            }
            for (w, h) in [(100, 24), (30, 24), (59, 14), (59, 40), (24, 16), (100, 30)] {
                let (s, _, behind) = drawn(app, w, h);
                assert_eq!(behind, "cables", "{w}x{h}: {s}");
            }
            // Scrolled away from, it stays where it was put.
            app.scroll_by(isize::MIN / 2);
            assert_eq!(app.scroll, 0);
            for (w, h) in [(30, 24), (59, 24)] {
                drawn(app, w, h);
                assert_eq!(app.scroll, 0, "{w}x{h}");
            }
            // And back to it.
            app.next_match();
            app.at_match = 3;
            app.go_to_match = true;
            assert_eq!(drawn(app, 59, 24).2, "cables");
        });
    }

    /// Each on its own: a different width wraps what's above it differently,
    /// and a different height leaves less room to show it in.
    #[test]
    fn the_match_stays_in_view_when_only_one_of_them_changes() {
        let mut one = SavedOne::new();
        let para = |text: String| text::Block::Para { start: 0.0, text };
        one.t.blocks = vec![
            para("Wind is the part people forget. ".repeat(60)),
            para("The cables matter.".into()),
            para("Wind is the part people forget. ".repeat(60)),
        ];
        one.matches = find(&one.t, "cables");
        for (from, to) in [
            ((99, 30), (60, 30)),
            ((60, 30), (99, 30)),
            ((80, 50), (80, 21)),
            ((80, 21), (80, 50)),
        ] {
            one.with(|app| {
                for (w, h) in [from, to] {
                    let (s, _, behind) = drawn(app, w, h);
                    assert_eq!(behind, "cables", "{w}x{h}: {s}");
                }
            });
        }
    }

    #[test]
    fn thousands_of_matches_do_not_take_long() {
        let mut one = SavedOne::new();
        let para = |start| text::Block::Para {
            start,
            text: "cables and cables ".repeat(20),
        };
        one.t.blocks = (0..1500).map(|i| para(i as f32)).collect();
        one.matches = find(&one.t, "cables");
        assert_eq!(one.matches.len(), 60_000);
        one.with(|app| {
            let started = Instant::now();
            for w in [59, 60, 61] {
                drawn(app, w, 40);
            }
            assert!(started.elapsed() < Duration::from_secs(5));
        });
    }

    #[test]
    fn a_match_across_two_lines_is_lit_on_both() {
        let mut one = SavedOne::new();
        one.matches = find(&one.t, "presses straight down into the piers");
        one.said = "\"presses straight down into the piers\"";
        for w in 20..80 {
            one.with(|app| {
                let (s, _, behind) = drawn(app, w, 60);
                let words: String = behind.split_whitespace().collect();
                assert_eq!(words, "pressesstraightdownintothepiers", "{w}: {s}");
            });
        }
    }

    /// Lines split again for emoji drawn wider than they're counted still have
    /// the match lit where it is.
    #[test]
    fn a_match_among_wide_emoji_is_lit_where_it_is() {
        let mut one = SavedOne::new();
        one.t.blocks = vec![text::Block::Para {
            start: 0.0,
            text: "I love it ❤️❤️❤️❤️ and 1️⃣ more ⚠️ as the deck hangs from cables 👍 ❤️❤️ too."
                .into(),
        }];
        one.matches = find(&one.t, "deck hangs from cables");
        one.said = "\"deck hangs from cables\"";
        for w in 20..60 {
            one.with(|app| {
                let (s, _, behind) = drawn(app, w, 40);
                let words: String = behind.split_whitespace().collect();
                assert_eq!(words, "deckhangsfromcables", "{w}: {s}");
            });
        }
    }

    #[test]
    fn one_match_is_not_called_matches() {
        let mut one = SavedOne::new();
        one.matches.truncate(1);
        one.with(|app| {
            let (s, _, _) = drawn(app, 59, 40);
            assert!(s.contains("1 of 1 match for"), "{s}");
            app.next_match();
            assert_eq!(app.at_match, 0);
        });
        // A long search doesn't push the box's corner off.
        one.said = "\"a very long thing to have searched for, far too long for a phone\"";
        one.with(|app| {
            let (s, _, _) = drawn(app, 59, 40);
            let top = s.lines().find(|l| l.contains("TRANSCRIPT ")).unwrap();
            assert!(top.trim_end().ends_with('╮') && top.contains('…'), "{s}");
        });
    }

    /// Del or Backspace, or x on its own; never one in History's place that
    /// isn't in History.
    #[test]
    fn one_key_deletes_if_there_is_something_to_delete() {
        use ratatui::crossterm::event::KeyModifiers;
        SavedOne::new().with(|app| {
            let x = KeyEvent::from(KeyCode::Char('x'));
            for code in [KeyCode::Delete, KeyCode::Backspace, KeyCode::Char('X')] {
                assert!(app.deletes(&KeyEvent::from(code), true), "{code:?}");
            }
            // Not an x that was pasted, or one with something held.
            assert!(!app.deletes(&x, false));
            for held in [KeyModifiers::ALT, KeyModifiers::CONTROL] {
                assert!(!app.deletes(&KeyEvent::new(KeyCode::Char('x'), held), true));
            }
            for code in [KeyCode::Esc, KeyCode::Enter, KeyCode::Char('y')] {
                assert!(!app.deletes(&KeyEvent::from(code), true), "{code:?}");
            }
            app.opts.kept = false;
            assert!(!app.deletes(&KeyEvent::from(KeyCode::Delete), true));
            // There Backspace still goes back.
            let back = KeyEvent::from(KeyCode::Backspace);
            assert_eq!(leaving(&back, true), Some(Left::Back));
        });
    }

    #[test]
    fn what_is_asked_about_is_a_line_and_a_key_each() {
        let both = [Some("12 MB".to_string()), Some("231 MB".to_string())];
        assert_eq!(
            asks_to_keep(&both).as_deref(),
            Some("Keep the audio (12 MB) or the video (231 MB) too?")
        );
        let one = [Some(String::new()), None];
        assert_eq!(asks_to_keep(&one).as_deref(), Some("Keep the audio too?"));
        assert_eq!(asks_to_keep(&[None, None]), None);
        let opts = |offers| Options {
            kept: true,
            info: false,
            read: 0,
            offers,
            ..Options::for_tests()
        };
        let keys = |offers| keys_line(59, true, false, &opts(offers)).to_string();
        let all = keys(both);
        assert!(
            all.contains("Audio") && all.contains("Video") && all.contains("Del"),
            "{all}"
        );
        assert!(!keys(one).contains("Video"));
        assert!(!keys([None, None]).contains("Audio"));
    }

    /// One that's in History has no need of Save; one that isn't does.
    #[test]
    fn save_is_there_only_for_one_that_is_not_kept() {
        let opts = |kept| Options {
            kept,
            ..Options::for_tests()
        };
        let kept = keys_line(59, true, false, &opts(true)).to_string();
        assert!(kept.contains("Del") && !kept.contains("Save"), "{kept}");
        let not = keys_line(59, true, false, &opts(false)).to_string();
        assert!(not.contains("Save") && !not.contains("Del"), "{not}");
    }

    #[test]
    fn a_saved_ones_keys_fit_and_the_way_out_is_always_there() {
        for has_home in [true, false] {
            for found in [true, false] {
                let mut one = SavedOne {
                    has_home,
                    ..SavedOne::new()
                };
                if !found {
                    one.matches.clear();
                }
                one.with(|app| {
                    for w in 12..120 {
                        let line = saved_keys(app, w);
                        let keys = line.to_string();
                        assert!(line.width() <= w || w < 20, "{w}: {keys}");
                        let out = if has_home { "Back" } else { "Quit" };
                        assert!(keys.contains(out), "{w}: {keys}");
                        assert!(has_home || !keys.contains("Back"), "{keys}");
                    }
                    // On a phone, everything but Scroll.
                    let keys = saved_keys(app, 59).to_string();
                    for key in ["Copy", "Delete", "Quit"] {
                        assert!(keys.contains(key), "{keys}");
                    }
                    assert_eq!(keys.contains("Next"), found, "{keys}");
                    let all = saved_keys(app, 100).to_string();
                    assert!(all.contains("Scroll") && !all.contains("Save"), "{all}");
                });
            }
        }
    }

    fn made_here() -> Trail {
        Trail {
            captions: Outcome::Nothing("none"),
            auto: Outcome::Nothing("no punctuation"),
            mac: Outcome::Used,
        }
    }

    #[test]
    fn the_model_s_language_is_never_cut_off() {
        for w in 24..=70 {
            let s = working_screen(&listening(), w, 60);
            let flat = s.replace(['│', '\n'], " ");
            assert!(flat.contains("English"), "{w}:\n{s}");
        }
        // On one line where there's room, with less said on a phone.
        for (w, want) in [
            (59, "Model: NVIDIA Parakeet 0.6B, English"),
            (40, "Model: Parakeet 0.6B, English"),
            (30, "Parakeet 0.6B, English"),
        ] {
            let s = working_screen(&listening(), w, 60);
            assert!(s.contains(want), "missing {want:?} at {w} in:\n{s}");
        }
    }

    #[test]
    fn how_long_it_took_is_never_cut_off() {
        let mut t = transcript(Source::Parakeet);
        t.duration = Some(5025.0);
        for w in 26..=70 {
            let s = screen(&t, made_here(), Some(161.0), w, 60);
            assert!(s.contains("2:41"), "{w}:\n{s}");
            assert!(s.contains("English"), "{w}:\n{s}");
        }
    }

    #[test]
    fn the_first_copy_is_not_again() {
        assert_eq!(copied_words(false), "Copied to your clipboard");
        assert_eq!(copied_words(true), "Copied again");
    }

    /// Scrolled from top to bottom, at any width, the screen shows every
    /// character of the transcript, in order, once.
    #[test]
    fn scrolling_shows_all_of_it_at_any_width() {
        let mut t = transcript(Source::Parakeet);
        let long = "pneumonoultramicroscopicsilicovolcanoconiosis";
        let words = format!(
            "So that that was very very good. It's $10,000, or 3.5% at 10:30am, on \
             https://example.com/{long}?a=b&c=d#{long} — a well-known, twenty-first-century \
             café, 日本語のテキスト 👍 “quoted” naïve e\u{301}toile ❤️❤️❤️❤️ and ⚠️ 1️⃣ 2️⃣ too. "
        );
        t.blocks = vec![
            text::Block::Heading("A heading that is long enough to need wrapping".into()),
            text::Block::Para {
                start: 0.0,
                text: words.repeat(4),
            },
            text::Block::Heading("The end".into()),
            text::Block::Para {
                start: 61.0,
                text: format!("{long} and the very last words."),
            },
        ];
        let squash = |s: &str| s.split_whitespace().collect::<String>();
        let want: String = t
            .blocks
            .iter()
            .map(|b| match b {
                text::Block::Heading(s) | text::Block::Para { text: s, .. } => squash(s),
            })
            .collect();
        for (w, h) in [
            (120, 40),
            (80, 24),
            (45, 30),
            (40, 24),
            (30, 20),
            (24, 16),
            (16, 14),
        ] {
            let opts = Options {
                offers: [None, None],
                keeping: Vec::new(),
                kept: false,
                info: false,
                read: 0,
                text_only: false,
                timestamps: false,
                trail: made_here(),
                transcribed_in: None,
                save_dir: None,
                saved: None,
                unknown_language: false,
                other_language: None,
                under: None,
                videos: Vec::new(),
                looking: None,
            };
            let mut app = App {
                t: &t,
                opts,
                scroll: 0,
                wrapped_for: 0,
                lines: Vec::new(),
                page: 1,
                from_history: None,
                at_match: 0,
                go_to_match: false,
                on_match: false,
                video: None,
                link_copied: None,
                link_last: false,
                status: (String::new(), green()),
                copied: false,
                saved_here: None,
                has_home: false,
            };
            // Each line as it's drawn at the top of the box, and then, at the
            // bottom, the rest of the box.
            let mut seen = String::new();
            let mut steps = 0;
            loop {
                steps += 1;
                assert!(steps < 1000, "never gets to the end: {w} by {h}");
                // A new screen each time: this one leaves what was there
                // before in the hidden half of a wide character.
                let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
                term.draw(|f| draw(f, &mut app)).unwrap();
                let s = as_text(&term);
                let rows: Vec<&str> = s.lines().collect();
                let top = rows.iter().position(|r| r.contains("TRANSCRIPT ")).unwrap();
                let inside: Vec<String> = rows[top + 1..]
                    .iter()
                    .take_while(|r| !r.trim_start().starts_with('╰'))
                    .map(|r| r.trim().trim_matches('│').to_string())
                    .collect();
                if app.scroll < app.max_scroll() {
                    seen += &inside[0];
                    app.scroll_by(1);
                } else {
                    seen += &inside.concat();
                    break;
                }
            }
            assert_eq!(squash(&seen), want, "{w} by {h}");
        }
    }

    /// However narrow, no line is drawn wider than there's room for.
    #[test]
    fn lines_are_never_too_wide() {
        let says = "I love this ❤️❤️❤️❤️ and 1️⃣ more word, ⚠️ 日本語 👍 at the end of it all.";
        let mut t = transcript(Source::Parakeet);
        t.blocks = vec![text::Block::Para {
            start: 0.0,
            text: says.into(),
        }];
        for width in 2..60 {
            let mut app = App {
                t: &t,
                opts: Options {
                    offers: [None, None],
                    keeping: Vec::new(),
                    kept: false,
                    info: false,
                    read: 0,
                    text_only: false,
                    timestamps: false,
                    trail: made_here(),
                    transcribed_in: None,
                    save_dir: None,
                    saved: None,
                    unknown_language: false,
                    other_language: None,
                    under: None,
                    videos: Vec::new(),
                    looking: None,
                },
                scroll: 0,
                wrapped_for: 0,
                lines: Vec::new(),
                page: 1,
                from_history: None,
                at_match: 0,
                go_to_match: false,
                on_match: false,
                video: None,
                link_copied: None,
                link_last: false,
                status: (String::new(), green()),
                copied: false,
                saved_here: None,
                has_home: false,
            };
            app.rewrap(width);
            for line in &app.lines {
                let line = &line.words;
                let drawn = Line::from(line.as_str()).width();
                assert!(drawn <= width as usize, "{line} is {drawn}, not {width}");
            }
            let all: String = app.lines.iter().map(|l| l.words.as_str()).collect();
            let squash = |s: &str| s.split_whitespace().collect::<String>();
            assert_eq!(squash(&all), squash(says));
        }
    }
}
