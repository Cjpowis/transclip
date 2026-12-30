//! The home screen: one frame with a box to paste a link in, what there is to
//! say about the last thing that was pasted, and the newest transcripts.

use std::time::Duration;

use anyhow::Result;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind};
use ratatui::style::{Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::{DefaultTerminal, Frame};

use crate::dates::{Day, When};
use crate::field::{Edit, Field, Look};
use crate::history::Listed;
use crate::icons::Icons;
use crate::look::{self, ENTER, LINK, MUTED, RED, boxed, capped, cut, green, keys_on_edge};
use crate::progress::CROSS;
use crate::settings::Settings;
use crate::typing::{Run, right_behind, typed};
use crate::{Plain, cleanup, text, viewer};

pub const HEADING: &str = "Get the words from video and audio";
/// The same, for a screen too narrow for that.
const HEADING_SHORT: &str = "Words from video and audio";
pub const PLACEHOLDER: &str = "Paste a link…";
/// After that, fainter: the kind of link that goes in.
const EXAMPLE: &str = "YouTube, Facebook or podcasts";

/// How many of the newest transcripts are read, at most: more than a
/// screen holds.
pub const RECENT: usize = 100;

/// How many Recent showed before it filled the screen: Overview shows only
/// beside at least as many.
const RECENT_BEFORE: usize = 5;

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
    /// A transcript, by its place in Recent.
    Open(usize),
    /// Pin or unpin one, by its place in Recent.
    Pin(usize),
    /// Its search.
    History,
    /// Its list, where letters are keys.
    HistoryList,
    Options,
    Quit,
}

/// What was asked for.
#[derive(Debug, PartialEq, Eq)]
pub enum Asked {
    /// What's in the box.
    Link(String),
    /// A transcript from Recent.
    Open(i64),
    /// Pin or unpin a transcript's video.
    Pin(i64),
    /// Its search.
    History,
    /// Its list, where letters are keys.
    HistoryList,
    Options,
    Quit,
}

/// A row of Recent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Chosen {
    One(usize),
    /// The way to the rest.
    History,
}

/// The newest transcripts, and how many there are altogether.
#[derive(Clone, Default)]
pub struct Recent {
    /// Pinned to the top, the last pinned first.
    pub pinned: Vec<Listed>,
    /// The rest, newest first.
    pub rows: Vec<Listed>,
    pub count: usize,
    pub today: Option<Day>,
    /// Words in all of them.
    pub words: usize,
    /// How much room the history takes.
    pub bytes: u64,
    /// When the last was made.
    pub last: Option<When>,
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
            today: Some(at("2026-01-01 12:00").day),
            words: 8807,
            bytes: 240_000,
            last: Some(at("2026-01-01 11:00")),
            copies: Default::default(),
        }
    }
}

pub struct Home {
    field: Field,
    under: Under,
    /// Read while looking for the rest of a paste, but not part of it.
    next: Option<Event>,
    recent: Recent,
    /// What's chosen in Recent. None while typing goes in the box.
    chosen: Option<Chosen>,
    /// How many transcripts there was room to show, pinned ones included.
    shown: usize,
    /// How many of those are pinned ones.
    pins_shown: usize,
    /// What Options says.
    settings: Settings,
    /// Every key, shown over the screen.
    help: bool,
}

impl Home {
    pub fn new() -> Home {
        Home {
            field: Field::new(),
            under: Under::Nothing,
            next: None,
            recent: Recent::default(),
            chosen: None,
            shown: 0,
            pins_shown: 0,
            settings: Settings::default(),
            help: false,
        }
    }

    /// The first in Recent chosen, as a preview shows it.
    pub fn choose_first(&mut self) {
        self.chosen = Some(Chosen::One(0));
    }

    /// What Options says, from now on.
    pub fn set_settings(&mut self, settings: Settings) {
        self.settings = settings;
        self.recent = folded(std::mem::take(&mut self.recent), self.settings.pins_most);
    }

    /// A quiet note under the box, leaving what's in it and what's chosen.
    pub fn tell(&mut self, note: &str) {
        self.under = Under::Note(note.to_string());
    }

    /// The transcript at a place in Recent: the pinned ones first.
    fn at(&self, i: usize) -> Option<&Listed> {
        if i < self.pins_shown {
            self.recent.pinned.get(i)
        } else {
            self.recent.rows.get(i - self.pins_shown)
        }
    }

    /// Whether the one at a place in Recent is pinned.
    pub fn pinned_at(&self, i: usize) -> bool {
        i < self.pins_shown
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
        if let Some(Chosen::One(at)) = self.chosen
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
                self.chosen = Some(Chosen::One(now));
            }
        }
        self.recent = recent;
        if self.recent.rows.is_empty() && self.recent.pinned.is_empty() {
            self.chosen = None;
        }
    }

    /// Show the home screen until something's asked for.
    pub fn ask(&mut self, terminal: &mut DefaultTerminal) -> Result<Asked> {
        self.field.touch();
        self.drop_what_was_for_a_video();
        loop {
            let cursor = self.field.blink();
            cleanup::draw(terminal, |f| self.draw(f, cursor))?;
            let event = match self.next.take() {
                Some(event) => event,
                None if event::poll(Duration::from_millis(250))? => event::read()?,
                None => continue,
            };
            match self.take(event, &mut right_behind) {
                Act::Nothing => {}
                Act::Go => return Ok(Asked::Link(self.field.text().to_string())),
                // Ctrl-C came right behind, so that's what's wanted.
                Act::Open(_) | Act::Pin(_) | Act::History | Act::HistoryList | Act::Options
                    if self.quitting() =>
                {
                    return Ok(Asked::Quit);
                }
                Act::Open(at) => {
                    if let Some(row) = self.at(at) {
                        return Ok(Asked::Open(row.id));
                    }
                }
                Act::Pin(at) => {
                    if let Some(row) = self.at(at) {
                        return Ok(Asked::Pin(row.id));
                    }
                }
                Act::History => return Ok(Asked::History),
                Act::HistoryList => return Ok(Asked::HistoryList),
                Act::Options => return Ok(Asked::Options),
                Act::Quit => return Ok(Asked::Quit),
            }
        }
    }

    fn quitting(&self) -> bool {
        matches!(&self.next, Some(Event::Key(k)) if viewer::is_ctrl_c(k))
    }

    /// `behind` gives the event that follows within a time, if one does.
    fn take(&mut self, event: Event, behind: &mut impl FnMut(Duration) -> Option<Event>) -> Act {
        if self.help && matches!(&event, Event::Key(k) if k.kind == KeyEventKind::Press) {
            self.help = false;
            return Act::Nothing;
        }
        match event {
            Event::Paste(pasted) => {
                self.paste(&pasted);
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
        // O on its own, where it wouldn't go in the box. Not a word typed
        // too fast for a person: that's a paste without its markers.
        if self.o_opens_options() && !run.enter && matches!(run.words.as_str(), "o" | "O") {
            return Act::Options;
        }
        // The same for H and History, which knows the rest of a link when one
        // follows; ? and every key, / and History's search, and P for pinning.
        if self.o_opens_options() && !run.enter && matches!(run.words.as_str(), "h" | "H") {
            return Act::HistoryList;
        }
        if self.o_opens_options() && !run.enter && run.words == "?" {
            self.help = true;
            return Act::Nothing;
        }
        if self.o_opens_options() && !run.enter && run.words == "/" {
            return Act::History;
        }
        if let Some(Chosen::One(at)) = self.chosen
            && self.settings.pins_most > 0
            && !run.enter
            && matches!(run.words.as_str(), "p" | "P")
        {
            return Act::Pin(at);
        }
        if run.is_a_link() {
            self.paste(&run.words);
        } else if let Some(at) = self.chosen {
            return if !run.words.is_empty() && run.words.chars().all(|c| c == 'q') {
                Act::Quit
            } else if !run.enter {
                Act::Nothing
            } else {
                match at {
                    Chosen::One(at) => Act::Open(at),
                    Chosen::History => Act::History,
                }
            };
        } else {
            self.insert(&run.words);
        }
        if run.enter && !self.field.text().trim().is_empty() {
            Act::Go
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
            self.chosen = match (k.code, at) {
                (KeyCode::Up, Chosen::One(0)) => None,
                (KeyCode::Up, Chosen::One(at)) => Some(Chosen::One(at - 1)),
                (KeyCode::Up, Chosen::History) => Some(Chosen::One(last)),
                (KeyCode::Down, Chosen::One(at)) if at < last => Some(Chosen::One(at + 1)),
                (KeyCode::Down | KeyCode::End, _) => Some(Chosen::History),
                (KeyCode::Home, _) => Some(Chosen::One(0)),
                (KeyCode::Esc | KeyCode::Backspace, _) => None,
                _ => Some(at),
            };
            self.field.touch();
            return Act::Nothing;
        }
        match k.code {
            KeyCode::Esc if self.field.is_empty() => return Act::Quit,
            KeyCode::Esc => self.clear(),
            KeyCode::Down if self.shown > 0 => self.chosen = Some(Chosen::One(0)),
            _ => {
                if self.field.key(k) == Edit::Changed {
                    self.under = Under::Nothing;
                }
            }
        }
        Act::Nothing
    }

    /// Whether O on its own opens Options: not once it would go in the box.
    fn o_opens_options(&self) -> bool {
        self.chosen.is_some() || self.field.is_empty()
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
        let area = capped(f.area());
        let width = area.width.saturating_sub(4).max(10) as usize;
        let height = area.height.saturating_sub(2) as usize;
        let lines = self.page(width, height, Some(cursor), false);
        let keys: Vec<(&str, &str)> = match self.chosen {
            Some(Chosen::One(at)) if self.settings.pins_most > 0 => vec![
                ("↑↓", "Choose"),
                (ENTER, "Open"),
                ("P", if self.pinned_at(at) { "Unpin" } else { "Pin" }),
                ("Esc", "Back"),
            ],
            Some(_) => vec![("↑↓", "Choose"), (ENTER, "Open"), ("Esc", "Back")],
            None if self.shown > 0 => vec![(ENTER, "Go"), ("↓", "Recent"), ("Esc", "Quit")],
            None => vec![(ENTER, "Go"), ("Esc", "Quit")],
        };
        // History and Options on the right, closer together on a phone, or
        // else Options, if there's room beside the other keys.
        let roomy = keys_on_edge(&keys);
        let both = [("H", "History"), OPTIONS];
        let mut choices = Vec::new();
        if self.recent.count > 0 {
            choices.push((roomy.clone(), on_edge(&both)));
            choices.extend([false, true].map(|close| closer(&keys, &both, close)));
        }
        choices.push((roomy.clone(), on_edge(&[OPTIONS])));
        let fits =
            |(left, right): &(Line, Line)| left.width() + right.width() + 3 <= area.width as usize;
        let found = choices.into_iter().find(fits);
        let frame = boxed("TRANSCLIP", None);
        let frame = match found.filter(|_| self.o_opens_options()) {
            Some((left, right)) => frame.title_bottom(left).title_bottom(right.right_aligned()),
            None => frame.title_bottom(roomy),
        };
        // The whole window, whatever's in it.
        f.render_widget(ratatui::widgets::Paragraph::new(lines).block(frame), area);
        if self.help {
            look::key_help(
                f,
                area,
                &[
                    (ENTER, "Get the words from the link in the box"),
                    ("↓", "Go into Recent"),
                    ("↑↓", "Choose a video"),
                    (ENTER, "Open the one chosen"),
                    ("P", "Pin it to the top, or unpin it"),
                    ("H", "History: all your transcripts, to sort and more"),
                    ("/", "Search all your transcripts"),
                    ("O", "Options"),
                    ("Esc", "Back, or quit"),
                ],
            );
        }
    }

    /// What's in the frame, `width` by `height`. `focus`: whether the box has
    /// it, and if so whether its cursor is showing. A preview, for Options,
    /// has no heading, no message, no way to History and a short Overview.
    pub fn page(
        &mut self,
        width: usize,
        height: usize,
        focus: Option<bool>,
        preview: bool,
    ) -> Vec<Line<'static>> {
        let field = Look {
            label: "",
            placeholder: PLACEHOLDER,
            mark: self.settings.icons.link_mark(),
            hint: EXAMPLE,
            key: Some(ENTER),
            focus: focus.filter(|_| self.chosen.is_none()),
        };
        let field = self.field.lines(width, &field);
        // The box always shows. On a short screen what goes first is
        // Overview, then Recent, from its end, then the heading, then the end
        // of a long message.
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
        let heading = !preview && spare(2);
        let mut lines = Vec::new();
        if heading {
            lines.extend([self.heading(width), Line::default()]);
        }
        lines.extend(field);
        if under_gap {
            lines.push(Line::default());
        }
        lines.extend(under);
        let (list, bottom) = self.recent_lines(width, room, preview);
        lines.extend(list);
        // What's left goes between the list and Overview; a preview's short
        // Overview stays right under the list.
        let after = if preview { 0 } else { bottom.len() };
        if preview {
            lines.extend(bottom.iter().cloned());
        }
        while lines.len() + after < height {
            lines.push(Line::default());
        }
        if !preview {
            lines.extend(bottom);
        }
        lines
    }

    /// The heading, with the icons chosen in Options at the right if they fit.
    fn heading(&self, width: usize) -> Line<'static> {
        let heading = match Span::raw(HEADING) {
            whole if whole.width() <= width => whole.bold(),
            _ => Span::raw(HEADING_SHORT).bold(),
        };
        let gap = width.saturating_sub(heading.width() + self.settings.icons.width());
        if self.settings.icons == Icons::Off || gap < 2 {
            return Line::from(heading);
        }
        Line::from(
            [
                vec![heading, Span::raw(" ".repeat(gap))],
                self.settings.icons.spans(),
            ]
            .concat(),
        )
    }

    /// Recent: the pinned ones, then the newest, as many as there's room
    /// for, then the way to the rest; and what goes at the bottom, Overview.
    /// Remembers how many were shown.
    fn recent_lines(
        &mut self,
        width: usize,
        room: usize,
        preview: bool,
    ) -> (Vec<Line<'static>>, Vec<Line<'static>>) {
        let none = |me: &mut Home| {
            me.shown = 0;
            me.pins_shown = 0;
            me.chosen = None;
            (Vec::new(), Vec::new())
        };
        let Some(today) = self.recent.today else {
            return none(self);
        };
        let pins_all = self.pins_wanted(&self.recent);
        let rest_all = match self.settings.shown {
            0 => self.recent.rows.len(),
            n => n.min(self.recent.rows.len()),
        };
        if pins_all + rest_all == 0 {
            return none(self);
        }
        let gap = usize::from(self.settings.spaced);
        // Lines for p pinned and r more: a gap between each, if wanted, and
        // a faint line in the gap between the two.
        let list = |p: usize, r: usize| {
            let each = |n: usize| if n == 0 { 0 } else { n + gap * (n - 1) };
            each(p) + each(r) + usize::from(p > 0 && r > 0)
        };
        let bottom = if preview {
            vec![self.summary(width)]
        } else if self.settings.overview {
            self.overview(width)
        } else {
            Vec::new()
        };
        let space = if preview { 0 } else { self.settings.gap };
        let history = usize::from(!preview);
        let fit = |with_bottom: bool, full: bool| {
            let fixed = 2
                + if full { 3 } else { 0 }
                + history
                + if with_bottom { bottom.len() + space } else { 0 };
            let rows = room.saturating_sub(fixed);
            let mut p = 0;
            while p < pins_all && list(p + 1, 0) <= rows {
                p += 1;
            }
            let mut r = 0;
            while r < rest_all && list(p, r + 1) <= rows {
                r += 1;
            }
            (p, r)
        };
        // Overview only beside as many as Recent showed before there was one,
        // so that a taller screen never shows fewer; the names of the columns
        // only with room for them uncut.
        let enough = (pins_all + rest_all).min(RECENT_BEFORE);
        let wide = {
            let rows: Vec<Listed> = self.recent.pinned[..pins_all]
                .iter()
                .chain(&self.recent.rows[..rest_all])
                .cloned()
                .collect();
            let when: Vec<String> = rows.iter().map(|r| r.when.day.short(today)).collect();
            Table::new(&rows, &when, width).title > "NAME OF VIDEO".len()
        };
        let (with_bottom, full, (p, r)) = [(true, true), (false, true), (false, false)]
            .into_iter()
            .filter(|(_, f)| wide || !f)
            .map(|(b, f)| (b && !bottom.is_empty(), f, fit(b && !bottom.is_empty(), f)))
            .find(|(_, _, (p, r))| p + r >= enough)
            .unwrap_or((false, false, fit(false, false)));
        if p + r == 0 {
            return none(self);
        }
        self.pins_shown = p;
        self.shown = p + r;
        if let Some(Chosen::One(at)) = &mut self.chosen {
            *at = (*at).min(self.shown - 1);
        }
        let rows: Vec<Listed> = self.recent.pinned[..p]
            .iter()
            .chain(&self.recent.rows[..r])
            .cloned()
            .collect();
        let when: Vec<String> = rows.iter().map(|r| r.when.day.short(today)).collect();
        let table = Table::new(&rows, &when, width);
        let mut lines = vec![Line::default(), table.recent()];
        if full {
            let mark = (p > 0).then(|| self.settings.icons.pin_mark()).flatten();
            let label = if p > 0 {
                self.settings.pin_label.as_str()
            } else {
                ""
            };
            lines.extend([table.names(), table.bar(mark, label)]);
        }
        for (i, (row, when)) in rows.iter().zip(&when).enumerate() {
            if i > 0 && i == p {
                lines.push(table.line(look::fainter()));
            } else if i > 0 && gap > 0 {
                lines.push(Line::default());
            }
            let chosen = self.chosen == Some(Chosen::One(i));
            let copies = self.recent.copies.get(&row.id).copied().unwrap_or(1);
            lines.push(table.row(row, when, self.settings.icons, chosen, copies));
        }
        if full {
            lines.push(table.line(look::quiet()));
        }
        if !preview {
            let all = match self.recent.count {
                1 => "1 transcript in History".to_string(),
                n => format!("All {} transcripts in History", text::thousands(n)),
            };
            let chosen = self.chosen == Some(Chosen::History);
            let style = if chosen {
                picked()
            } else {
                Style::new().fg(LINK)
            };
            lines.push(Line::from(vec![
                marker(chosen),
                Span::styled(
                    format!(" › {}", cut(&all, table.span.saturating_sub(2))),
                    style,
                ),
            ]));
        }
        (lines, if with_bottom { bottom } else { Vec::new() })
    }

    /// At the bottom of the front screen: the totals, and how to search.
    fn overview(&self, width: usize) -> Vec<Line<'static>> {
        let span = width.saturating_sub(3);
        let faint = Style::new().fg(look::faint());
        let words = "Overview";
        let head = Line::from(vec![
            Span::raw("  "),
            Span::styled("─ ", quiet()),
            // Light, like Recent: a section's name.
            Span::styled(words, look::text()),
            Span::raw(" "),
            Span::styled("─".repeat(span.saturating_sub(words.len() + 3)), quiet()),
        ]);
        let last = match (self.recent.last, self.recent.today) {
            (Some(last), Some(today)) => format!("{} {}", last.day.short(today), last.clock()),
            _ => "—".into(),
        };
        let stat = |a: &str, av: String, b: &str, bv: String| {
            Line::from(vec![
                Span::raw("    "),
                Span::styled(format!("{a:<13}"), faint),
                Span::styled(format!("{av:<12}"), look::text()),
                Span::styled(format!("{b:<10}"), faint),
                Span::styled(bv, look::text()),
            ])
        };
        vec![
            head,
            stat(
                "Transcripts",
                text::thousands(self.recent.count),
                "Words",
                text::thousands(self.recent.words),
            ),
            stat("Storage", size(self.recent.bytes), "Last one", last),
            Line::default(),
            Line::from(vec![
                Span::styled("    H", look::key_style()),
                Span::styled(" for History, ", faint),
                Span::styled("/", look::key_style()),
                Span::styled(" to search all your transcripts", faint),
            ]),
            Line::default(),
        ]
    }

    /// Overview in a line, for a preview.
    fn summary(&self, width: usize) -> Line<'static> {
        let span = width.saturating_sub(3);
        let left = format!(
            "{} transcripts · {} words",
            text::thousands(self.recent.count),
            short_number(self.recent.words)
        );
        let right = match (self.recent.last, self.recent.today) {
            (Some(last), Some(today)) => format!("last one: {}", last.day.short(today)),
            _ => String::new(),
        };
        let gap = span
            .saturating_sub(left.len() + right.chars().count())
            .max(1);
        Line::styled(
            format!("  {left}{}{right}", " ".repeat(gap)),
            Style::new().fg(look::faint()),
        )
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

const OPTIONS: (&str, &str) = ("O", "Options");

/// Keys for the right of the bottom edge.
fn on_edge(keys: &[(&str, &str)]) -> Line<'static> {
    let mut spans = look::keys(keys, 2).spans;
    spans.extend([Span::raw(" "), Span::styled("─", quiet())]);
    Line::from(spans)
}

/// Keys for the left and right of the bottom edge with less space between
/// them, and with `close`, less between each key and its word too.
fn closer(
    left: &[(&str, &str)],
    right: &[(&str, &str)],
    close: bool,
) -> (Line<'static>, Line<'static>) {
    let keys = |keys| {
        let mut spans = look::keys(keys, 1).spans;
        for key in spans.iter_mut().step_by(3).filter(|_| close) {
            key.content = key.content.trim_end().to_string().into();
        }
        spans
    };
    let line = || Span::styled("─", quiet());
    let mut start = vec![line()];
    start.extend(keys(left));
    start.push(Span::raw(" "));
    let mut end = keys(right);
    end.extend([Span::raw(" "), line()]);
    (Line::from(start), Line::from(end))
}

fn quiet() -> Style {
    Style::new().fg(look::quiet())
}

/// The row that's chosen: green and bold.
fn picked() -> Style {
    Style::new().fg(green()).add_modifier(Modifier::BOLD)
}

/// A slim green bar at the left of the row that's chosen.
fn marker(chosen: bool) -> Span<'static> {
    if chosen {
        Span::styled("▌", Style::new().fg(green()))
    } else {
        Span::raw(" ")
    }
}

/// Recent as columns, two columns in from the box's left edge (room for the
/// marker) and one in from its right. A title takes the same width in every
/// row, so each "…" is in the same place, with a gap before the numbers.
struct Table {
    /// How wide it is, from the marker's gap to the end of the dates.
    span: usize,
    /// How wide each title is.
    title: usize,
    /// How wide the words and the date columns are, if words are shown.
    words: Option<usize>,
    date: usize,
}

/// Between the titles and what's on the right of them, and between columns.
const GUTTER: usize = 3;

impl Table {
    fn new(rows: &[Listed], when: &[String], width: usize) -> Table {
        let wide = textwrap::core::display_width;
        let span = width.saturating_sub(3);
        let date = when
            .iter()
            .map(|w| wide(w))
            .chain([wide("DATE")])
            .max()
            .unwrap_or(0);
        let words = rows
            .iter()
            .map(|r| wide(&text::thousands(r.words)))
            .chain([wide("WORDS")])
            .max()
            .unwrap_or(0);
        // A narrow screen leaves out how many words, as it always has.
        let words = (width >= 45).then_some(words);
        let right = date + words.map_or(0, |w| w + GUTTER);
        let title = span.saturating_sub(2 + GUTTER + right);
        Table {
            span,
            title,
            words,
            date,
        }
    }

    /// "Recent", and a line from it to the end.
    fn recent(&self) -> Line<'static> {
        let word = "Recent";
        Line::from(vec![
            Span::raw("  "),
            Span::styled("─ ", quiet()),
            Span::styled(word, look::text()),
            Span::raw(" "),
            Span::styled(
                "─".repeat(self.span.saturating_sub(word.len() + 3)),
                quiet(),
            ),
        ])
    }

    /// The names of the columns, faint.
    fn names(&self) -> Line<'static> {
        let names = format!(
            "    {}{}",
            fit("NAME OF VIDEO", self.title),
            self.right("WORDS", "DATE")
        );
        Line::styled(names, Style::new().fg(look::faint()))
    }

    /// What's on the right of a row: how many words and when.
    fn right(&self, words: &str, date: &str) -> String {
        let gap = " ".repeat(GUTTER);
        let date = format!("{date:>w$}", w = self.date);
        match self.words {
            Some(w) => format!("{gap}{words:<w$}{gap}{date}"),
            None => format!("{gap}{date}"),
        }
    }

    fn row(
        &self,
        r: &Listed,
        when: &str,
        icons: Icons,
        chosen: bool,
        copies: usize,
    ) -> Line<'static> {
        let style = if chosen { picked() } else { look::text() };
        let mark = icons.site_mark(&r.site);
        // Without a mark, where it's from goes after the title, as before.
        let title = if mark.is_some() {
            r.title.clone()
        } else {
            shown_title(r)
        };
        let words = match r.words {
            1 => "1".to_string(),
            n => text::thousands(n),
        };
        // A small count after the title of a video done more than once.
        let chip = (copies > 1).then(|| format!(" ×{copies} "));
        let room = self
            .title
            .saturating_sub(chip.as_ref().map_or(0, |c| c.chars().count() + 1));
        let mut spans = vec![
            marker(chosen),
            Span::raw(" "),
            mark.unwrap_or_else(|| Span::raw(" ")),
            Span::raw(" "),
        ];
        match chip {
            Some(chip) => {
                let t = cut(&title, room);
                let pad = self
                    .title
                    .saturating_sub(Span::raw(t.as_str()).width() + chip.chars().count() + 1);
                spans.extend([
                    Span::styled(t, style),
                    Span::raw(" "),
                    Span::styled(
                        chip,
                        look::text()
                            .bold()
                            .bg(ratatui::style::Color::Rgb(44, 50, 72)),
                    ),
                    Span::styled(" ".repeat(pad) + &self.right(&words, when), style),
                ]);
            }
            None => spans.push(Span::styled(
                fit(&title, self.title) + &self.right(&words, when),
                style,
            )),
        }
        let line = Line::from(spans);
        if chosen {
            // A soft band right across, behind it.
            Line::from(
                line.spans
                    .into_iter()
                    .map(|s| s.patch_style(Style::new().bg(look::band())))
                    .collect::<Vec<_>>(),
            )
        } else {
            line
        }
    }

    /// The line under the names of the columns: with the pin and its label
    /// at the left, over pinned ones.
    fn bar(&self, mark: Option<Span<'static>>, label: &str) -> Line<'static> {
        let faint = Style::new().fg(look::faint());
        let mut spans = vec![Span::raw("  ")];
        let mut used = 0;
        if let Some(mark) = mark {
            used += mark.width() + 1;
            spans.extend([mark.patch_style(faint), Span::raw(" ")]);
        }
        if !label.is_empty() {
            used += Span::raw(label).width() + 1;
            spans.extend([Span::styled(label.to_string(), faint), Span::raw(" ")]);
        }
        spans.push(Span::styled(
            "─".repeat(self.span.saturating_sub(used)),
            quiet(),
        ));
        Line::from(spans)
    }

    /// A line right across, in `colour`.
    fn line(&self, colour: ratatui::style::Color) -> Line<'static> {
        Line::from(vec![
            Span::raw("  "),
            Span::styled("─".repeat(self.span), Style::new().fg(colour)),
        ])
    }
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

/// "1.4 MB", "820 KB".
fn size(bytes: u64) -> String {
    if bytes >= 1_000_000 {
        format!("{:.1} MB", bytes as f64 / 1_000_000.0)
    } else {
        format!("{} KB", bytes.div_ceil(1000))
    }
}

/// "142k", "8,807".
fn short_number(n: usize) -> String {
    if n >= 10_000 {
        format!("{}k", n / 1000)
    } else {
        text::thousands(n)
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
            "╭─ TRANSCLIP ─────────────────────────────────────────────╮",
            "│ Get the words from video and audio           ▶   f   ♪  │",
            "│                                                         │",
            "│ ╭─────────────────────────────────────────────────────╮ │",
            "│ │  🔗  Paste a link…  YouTube, Facebook or podcasts  ⏎ │ │",
            "│ ╰─────────────────────────────────────────────────────╯ │",
            "╰─ ⏎  Go   Esc  Quit ──────────────────────── O  Options ─╯",
        ];
        assert_eq!(frame(&mut Home::new(), 59, 30), want);
    }

    /// The heading's row, at the phone's width.
    #[cfg(not(windows))]
    fn heading_at_phone_width(icons: Icons) -> String {
        let mut home = Home::new();
        home.set_settings(Settings {
            icons,
            ..Settings::default()
        });
        frame(&mut home, 59, 30)[1].clone()
    }

    #[cfg(not(windows))]
    #[test]
    fn the_icons_chosen_in_options_end_where_the_box_does() {
        let row = |gap: usize, icons: &str| format!("│ {HEADING}{}{icons} │", " ".repeat(gap));
        assert_eq!(heading_at_phone_width(Icons::Off), row(21, ""));
        assert_eq!(
            heading_at_phone_width(Icons::Small),
            row(16, "\u{f05c3} \u{f020c} \u{f0994}")
        );
        assert_eq!(
            heading_at_phone_width(Icons::Spaced),
            row(13, "\u{f05c3}  \u{f020c}  \u{f0994} ")
        );
        assert_eq!(
            heading_at_phone_width(Icons::Badges),
            row(10, " ▶   f   ♪ ")
        );
    }

    #[test]
    fn a_narrow_screen_leaves_the_icons_off_but_keeps_the_heading() {
        for (w, shown, heading) in [
            (51, true, HEADING),
            (50, false, HEADING),
            (38, false, HEADING),
            (37, false, HEADING_SHORT),
            (30, false, HEADING_SHORT),
        ] {
            let rows = frame(&mut Home::new(), w, 30);
            assert!(rows[1].contains(heading), "{rows:#?}");
            assert_eq!(rows[1].contains(" f "), shown, "{rows:#?}");
        }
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

    #[test]
    fn h_opens_history_on_its_list_while_the_box_is_empty() {
        for c in ['h', 'H'] {
            let mut home = Home::new();
            home.show_recent(five());
            let h = press(KeyCode::Char(c));
            assert_eq!(home.take(h.clone(), &mut nothing_behind), Act::HistoryList);
            // In Recent too.
            frame(&mut home, 59, 30);
            home.key(&KeyCode::Down.into());
            assert_eq!(home.take(h.clone(), &mut nothing_behind), Act::HistoryList);
            // With something in the box, it goes in there.
            let mut home = with("https://youtu.be/");
            home.take(h, &mut nothing_behind);
            assert_eq!(home.field.text(), format!("https://youtu.be/{c}"));
        }
        // / still goes to the search.
        let slash = press(KeyCode::Char('/'));
        assert_eq!(Home::new().take(slash, &mut nothing_behind), Act::History);
    }

    #[test]
    fn history_is_offered_beside_options_when_there_is_one_and_room() {
        let mut home = Home::new();
        home.show_recent(five());
        let edge = |home: &mut Home, w| frame(home, w, 30).last().unwrap().clone();
        assert!(edge(&mut home, 100).contains("H  History   O  Options"));
        // On a phone they're closer together, and Overview says so too.
        let phone = frame(&mut home, 59, 40).join("\n");
        assert!(phone.contains("H  History  O  Options"), "{phone}");
        assert!(
            phone.contains("H for History, / to search all your transcripts"),
            "{phone}"
        );
        // At every width the other keys are all there, and so is Options
        // wherever it was before (Enter is a word on Windows, so wider).
        let more = ENTER.chars().count() as u16 - 1;
        for w in 30..=100 {
            let edge = edge(&mut home, w + more);
            assert!(edge.ends_with('╯') || w < 35, "{edge}");
            for word in ["Go", "Recent", "Quit"] {
                assert!(edge.contains(word) || w < 35, "{w}: {edge}");
            }
            assert_eq!(edge.contains("History"), w >= 53, "{w}: {edge}");
            assert_eq!(edge.contains("Options"), w >= 48, "{w}: {edge}");
        }
        // Not once H would go in the box.
        let mut typed = with("https://youtu.be/");
        typed.show_recent(five());
        assert!(!edge(&mut typed, 100).contains("History"));
        // With none kept there's nothing to open.
        assert!(!edge(&mut Home::new(), 100).contains("History"));
    }

    #[test]
    fn options_is_offered_only_while_o_would_open_it() {
        let edge = |home: &mut Home| frame(home, 59, 30).last().unwrap().clone();
        assert!(edge(&mut Home::new()).contains("O  Options"));
        assert!(!edge(&mut with("https://youtu.be/")).contains("Options"));
        // Not where there's no room for it beside the other keys (Enter is a
        // word on Windows, so they're wider there).
        let keys = keys_on_edge(&[(ENTER, "Go"), ("Esc", "Quit")]).width();
        let room = (keys + on_edge(&[OPTIONS]).width() + 3) as u16;
        let edge = |w| frame(&mut Home::new(), w, 30).last().unwrap().clone();
        assert!(edge(room).contains("Options"));
        assert!(!edge(room - 1).contains("Options"));
    }

    #[test]
    fn the_home_screen_fits_its_contents_at_any_width() {
        for w in [100, 59, 45, 30] {
            let rows = frame(&mut Home::new(), w, 30);
            assert_eq!(rows.len(), 7, "{rows:#?}");
            for want in ["TRANSCLIP", HEADING, "Paste a link", "Go", "Quit"] {
                assert!(
                    rows.iter().any(|r| r.contains(want)) || w < 45,
                    "missing {want:?} in:\n{rows:#?}"
                );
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
            "╭─ TRANSCLIP ─────────────────────────────────────────────╮",
            "│ Get the words from video and audio           ▶   f   ♪  │",
            "│                                                         │",
            "│ ╭─────────────────────────────────────────────────────╮ │",
            "│ │ https://www.youtube.com/results?search_query=a    ⏎ │ │",
            "│ ╰─────────────────────────────────────────────────────╯ │",
            "│                                                         │",
            "│ ✗ That's a hashtag page, not a video.                   │",
            "╰─ ⏎  Go   Esc  Quit ─────────────────────────────────────╯",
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
        assert!(rows[at + 3].contains("Quit"), "{rows:#?}");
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
        assert_eq!(home.take(enter(), &mut nothing_behind), Act::Nothing);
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
    fn recent_is_under_the_box_in_columns() {
        let mut home = Home::new();
        home.show_recent(five());
        let want = [
            "╭─ TRANSCLIP ─────────────────────────────────────────────╮",
            "│ Get the words from video and audio           ▶   f   ♪  │",
            "│                                                         │",
            "│ ╭─────────────────────────────────────────────────────╮ │",
            "│ │  🔗  Paste a link…  YouTube, Facebook or podcasts  ⏎ │ │",
            "│ ╰─────────────────────────────────────────────────────╯ │",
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
            "│   › All 142 transcripts in History                      │",
            "╰─ ⏎  Go  ↓  Recent  Esc  Quit ── H  History  O  Options ─╯",
        ];
        assert_eq!(frame(&mut home, 59, 30), want);
        // Every title takes the same width: each "…" is in the same place.
        let ends: Vec<usize> = want
            .iter()
            .filter(|r| is_transcript(r))
            .filter_map(|r| r.chars().position(|c| c == '…'))
            .collect();
        assert!(
            ends.len() > 1 && ends.iter().all(|e| *e == ends[0]),
            "{ends:?}"
        );
        // With no older dates, the titles have the room those would take.
        home.show_recent(recent(&[(
            "How bridges hold themselves up",
            2277,
            "2026-11-23 15:02",
        )]));
        let all = frame(&mut home, 59, 30).join("\n");
        let row = "│   ▶ How bridges hold themselves up       2,277   today  │";
        assert!(all.contains(row), "{all}");
        // What's said about the last thing pasted comes first.
        home.answer("That video is private.");
        let rows = frame(&mut home, 59, 30);
        let at = |words: &str| rows.iter().position(|r| r.contains(words)).unwrap();
        assert!(at("That video is private.") < at("Recent"));
    }

    /// Pinned ones on top, under the pin and its label on the grey bar, a
    /// faint line, then the rest; a video done more than once says so; and
    /// with room, Overview at the bottom.
    #[test]
    fn pinned_ones_sit_on_top_and_overview_at_the_bottom() {
        let mut home = Home::new();
        let mut recent = five();
        let mut pinned = recent.rows[4].clone();
        pinned.id = 1;
        pinned.title = "Kept for later".into();
        recent.pinned = vec![pinned];
        recent.copies.insert(10, 3);
        recent.words = 10_757;
        recent.bytes = 1_400_000;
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
        assert!(rows[at("Later")].contains("Later ───"), "{rows:#?}");
        assert!(at("NAME OF VIDEO") < at("Later"));
        assert!(at("Later") < at("Kept for later"));
        assert!(at("Kept for later") < at("How bridges"));
        let between = &rows[at("Kept for later") + 1];
        assert!(between.contains("────"), "{rows:#?}");
        assert!(rows[at("How bridges")].contains("×3"), "{rows:#?}");
        assert!(!rows[at("Google's Neon")].contains('×'), "{rows:#?}");
        assert!(at("All 142") < at("─ Overview ─"));
        let stats = &rows[at("Transcripts ")];
        assert!(stats.contains("142") && stats.contains("10,757"), "{stats}");
        assert!(rows[at("Storage")].contains("1.4 MB"), "{rows:#?}");
        assert!(at("to search all your transcripts") > at("Storage"));

        // P pins the one chosen; with pinning off, it's just a letter.
        home.take(press(KeyCode::Down), &mut nothing_behind);
        home.take(press(KeyCode::Down), &mut nothing_behind);
        let p = home.take(press(KeyCode::Char('P')), &mut nothing_behind);
        assert_eq!(p, Act::Pin(1));
        assert!(!home.pinned_at(1) && home.pinned_at(0));
        home.set_settings(Settings {
            pins_most: 0,
            ..Settings::default()
        });
        // It goes back among the rest, where it would be unpinned.
        let rows = frame(&mut home, 59, 50);
        let at = |words: &str| rows.iter().position(|r| r.contains(words));
        assert_eq!(at("Later ─"), None, "{rows:#?}");
        assert!(at("Kept for later") > at("Arches: the oldest"), "{rows:#?}");
        assert_ne!(
            home.take(press(KeyCode::Char('p')), &mut nothing_behind),
            Act::Pin(0)
        );
    }

    #[test]
    fn a_short_or_narrow_screen_leaves_out_the_column_names_first() {
        let mut home = Home::new();
        home.show_recent(five());
        let names = |home: &mut Home, w, h| frame(home, w, h).iter().any(|r| r.contains("NAME OF"));
        assert!(names(&mut home, 59, 30));
        // Short: Recent, the transcripts and the way to the rest.
        assert!(!names(&mut home, 59, 14));
        assert!(
            frame(&mut home, 59, 14)
                .iter()
                .any(|r| r.contains("All 142"))
        );
        // Narrow: no room for the names without cutting them.
        assert!(!names(&mut home, 30, 30));
    }

    #[test]
    fn each_transcript_shows_where_its_video_is_from_as_options_says() {
        let mut home = Home::new();
        let mut facebook = five();
        facebook.rows[0].site = crate::platform::Site::Known(crate::platform::Platform::Facebook);
        facebook.rows[0].title = "Stop Saying Lice!".into();
        home.show_recent(facebook);
        let first = |home: &mut Home| frame(home, 59, 30)[10].clone();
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
    fn with_nothing_kept_there_is_no_recent() {
        let mut home = Home::new();
        home.show_recent(Recent::default());
        assert_eq!(frame(&mut home, 59, 30).len(), 7);
        assert_eq!(home.key(&KeyCode::Down.into()), Act::Nothing);
        assert_eq!(home.chosen, None);
    }

    #[test]
    fn one_transcript_is_not_called_all_of_them() {
        let mut home = Home::new();
        home.show_recent(Recent {
            count: 1,
            ..recent(&[("One", 1, "2026-11-23 15:02")])
        });
        let all = frame(&mut home, 59, 30).join("\n");
        assert!(all.contains("› 1 transcript in History"), "{all}");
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
        for (w, overview) in [30, 45, 59, 100]
            .into_iter()
            .flat_map(|w| [(w, true), (w, false)])
        {
            let mut home = Home::new();
            home.set_settings(Settings {
                overview,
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
            assert_eq!(before, 5, "{w} {overview}");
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
        assert!(all.contains("Open   P  Pin   Esc  Back"), "{all}");
        press(&mut home, KeyCode::Up);
        assert_eq!(bar(&mut home, 59, 30), None);

        // Down to the last, which is all of them, and no further.
        for _ in 0..9 {
            press(&mut home, KeyCode::Down);
        }
        assert!(bar(&mut home, 59, 30).unwrap().contains("All 142"));
        assert_eq!(press(&mut home, KeyCode::Enter), Act::History);
        press(&mut home, KeyCode::Up);
        assert_eq!(press(&mut home, KeyCode::Enter), Act::Open(4));

        // Esc goes back a step, and only then quits.
        for back in [KeyCode::Esc, KeyCode::Backspace] {
            home.chosen = Some(Chosen::One(3));
            assert_eq!(press(&mut home, back), Act::Nothing);
            assert_eq!(home.chosen, None);
        }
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
        assert_eq!(home.chosen, Some(Chosen::One(0)));
        let q = home.take(press(KeyCode::Char('q')), &mut nothing_behind);
        assert_eq!(q, Act::Quit);
        let link = "https://youtu.be/abc123XYZ_0";
        home.take(Event::Paste(link.into()), &mut nothing_behind);
        assert_eq!((home.field.text(), home.chosen), (link, None));
        // However it arrives.
        home.clear();
        home.chosen = Some(Chosen::One(2));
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
        home.chosen = Some(Chosen::One(3));
        home.show_recent(five());
        frame(&mut home, 59, 30);
        assert_eq!(home.chosen, Some(Chosen::One(3)));
        // One fewer, as when that one was deleted.
        let mut fewer = five();
        fewer.rows.pop();
        home.chosen = Some(Chosen::One(4));
        home.show_recent(fewer);
        frame(&mut home, 59, 30);
        assert_eq!(home.chosen, Some(Chosen::One(3)));
        // History stays chosen, however many there are above it.
        home.chosen = Some(Chosen::History);
        let mut shown = Vec::new();
        for h in [12, 30, 11, 40] {
            frame(&mut home, 59, h);
            assert_eq!(home.chosen, Some(Chosen::History));
            shown.push(home.shown);
            assert!(bar(&mut home, 59, h).unwrap().contains("All 142"));
            let go = home.take(press(KeyCode::Enter), &mut nothing_behind);
            assert_eq!(go, Act::History);
        }
        assert!(shown[0] < shown[1] && shown[2] < shown[3], "{shown:?}");
        // And one that's still shown stays chosen when there's more room.
        frame(&mut home, 59, 12);
        home.chosen = Some(Chosen::One(1));
        frame(&mut home, 59, 30);
        assert_eq!(home.chosen, Some(Chosen::One(1)));
        home.show_recent(Recent::default());
        assert_eq!(home.chosen, None);
    }

    #[test]
    fn the_same_transcript_stays_chosen_when_another_is_saved_elsewhere() {
        let mut home = Home::new();
        home.show_recent(five());
        frame(&mut home, 59, 30);
        home.chosen = Some(Chosen::One(1));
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
        assert_eq!(home.chosen, Some(Chosen::One(2)));
        assert!(bar(&mut home, 59, 30).unwrap().contains("Google's Neon"));
        // One that has gone leaves the place it had.
        home.show_recent(Recent {
            rows: five().rows.split_off(2),
            ..five()
        });
        frame(&mut home, 59, 30);
        assert_eq!(home.chosen, Some(Chosen::One(2)));
    }

    #[test]
    fn ctrl_c_right_behind_enter_in_recent_quits() {
        let mut home = Home::new();
        home.show_recent(five());
        frame(&mut home, 59, 30);
        home.chosen = Some(Chosen::One(0));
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
                    home.chosen = (ticks > 0).then_some(Chosen::History);
                    if ticks > 0 {
                        assert!(bar(&mut home, w, h).unwrap().contains("142"));
                    }
                }
            }
        }
    }
}
