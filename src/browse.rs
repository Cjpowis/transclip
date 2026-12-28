//! The History screen: every video, newest first under dates or sorted
//! another way, with a box at the top to search them with, and what can be
//! done to one or several at once: pin, choose the copy to use, delete with
//! a moment to undo it.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::Result;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, MouseEventKind};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::{DefaultTerminal, Frame};

use crate::dates::Day;
use crate::field::{Edit, Field, Look};
use crate::history::{History, Hits, Kept, Listed, Search, Trouble, briefly};
use crate::look::{
    self, AMBER, ENTER, MUTED, RED, banded, capped, cut, green, keys_on_edge, marker, page,
    sort_menu,
};
use crate::progress::CROSS;
use crate::settings::Settings;
use crate::text;
use crate::typing::{Run, right_behind, typed};
use crate::{cleanup, viewer};

/// What was asked for.
pub enum Asked {
    /// A transcript, and what was being searched for.
    Open(i64, Option<Search>),
    /// This much of a link, for the box on the home screen.
    Link(String),
    Back,
    Quit,
}

#[derive(Debug, PartialEq, Eq)]
enum Act {
    Nothing,
    /// What's in the box changed.
    Search,
    /// It's a link, but for its h: that opened History.
    Link,
    Open,
    Back,
    Quit,
}

/// The ways the list can be sorted.
pub const SORTS: [&str; 13] = [
    "Newest first",
    "Oldest first",
    "Most words",
    "Fewest words",
    "Longest video",
    "Shortest video",
    "Title A to Z",
    "YouTube, Facebook, Podcasts",
    "By channel",
    "Most words a minute",
    "Fewest words a minute",
    "Fastest channels",
    "Slowest channels",
];
const HINTS: [&str; 13] = [
    "▼ date",
    "▲ date",
    "▼ words",
    "▲ words",
    "▼ length",
    "▲ length",
    "",
    "",
    "",
    "▼ speed",
    "▲ speed",
    "▼ speed",
    "▲ speed",
];

/// A row of the list: a video, or one of its copies under it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Entry {
    Video(usize),
    Copy(usize, usize),
}

/// Being asked before it's done.
struct Confirm {
    ids: Vec<i64>,
    question: String,
    /// What's said once it's done.
    done: String,
}

/// Deleted, but not for good until `until`: undone, they come back.
struct Pending {
    ids: Vec<i64>,
    said: String,
    from: Instant,
    until: Instant,
}

/// What a search found.
struct Found {
    search: Search,
    ids: Vec<i64>,
    /// What to show under those seen so far.
    under: HashMap<i64, Under>,
}

/// What a search found in one transcript.
#[derive(Clone)]
struct Under {
    hits: Hits,
    /// The text of the paragraph with the first of them, and where they are
    /// in it.
    words: String,
    parts: Vec<Range<usize>>,
}

pub struct Browse {
    field: Field,
    /// Read, or to be done, but not taken in yet.
    next: VecDeque<Event>,
    /// Every copy of every video, for searching.
    all: Vec<Listed>,
    /// Where each is in that.
    places: HashMap<i64, usize>,
    videos: Vec<Kept>,
    /// The video each copy is of.
    video_of: HashMap<i64, usize>,
    /// Pinned videos.
    pins: Vec<String>,
    today: Day,
    /// While there's something in the box.
    found: Option<Found>,
    /// What's in the box couldn't be looked for, so there's nothing to open.
    failed: bool,
    /// Something that went wrong.
    problem: Option<String>,
    /// Something done, said quietly until the next key.
    note: Option<String>,
    chosen: usize,
    /// The first line of the list that's shown.
    top: usize,
    /// How many rows to move by a page.
    page: usize,
    settings: Settings,
    /// Whether keys are for the list, rather than typing in the box.
    in_list: bool,
    /// Videos whose copies are shown under them.
    open: HashSet<String>,
    /// Videos chosen to do something to together.
    picked: HashSet<String>,
    /// The rows of the list, as last made.
    entries: Vec<Entry>,
    confirm: Option<Confirm>,
    pending: Option<Pending>,
    /// The sort menu, open, with the one highlighted.
    sorting: Option<usize>,
    help: bool,
    /// Where the sort chosen is remembered, with what's chosen in Options.
    kept_in: Option<PathBuf>,
}

impl Browse {
    pub fn new(history: &History) -> Result<Browse, Trouble> {
        let mut browse = Browse {
            field: Field::new(),
            next: VecDeque::new(),
            all: Vec::new(),
            places: HashMap::new(),
            videos: Vec::new(),
            video_of: HashMap::new(),
            pins: Vec::new(),
            today: history.today()?,
            found: None,
            failed: false,
            problem: None,
            note: None,
            chosen: 0,
            top: 0,
            page: 1,
            settings: Settings::kept(),
            kept_in: crate::icons::path(),
            in_list: false,
            open: HashSet::new(),
            picked: HashSet::new(),
            entries: Vec::new(),
            confirm: None,
            pending: None,
            sorting: None,
            help: false,
        };
        browse.read(history)?;
        Ok(browse)
    }

    /// Start on the list, where letters are keys, rather than in the search.
    pub fn start_in_list(&mut self) {
        self.in_list = !self.all.is_empty();
    }

    /// Read it all again.
    fn read(&mut self, history: &History) -> Result<(), Trouble> {
        self.all = history.all()?;
        self.places = places(&self.all);
        self.videos = history.videos()?;
        self.video_of = self
            .videos
            .iter()
            .enumerate()
            .flat_map(|(i, v)| v.copies.iter().map(move |c| (c.id, i)))
            .collect();
        self.pins = history.pins()?;
        self.today = history.today()?;
        self.rebuild();
        Ok(())
    }

    /// After one was opened, and maybe deleted. What was chosen stays so if
    /// it's still there, and otherwise the one that has taken its place is.
    pub fn refresh(&mut self, history: &History) -> Result<(), Trouble> {
        let id = self.chosen_id();
        self.read(history)?;
        self.search(history);
        let ids = self.ids();
        self.chosen = id
            .and_then(|id| ids.iter().position(|i| *i == id))
            .unwrap_or(self.chosen)
            .min(ids.len().saturating_sub(1));
        Ok(())
    }

    /// Say what went wrong, until something else is done.
    pub fn say(&mut self, problem: String) {
        self.problem = Some(problem);
    }

    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }

    fn hidden(&self, id: i64) -> bool {
        self.pending.as_ref().is_some_and(|p| p.ids.contains(&id))
    }

    /// A video's copies that aren't waiting to be deleted, and which of them
    /// is the one to use.
    fn shown_copies(&self, v: &Kept) -> (Vec<usize>, Option<usize>) {
        let shown: Vec<usize> = (0..v.copies.len())
            .filter(|c| !self.hidden(v.copies[*c].id))
            .collect();
        let main = if shown.contains(&v.main) {
            Some(v.main)
        } else {
            shown.first().copied()
        };
        (shown, main)
    }

    /// The videos to list, sorted and under headings.
    fn groups(&self) -> Vec<(String, Vec<usize>)> {
        let mut order: Vec<usize> = (0..self.videos.len())
            .filter(|i| self.shown_copies(&self.videos[*i]).1.is_some())
            .collect();
        let main = |i: usize| {
            let v = &self.videos[i];
            &v.copies[self.shown_copies(v).1.unwrap_or(0)]
        };
        let time = |l: &Listed| {
            let d = l.when.day;
            (d.year, d.month, d.day, l.when.hour, l.when.minute)
        };
        let length = |i: usize| self.videos[i].length.map(|s| s as u64);
        // Words a minute: the default copy's words over the video's length.
        let speed = |i: usize| -> Option<u64> {
            let secs = self.videos[i].length.filter(|s| *s >= 1.0)?;
            Some((main(i).words as f64 / (secs / 60.0)).round() as u64)
        };
        // A channel's: all its videos' words over all their minutes, so a
        // long one counts for more than a short one.
        let mut channel_speed: HashMap<String, (f64, f64, usize)> = HashMap::new();
        for i in &order {
            if let (Some(c), Some(secs)) = (&self.videos[*i].channel, self.videos[*i].length) {
                let e = channel_speed.entry(c.clone()).or_default();
                e.0 += main(*i).words as f64;
                e.1 += secs / 60.0;
                e.2 += 1;
            }
        }
        let chan = |i: usize| -> Option<(u64, String, usize)> {
            let c = self.videos[i].channel.clone()?;
            let (words, mins, n) = channel_speed.get(&c)?;
            (*mins > 0.0).then(|| ((words / mins).round() as u64, c, *n))
        };
        match self.settings.sort {
            9 => order.sort_by_key(|i| (speed(*i).is_none(), std::cmp::Reverse(speed(*i)))),
            10 => order.sort_by_key(|i| (speed(*i).is_none(), speed(*i))),
            11 => order.sort_by_key(|i| {
                let c = chan(*i);
                (
                    c.is_none(),
                    std::cmp::Reverse(c.as_ref().map(|c| c.0)),
                    c.map(|c| c.1),
                    std::cmp::Reverse(speed(*i)),
                )
            }),
            12 => order.sort_by_key(|i| {
                let c = chan(*i);
                (
                    c.is_none(),
                    c.as_ref().map(|c| c.0),
                    c.map(|c| c.1),
                    speed(*i),
                )
            }),
            1 => order.sort_by_key(|i| time(main(*i))),
            2 => order.sort_by_key(|i| std::cmp::Reverse(main(*i).words)),
            3 => order.sort_by_key(|i| main(*i).words),
            4 => order.sort_by_key(|i| (length(*i).is_none(), std::cmp::Reverse(length(*i)))),
            5 => order.sort_by_key(|i| (length(*i).is_none(), length(*i))),
            6 => order.sort_by_key(|i| main(*i).title.to_lowercase()),
            7 => order.sort_by_key(|i| {
                let site = main(*i).site.name().to_string();
                let rank = match site.as_str() {
                    "YouTube" => 0,
                    "Facebook" => 1,
                    "Apple Podcasts" => 2,
                    _ => 3,
                };
                (rank, std::cmp::Reverse(time(main(*i))))
            }),
            8 => order.sort_by_key(|i| {
                let channel = self.videos[*i].channel.clone().map(|c| c.to_lowercase());
                (
                    channel.is_none(),
                    channel,
                    std::cmp::Reverse(time(main(*i))),
                )
            }),
            _ => order.sort_by_key(|i| std::cmp::Reverse(time(main(*i)))),
        }
        let heading = |i: usize| -> String {
            let l = main(i);
            match self.settings.sort {
                2 | 3 => match l.words {
                    5000.. => "5,000 words or more".into(),
                    1000..5000 => "1,000 to 4,999 words".into(),
                    _ => "Under 1,000 words".into(),
                },
                4 | 5 => match length(i) {
                    Some(1200..) => "20 minutes or more".into(),
                    Some(300..1200) => "5 to 20 minutes".into(),
                    Some(_) => "Under 5 minutes".into(),
                    None => "Length not known".into(),
                },
                6 => l
                    .title
                    .chars()
                    .find(|c| c.is_alphanumeric())
                    .filter(|c| c.is_alphabetic())
                    .map_or("#".into(), |c| c.to_uppercase().to_string()),
                7 => match l.site.name() {
                    "" => "Other sites".into(),
                    name => name.to_string(),
                },
                8 => self.videos[i]
                    .channel
                    .clone()
                    .unwrap_or_else(|| "Channel not known".into()),
                9 | 10 => match speed(i) {
                    Some(181..) => "Fast · over 180 words a minute".into(),
                    Some(130..=180) => "Steady · 130 to 180".into(),
                    Some(_) => "Slow · under 130".into(),
                    None => "Length not known".into(),
                },
                11 | 12 => match chan(i) {
                    Some((avg, c, 1)) => format!("{c} · {avg} a minute · 1 video"),
                    Some((avg, c, n)) => format!("{c} · {avg} a minute · {n} videos"),
                    None => "Speed not known".into(),
                },
                _ => l.when.day.heading(self.today),
            }
        };
        let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
        for i in order {
            let h = heading(i);
            match groups.last_mut() {
                Some((last, list)) if *last == h => list.push(i),
                _ => groups.push((h, vec![i])),
            }
        }
        groups
    }

    /// Make the rows again, after anything that changes them.
    fn rebuild(&mut self) {
        let mut entries = Vec::new();
        for (_, list) in self.groups() {
            for v in list {
                entries.push(Entry::Video(v));
                let kept = &self.videos[v];
                let (shown, _) = self.shown_copies(kept);
                if shown.len() > 1 && self.open.contains(&kept.key) {
                    entries.extend(shown.into_iter().map(|c| Entry::Copy(v, c)));
                }
            }
        }
        self.entries = entries;
        // A search lists its hits, which can be more than there are rows.
        self.chosen = self.chosen.min(self.ids().len().saturating_sub(1));
    }

    fn ids(&self) -> Vec<i64> {
        match &self.found {
            Some(found) => found
                .ids
                .iter()
                .copied()
                .filter(|id| !self.hidden(*id))
                .collect(),
            None if self.failed => Vec::new(),
            None => self.entries.iter().map(|e| self.id_of(*e)).collect(),
        }
    }

    fn id_of(&self, e: Entry) -> i64 {
        match e {
            Entry::Video(v) => {
                let kept = &self.videos[v];
                kept.copies[self.shown_copies(kept).1.unwrap_or(0)].id
            }
            Entry::Copy(v, c) => self.videos[v].copies[c].id,
        }
    }

    /// The row chosen, while it's the whole list that's shown: not what a
    /// search found, or nothing after one that failed.
    fn list_entry(&self) -> Option<Entry> {
        self.entries
            .get(self.chosen)
            .copied()
            .filter(|_| self.found.is_none() && !self.failed)
    }

    fn chosen_id(&self) -> Option<i64> {
        self.ids().get(self.chosen).copied()
    }

    /// The video of the row that's chosen.
    fn chosen_video(&self) -> Option<usize> {
        match &self.found {
            Some(_) => self
                .chosen_id()
                .and_then(|id| self.video_of.get(&id).copied()),
            None if self.failed => None,
            None => self.entries.get(self.chosen).map(|e| match e {
                Entry::Video(v) | Entry::Copy(v, _) => *v,
            }),
        }
    }

    /// Show it until something's asked for. What was said yes to deleting
    /// is deleted however it's left, the screen going wrong included.
    pub fn ask(&mut self, terminal: &mut DefaultTerminal, history: &History) -> Result<Asked> {
        let asked = self.asking(terminal, history);
        if asked.is_err() {
            self.finish_deleting(history);
        }
        asked
    }

    fn asking(&mut self, terminal: &mut DefaultTerminal, history: &History) -> Result<Asked> {
        self.field.touch();
        self.drop_what_was_for_a_transcript();
        loop {
            // The time to undo has run out.
            if self
                .pending
                .as_ref()
                .is_some_and(|p| Instant::now() >= p.until)
            {
                self.finish_deleting(history);
            }
            let cursor = self.field.blink();
            cleanup::on_screen(|| terminal.draw(|f| self.draw(f, history, cursor)))?;
            let event = match self.next.pop_front() {
                Some(event) => event,
                None if event::poll(Duration::from_millis(200))? => event::read()?,
                None => continue,
            };
            self.hears(&event);
            match self.take(event, history, &mut right_behind) {
                Act::Nothing => {}
                Act::Search => self.look_again(history),
                Act::Open | Act::Link if self.quitting() => {
                    self.finish_deleting(history);
                    return Ok(Asked::Quit);
                }
                Act::Open => {
                    if let Some(id) = self.chosen_id() {
                        self.finish_deleting(history);
                        let search = self.found.as_ref().map(|f| f.search.clone());
                        return Ok(Asked::Open(id, search));
                    }
                }
                Act::Link => {
                    self.finish_deleting(history);
                    return Ok(Asked::Link(format!("h{}", self.field.text())));
                }
                Act::Back => {
                    self.finish_deleting(history);
                    return Ok(Asked::Back);
                }
                Act::Quit => {
                    self.finish_deleting(history);
                    return Ok(Asked::Quit);
                }
            }
        }
    }

    /// What's in the box changed: look for it, from the top. What was picked
    /// is let go, so nothing that isn't shown can be deleted with what is.
    fn look_again(&mut self, history: &History) {
        self.problem = None;
        self.picked.clear();
        self.search(history);
        (self.chosen, self.top) = (0, 0);
    }

    /// Delete for good what's waiting to be.
    fn finish_deleting(&mut self, history: &History) {
        if let Some(p) = self.pending.take() {
            if let Err(e) = history.delete_ids(&p.ids) {
                self.problem = Some(format!("Couldn't delete: {e}"));
            }
            let _ = self.read(history);
            self.search(history);
        }
    }

    /// What's said goes once a key is pressed or something is pasted, but not
    /// when one is let go: Windows says that too, and the Enter that came
    /// back here would be let go at once. It stays until what couldn't be
    /// looked for has been changed.
    fn hears(&mut self, event: &Event) {
        let pressed = match event {
            Event::Key(k) => k.kind == KeyEventKind::Press,
            Event::Paste(_) => true,
            _ => false,
        };
        if pressed && !self.failed {
            self.problem = None;
        }
        if pressed {
            self.note = None;
        }
    }

    /// A key that came right behind Enter was for what it opened, not for here
    /// on coming back.
    fn drop_what_was_for_a_transcript(&mut self) {
        self.next
            .retain(|e| matches!(e, Event::Key(k) if viewer::is_ctrl_c(k)));
    }

    /// Ctrl-C came right behind, so that's what's wanted.
    fn quitting(&self) -> bool {
        let quits = |e: &Event| matches!(e, Event::Key(k) if viewer::is_ctrl_c(k));
        self.next.iter().any(quits)
    }

    fn take(
        &mut self,
        event: Event,
        history: &History,
        behind: &mut impl FnMut(Duration) -> Option<Event>,
    ) -> Act {
        match event {
            Event::Paste(pasted) => {
                self.in_list = false;
                self.insert(pasted.trim())
            }
            Event::Mouse(m) => {
                match m.kind {
                    MouseEventKind::ScrollDown => self.move_by(1),
                    MouseEventKind::ScrollUp => self.move_by(-1),
                    _ => {}
                }
                Act::Nothing
            }
            Event::Key(k) if k.kind == KeyEventKind::Press => {
                if viewer::is_ctrl_c(&k) {
                    return Act::Quit;
                }
                if self.help {
                    self.help = false;
                    return Act::Nothing;
                }
                if self.sorting.is_some() {
                    return self.sort_key(&k, history);
                }
                if self.confirm.is_some() {
                    // Only a plain y on its own says yes: not Ctrl-Y, or one
                    // at the start of a paste that came as keys.
                    let yes = match k.code {
                        KeyCode::Char(c @ ('y' | 'Y')) if !crate::typing::held(&k) => {
                            let run = Run::from(c, behind);
                            self.next.extend(run.next);
                            run.words.chars().count() == 1 && !run.enter
                        }
                        _ => false,
                    };
                    return self.confirm_key(yes, history);
                }
                let letter = matches!(k.code, KeyCode::Char(_)) && !crate::typing::held(&k);
                match typed(&k) {
                    // In the list a letter on its own does something; several
                    // at once are a paste that came as keys (on Windows), so
                    // its letters aren't keys, and it goes in the box.
                    Some(first) if self.in_list && letter => {
                        let run = Run::from(first, behind);
                        if run.words.chars().count() == 1
                            && !run.enter
                            && let Some(act) = self.list_key(&k, history)
                        {
                            self.next.extend(run.next);
                            return act;
                        }
                        self.typed_run(run)
                    }
                    _ if self.in_list
                        && let Some(act) = self.list_key(&k, history) =>
                    {
                        act
                    }
                    Some(first) => {
                        let run = Run::from(first, behind);
                        self.typed_run(run)
                    }
                    None => self.key(&k),
                }
            }
            _ => Act::Nothing,
        }
    }

    /// What was typed goes in the box.
    fn typed_run(&mut self, run: Run) -> Act {
        self.in_list = false;
        self.next.extend(run.next);
        let act = self.insert(&run.words);
        if !run.enter || act == Act::Link {
            act
        } else if act == Act::Search {
            // Enter on what was typed a moment before opens it once it's been
            // looked for.
            self.next.push_front(Event::Key(KeyCode::Enter.into()));
            act
        } else {
            Act::Open
        }
    }

    fn insert(&mut self, words: &str) -> Act {
        let typed = self.field.insert(words);
        let box_starts = |link: &str| self.field.text().starts_with(link);
        if box_starts("ttps://") || box_starts("ttp://") {
            Act::Link
        } else if typed {
            Act::Search
        } else {
            Act::Nothing
        }
    }

    /// A key while the list has them. None: it's for the box after all.
    fn list_key(&mut self, k: &KeyEvent, history: &History) -> Option<Act> {
        let held = crate::typing::held(k);
        let video = self.chosen_video();
        let entry = self.list_entry();
        // A search lists transcripts, not videos with their copies.
        let whole_list = self.found.is_none() && !self.failed;
        let copies_hidden = "Clear the search to see a video's copies.";
        match (k.code, typed(k)) {
            (KeyCode::Esc, _) if !self.picked.is_empty() => self.picked.clear(),
            (KeyCode::Esc, _) => return Some(Act::Back),
            (KeyCode::Enter, _) => return Some(Act::Open),
            (KeyCode::Right | KeyCode::Left, _) if !whole_list => {
                self.note = Some(copies_hidden.into());
            }
            (KeyCode::Right, _) => {
                if let Some(v) = video
                    && self.videos[v].copies.len() > 1
                {
                    self.open.insert(self.videos[v].key.clone());
                    self.rebuild();
                }
            }
            (KeyCode::Left, _) => {
                if let Some(v) = video {
                    self.open.remove(&self.videos[v].key);
                    self.rebuild();
                    if let Some(at) = self.entries.iter().position(|e| *e == Entry::Video(v)) {
                        self.chosen = at;
                    }
                }
            }
            (_, Some(_)) if held => return None,
            (_, Some('/')) => self.in_list = false,
            (_, Some('s')) => self.sorting = Some(self.settings.sort as usize),
            (_, Some('?')) => self.help = true,
            (_, Some(' ')) => {
                if let Some(v) = video {
                    let key = self.videos[v].key.clone();
                    if !self.picked.remove(&key) {
                        self.picked.insert(key);
                    }
                    self.move_by(1);
                }
            }
            (_, Some('a')) => {
                let videos: Vec<usize> = match &self.found {
                    Some(_) => self
                        .ids()
                        .iter()
                        .filter_map(|id| self.video_of.get(id).copied())
                        .collect(),
                    None => self
                        .entries
                        .iter()
                        .filter_map(|e| match e {
                            Entry::Video(v) => Some(*v),
                            Entry::Copy(..) => None,
                        })
                        .collect(),
                };
                for v in videos {
                    self.picked.insert(self.videos[v].key.clone());
                }
            }
            (_, Some('p' | 'P')) => {
                if let Some(v) = video {
                    self.pin(v, history);
                }
            }
            (_, Some('u')) if self.pending.is_some() => {
                self.pending = None;
                self.note = Some("Brought back.".into());
                self.rebuild();
            }
            (_, Some('d' | 'o')) if !whole_list => self.note = Some(copies_hidden.into()),
            (_, Some('d')) => match entry {
                Some(Entry::Copy(v, c)) => {
                    let id = self.videos[v].copies[c].id;
                    match history.choose_id(id) {
                        Ok(()) => {
                            let _ = self.read(history);
                            self.note = Some("That copy is now the default.".into());
                        }
                        Err(e) => self.problem = Some(format!("Couldn't choose it: {e}")),
                    }
                }
                _ => self.note = Some("Open a video's copies with → to choose the default.".into()),
            },
            (_, Some('x')) => self.ask_to_delete(),
            (_, Some('o')) => {
                if let Some(v) = video {
                    let kept = &self.videos[v];
                    let (shown, main) = self.shown_copies(kept);
                    let others: Vec<i64> = shown
                        .iter()
                        .filter(|c| Some(**c) != main)
                        .map(|c| kept.copies[*c].id)
                        .collect();
                    match others.len() {
                        0 => self.note = Some("It has only the one copy.".into()),
                        n => {
                            let copies = if n == 1 {
                                "copy".to_string()
                            } else {
                                format!("{n} copies")
                            };
                            self.confirm = Some(Confirm {
                                ids: others,
                                question: format!(
                                    "Delete the other {copies}? The ⭐ one stays. y or n?"
                                ),
                                done: format!("Deleted the other {copies}."),
                            });
                        }
                    }
                }
            }
            (_, Some(_)) => return None,
            _ => return None,
        }
        Some(Act::Nothing)
    }

    /// Pin or unpin a video.
    fn pin(&mut self, v: usize, history: &History) {
        let key = self.videos[v].key.clone();
        let mut pins = self.pins.clone();
        if let Some(at) = pins.iter().position(|p| *p == key) {
            pins.remove(at);
            self.note = Some("Unpinned.".into());
        } else if pins.len() >= self.settings.pins_most {
            self.note = Some(match self.settings.pins_most {
                0 => "Pinning is off in Options.".into(),
                n => format!("You can pin up to {n}. Unpin one first, or allow more in Options."),
            });
            return;
        } else {
            pins.insert(0, key);
            self.note = Some("Pinned to the top of the front screen.".into());
        }
        match history.set_pins(&pins) {
            Ok(()) => self.pins = pins,
            Err(e) => self.problem = Some(format!("Couldn't pin it: {e}")),
        }
    }

    /// Ask before deleting what's picked, or else the row that's chosen:
    /// only ever what's shown.
    fn ask_to_delete(&mut self) {
        let picked = |me: &Browse, v: usize| me.picked.contains(&me.videos[v].key);
        let ids: Vec<i64> = if self.failed {
            Vec::new()
        } else if self.found.is_some() {
            // A search lists transcripts: just those, not their videos'
            // other copies.
            if self.picked.is_empty() {
                self.chosen_id().into_iter().collect()
            } else {
                self.ids()
                    .into_iter()
                    .filter(|id| self.video_of.get(id).is_some_and(|v| picked(self, *v)))
                    .collect()
            }
        } else {
            match self.list_entry() {
                // One copy, on its own.
                Some(Entry::Copy(v, c)) if self.picked.is_empty() => {
                    vec![self.videos[v].copies[c].id]
                }
                // Each video's copies, as many as its row says.
                _ => {
                    let videos: Vec<usize> = if self.picked.is_empty() {
                        self.chosen_video().into_iter().collect()
                    } else {
                        (0..self.videos.len())
                            .filter(|v| picked(self, *v))
                            .collect()
                    };
                    videos
                        .iter()
                        .flat_map(|v| {
                            let kept = &self.videos[*v];
                            self.shown_copies(kept)
                                .0
                                .into_iter()
                                .map(|c| kept.copies[c].id)
                        })
                        .collect()
                }
            }
        };
        if ids.is_empty() {
            return;
        }
        let mut videos: Vec<usize> = ids
            .iter()
            .filter_map(|id| self.video_of.get(id).copied())
            .collect();
        videos.sort_unstable();
        videos.dedup();
        let pinned = videos
            .iter()
            .filter(|v| self.pins.contains(&self.videos[**v].key))
            .count();
        let what = match ids.len() {
            1 => "this transcript".to_string(),
            n => format!("these {n} transcripts"),
        };
        let pinned = match pinned {
            0 => String::new(),
            1 if videos.len() == 1 => " It's pinned.".into(),
            n => format!(" {n} of them pinned."),
        };
        let done = match ids.len() {
            1 => "Deleted 1 transcript.".to_string(),
            n => format!("Deleted {n} transcripts."),
        };
        self.confirm = Some(Confirm {
            ids,
            question: format!("Delete {what}?{pinned} y or n?"),
            done,
        });
    }

    /// `yes`: y was pressed on its own. Anything else keeps them.
    fn confirm_key(&mut self, yes: bool, history: &History) -> Act {
        let Some(confirm) = self.confirm.take() else {
            return Act::Nothing;
        };
        if !yes {
            return Act::Nothing;
        }
        self.picked.clear();
        // Anything waiting goes for good now.
        self.finish_deleting(history);
        if self.settings.undo == 0 {
            if let Err(e) = history.delete_ids(&confirm.ids) {
                self.problem = Some(format!("Couldn't delete: {e}"));
            }
            let _ = self.read(history);
            self.search(history);
            self.note = Some(confirm.done);
        } else {
            let now = Instant::now();
            self.pending = Some(Pending {
                ids: confirm.ids,
                said: confirm.done,
                from: now,
                until: now + Duration::from_secs(u64::from(self.settings.undo)),
            });
            self.rebuild();
        }
        Act::Nothing
    }

    fn sort_key(&mut self, k: &KeyEvent, _history: &History) -> Act {
        let Some(at) = self.sorting else {
            return Act::Nothing;
        };
        match k.code {
            KeyCode::Up => self.sorting = Some(at.saturating_sub(1)),
            KeyCode::Down => self.sorting = Some((at + 1).min(SORTS.len() - 1)),
            KeyCode::Enter => {
                self.sorting = None;
                self.settings.sort = at as u8;
                // Remembered for next time.
                if let Some(path) = &self.kept_in {
                    let mut kept = Settings::read(path);
                    kept.sort = at as u8;
                    let _ = kept.write(path);
                }
                (self.chosen, self.top) = (0, 0);
                self.rebuild();
            }
            _ => self.sorting = None,
        }
        Act::Nothing
    }

    fn key(&mut self, k: &KeyEvent) -> Act {
        match k.code {
            KeyCode::Esc if self.field.is_empty() => return Act::Back,
            KeyCode::Esc => {
                self.field.clear();
                return Act::Search;
            }
            KeyCode::Up => self.move_by(-1),
            KeyCode::Down => {
                // Into the list, where keys do things.
                if self.in_list {
                    self.move_by(1);
                }
                self.in_list = true;
            }
            KeyCode::PageUp => self.move_by(-(self.page as isize)),
            KeyCode::PageDown => {
                self.in_list = true;
                self.move_by(self.page as isize);
            }
            KeyCode::Enter => return Act::Open,
            _ if self.field.key(k) == Edit::Changed => return Act::Search,
            _ => {}
        }
        Act::Nothing
    }

    fn move_by(&mut self, by: isize) {
        let count = self.ids().len();
        self.chosen = self
            .chosen
            .saturating_add_signed(by)
            .min(count.saturating_sub(1));
    }

    /// Look for what's in the box.
    fn search(&mut self, history: &History) {
        let found = history.search(self.field.text()).and_then(|found| {
            // Back to the whole list, or one saved elsewhere since the list was
            // made: it's made again, without any deleted elsewhere.
            let ids = found.iter().flat_map(|(_, ids)| ids);
            if found.is_none() || ids.clone().any(|id| !self.places.contains_key(id)) {
                self.read(history)?;
            }
            Ok(found)
        });
        self.failed = found.is_err();
        self.found = match found {
            Ok(found) => found.map(|(search, ids)| Found {
                search,
                // One deleted elsewhere since the list was made isn't on it.
                ids: ids
                    .into_iter()
                    .filter(|id| self.places.contains_key(id))
                    .collect(),
                under: HashMap::new(),
            }),
            Err(e) => {
                self.problem = Some(format!("Couldn't search: {e}"));
                None
            }
        };
    }

    fn draw(&mut self, f: &mut Frame, history: &History, cursor: bool) {
        self.rebuild();
        let area = capped(f.area());
        let width = area.width.saturating_sub(4).max(10) as usize;
        let room = (area.height as usize).saturating_sub(2);
        let look = Look {
            label: "Search",
            placeholder: "Search your transcripts",
            mark: None,
            hint: "",
            key: None,
            focus: (!self.in_list).then_some(cursor),
        };
        let mut lines = self.field.lines(width, &look).to_vec();
        let count = match self.all.len() {
            1 => "1 transcript".to_string(),
            n => format!("{} transcripts", text::thousands(n)),
        };
        // On a short screen the list comes before the gap above it.
        if room > lines.len() + 6 {
            lines.push(Line::default());
        }
        if let Some(problem) = &self.problem {
            lines.push(Line::from(vec![
                Span::styled(CROSS, Style::new().fg(RED)),
                Span::raw(cut(&format!(" {problem}"), width - 1)),
            ]));
            lines.push(Line::default());
        }
        // At the bottom: what's being asked, or can be undone, or was done.
        let bottom = self.bottom_lines(width);
        let room = room.saturating_sub(lines.len() + bottom.len());
        lines.extend(if self.found.is_some() {
            self.found_lines(history, width, room)
        } else if self.failed {
            Vec::new()
        } else {
            self.all_lines(width, room)
        });
        while lines.len() + bottom.len() < (area.height as usize).saturating_sub(2) {
            lines.push(Line::default());
        }
        lines.extend(bottom);
        let keys = keys_on_edge(&self.keys());
        let today = Some(self.today.written());
        let mut frame = page("HISTORY", Some(count), today, area.width).title_bottom(keys);
        if self.in_list && self.confirm.is_none() && self.sorting.is_none() {
            let mut help = look::keys(&[("?", "Keys")], 0).spans;
            help.extend([
                Span::raw(" "),
                Span::styled("─", Style::new().fg(look::quiet())),
            ]);
            frame = frame.title_bottom(Line::from(help).right_aligned());
        }
        f.render_widget(Paragraph::new(lines).block(frame), area);
        if let Some(at) = self.sorting {
            let sorts: Vec<_> = SORTS.into_iter().zip(HINTS).collect();
            sort_menu(f, area, &sorts, at, self.settings.sort as usize);
        }
        if self.help {
            help_box(f, area);
        }
    }

    fn keys(&self) -> Vec<(&'static str, &'static str)> {
        if self.confirm.is_some() {
            return vec![("y", "Yes, delete"), ("n", "No, keep")];
        }
        if self.sorting.is_some() {
            return vec![("↑↓", "Choose"), (ENTER, "Sort"), ("Esc", "Close")];
        }
        if !self.in_list {
            // What's found is in the order of the search.
            let list = match self.field.is_empty() {
                true => "List and sort",
                false => "List",
            };
            return vec![("↓", list), (ENTER, "Open"), ("Esc", "Back")];
        }
        if self.pending.is_some() {
            return vec![("u", "Undo"), ("↑↓", "Choose"), (ENTER, "Open")];
        }
        if !self.picked.is_empty() {
            return vec![
                ("Space", "Choose"),
                ("a", "All"),
                ("x", "Delete"),
                ("Esc", "Clear"),
            ];
        }
        match self.list_entry() {
            Some(Entry::Copy(..)) => {
                vec![("d", "Default"), ("o", "Delete older"), ("x", "Delete")]
            }
            _ => vec![("s", "Sort"), ("/", "Search"), ("Space", "Choose")],
        }
    }

    /// The question, the time left to undo, or what was done.
    fn bottom_lines(&self, width: usize) -> Vec<Line<'static>> {
        if let Some(c) = &self.confirm {
            return vec![
                Line::default(),
                Line::styled(cut(&c.question, width), Style::new().fg(AMBER).bold()),
            ];
        }
        if let Some(p) = &self.pending {
            let total = p.until.duration_since(p.from).as_secs_f32().max(0.1);
            let left = p
                .until
                .saturating_duration_since(Instant::now())
                .as_secs_f32();
            let secs = format!("{}s", left.ceil() as u64);
            let said = format!("{} ", p.said);
            // From the box, ↓ goes back to the list, where u works.
            let keys: Vec<Span<'static>> = if self.in_list {
                vec![Span::styled(" u ", look::key_style())]
            } else {
                vec![
                    Span::styled(" ↓ ", look::key_style()),
                    Span::raw(" "),
                    Span::styled(" u ", look::key_style()),
                ]
            };
            let keys_w: usize = keys.iter().map(Span::width).sum();
            let gap = width.saturating_sub(2 + said.len() + keys_w + 6 + secs.len() + 1);
            let span = width.saturating_sub(3);
            let lit = ((span as f32) * left / total).round() as usize;
            return vec![
                Line::from(
                    vec![
                        Span::styled(concat!(tick!(), " "), Style::new().fg(green())),
                        Span::styled(said, Style::new().fg(MUTED)),
                        Span::raw(" ".repeat(gap)),
                    ]
                    .into_iter()
                    .chain(keys)
                    .chain([
                        Span::styled(" Undo ", Style::new().fg(MUTED)),
                        Span::styled(secs, look::text().bold()),
                    ])
                    .collect::<Vec<_>>(),
                ),
                Line::from(vec![
                    Span::styled("━".repeat(lit.min(span)), Style::new().fg(green())),
                    Span::styled(
                        "─".repeat(span - lit.min(span)),
                        Style::new().fg(look::quiet()),
                    ),
                ]),
            ];
        }
        if let Some(note) = &self.note {
            return vec![
                Line::default(),
                Line::styled(cut(note, width), Style::new().fg(MUTED)),
            ];
        }
        Vec::new()
    }

    /// What the columns are, as the list is sorted.
    fn columns(&self) -> (&'static str, Option<&'static str>, &'static str) {
        let right = match self.settings.sort {
            0 | 1 => "TIME",
            4 | 5 => "LENGTH",
            9..=12 => "PER MIN",
            _ => "DATE",
        };
        let lit = match self.settings.sort {
            0 | 1 => Some("TIME"),
            2 | 3 => Some("WORDS"),
            4 | 5 => Some("LENGTH"),
            6 => Some("NAME OF VIDEO"),
            9..=12 => Some("PER MIN"),
            _ => None,
        };
        let arrow = match self.settings.sort {
            1 | 3 | 5 | 6 | 10 | 12 => "▲",
            _ => "▼",
        };
        (right, lit, arrow)
    }

    /// What's on the right of a video's row.
    fn right_of(&self, v: usize, l: &Listed) -> String {
        match self.settings.sort {
            0 | 1 => l.when.in_history(self.today),
            4 | 5 => self.videos[v].length.map_or("—".into(), text::clock),
            9..=12 => self.videos[v]
                .length
                .filter(|s| *s >= 1.0)
                .map_or("—".into(), |s| {
                    format!("{}", (l.words as f64 / (s / 60.0)).round())
                }),
            _ => l.when.day.short(self.today),
        }
    }

    /// Every video, under headings, as sorted.
    fn all_lines(&mut self, width: usize, room: usize) -> Vec<Line<'static>> {
        let mut list = List::default();
        if self.entries.is_empty() {
            list.add(Line::from("No transcripts yet.").fg(MUTED), None);
            return self.show(list, room);
        }
        let (right_name, lit, arrow) = self.columns();
        let picking = !self.picked.is_empty();
        let mains: Vec<(usize, Listed)> = self
            .entries
            .iter()
            .filter_map(|e| match e {
                Entry::Video(v) => {
                    let kept = &self.videos[*v];
                    Some((
                        *v,
                        kept.copies[self.shown_copies(kept).1.unwrap_or(0)].clone(),
                    ))
                }
                Entry::Copy(..) => None,
            })
            .collect();
        let words_w = mains
            .iter()
            .map(|(_, l)| text::thousands(l.words).len())
            .chain([5 + if lit == Some("WORDS") { 2 } else { 0 }])
            .max()
            .unwrap_or(5);
        let right_w = mains
            .iter()
            .map(|(v, l)| Span::raw(self.right_of(*v, l)).width())
            .chain([right_name.len() + if lit == Some(right_name) { 2 } else { 0 }])
            .max()
            .unwrap_or(4);
        let span = width.saturating_sub(3);
        let lead = if picking { 2 } else { 0 };
        let title_w = span.saturating_sub(2 + lead + 3 + words_w + 3 + right_w);
        let cols = Cols {
            title: title_w,
            words: words_w,
            right: right_w,
            lead,
        };
        // The names of the columns, once, at the top.
        let name = |n: &str, w: usize, left: bool| {
            let on = lit == Some(n);
            let t = if on {
                format!("{n} {arrow}")
            } else {
                n.to_string()
            };
            let t = if left {
                format!("{t:<w$}")
            } else {
                format!("{t:>w$}")
            };
            if on {
                Span::styled(t, Style::new().fg(green()).bold())
            } else {
                Span::styled(t, Style::new().fg(look::faint()))
            }
        };
        list.add(
            Line::from(vec![
                Span::raw(" ".repeat(4 + lead)),
                name("NAME OF VIDEO", title_w, true),
                Span::raw("   "),
                name("WORDS", words_w, true),
                Span::raw("   "),
                name(right_name, right_w, false),
            ]),
            None,
        );
        list.add(
            Line::from(vec![
                Span::raw("  "),
                Span::styled("─".repeat(span), Style::new().fg(look::quiet())),
            ]),
            None,
        );
        let mut row_at = 0;
        let groups = self.groups();
        for (gi, (heading, videos)) in groups.iter().enumerate() {
            list.add(Line::default(), None);
            list.headings.push(list.lines.len());
            let first_row = row_at;
            list.add(
                Line::styled(heading.clone(), look::text().add_modifier(Modifier::BOLD)),
                Some(first_row),
            );
            let _ = gi;
            for v in videos {
                let kept = &self.videos[*v];
                let (shown, main) = self.shown_copies(kept);
                let l = kept.copies[main.unwrap_or(0)].clone();
                let line = self.video_row(*v, &l, shown.len(), &cols, row_at == self.chosen);
                list.add(line, Some(row_at));
                row_at += 1;
                if shown.len() > 1 && self.open.contains(&kept.key) {
                    let oldest = shown.last().copied();
                    for c in &shown {
                        let line = self.copy_row(
                            kept,
                            *c,
                            Some(*c) == main,
                            Some(*c) == oldest,
                            &cols,
                            row_at == self.chosen,
                            span,
                        );
                        list.add(line, Some(row_at));
                        row_at += 1;
                    }
                }
            }
        }
        self.show(list, room)
    }

    fn video_row(
        &self,
        v: usize,
        l: &Listed,
        copies: usize,
        cols: &Cols,
        chosen: bool,
    ) -> Line<'static> {
        let kept = &self.videos[v];
        let style = if chosen {
            Style::new().fg(green()).add_modifier(Modifier::BOLD)
        } else {
            look::text()
        };
        let mut spans = vec![marker(chosen), Span::raw(" ")];
        if cols.lead > 0 {
            let on = self.picked.contains(&kept.key);
            spans.push(if on {
                Span::styled("●", Style::new().fg(green()).bold())
            } else {
                Span::styled("○", Style::new().fg(look::quiet()))
            });
            spans.push(Span::raw(" "));
        }
        spans.push(
            self.settings
                .icons
                .site_mark(&l.site)
                .unwrap_or_else(|| Span::raw(" ")),
        );
        spans.push(Span::raw(" "));
        let pinned = self.pins.contains(&kept.key);
        let chip = (copies > 1).then(|| format!(" ×{copies} "));
        let pin = if pinned { 2 } else { 0 };
        let room = cols
            .title
            .saturating_sub(pin + chip.as_ref().map_or(0, |c| c.chars().count() + 1));
        // How a podcast's was made goes after its name, which makes room.
        let of = kept.copies.iter().position(|c| c.id == l.id);
        let from = of.filter(|_| l.site.is_podcasts());
        let by = match from.and_then(|c| kept.from.get(c)).map(|f| briefly(f)) {
            Some("Publisher's") => " · publisher's".to_string(),
            Some(model) => format!(" · {model}"),
            None => String::new(),
        };
        // As long as that leaves enough of the name to know it by.
        const NAME: usize = 10;
        let by = match Span::raw(by.as_str()).width() + NAME {
            wide if wide > room => String::new(),
            _ => by,
        };
        let by_w = Span::raw(by.as_str()).width();
        let mut title = crate::home::shown_title(l);
        if by_w > 0 && Span::raw(title.as_str()).width() + by_w > room {
            title.clone_from(&l.title);
        }
        let t = cut(&title, room.saturating_sub(by_w));
        let pad = cols.title.saturating_sub(
            Span::raw(t.as_str()).width()
                + by_w
                + pin
                + chip.as_ref().map_or(0, |c| c.chars().count() + 1),
        );
        spans.push(Span::styled(t, style));
        spans.push(Span::styled(by, Style::new().fg(MUTED)));
        if pinned {
            spans.push(Span::raw(" "));
            spans.push(
                self.settings
                    .icons
                    .pin_mark()
                    .map(|s| s.patch_style(Style::new().fg(look::faint())))
                    .unwrap_or_else(|| Span::styled("*", Style::new().fg(look::faint()))),
            );
        }
        if let Some(chip) = chip {
            spans.push(Span::raw(" "));
            spans.push(Span::styled(
                chip,
                look::text()
                    .bold()
                    .bg(ratatui::style::Color::Rgb(44, 50, 72)),
            ));
        }
        spans.push(Span::raw(" ".repeat(pad)));
        let words = text::thousands(l.words);
        let right = self.right_of(v, l);
        let rest = Style::new().fg(if chosen { green() } else { MUTED });
        let rest = if chosen {
            rest.add_modifier(Modifier::BOLD)
        } else {
            rest
        };
        spans.push(Span::styled(
            format!(
                "   {words:<w$}   {right:>r$}",
                w = cols.words,
                r = cols.right
            ),
            rest,
        ));
        banded(spans, chosen)
    }

    #[expect(clippy::too_many_arguments, reason = "one row, in pieces")]
    fn copy_row(
        &self,
        kept: &Kept,
        c: usize,
        default: bool,
        oldest: bool,
        cols: &Cols,
        chosen: bool,
        span: usize,
    ) -> Line<'static> {
        let l = &kept.copies[c];
        let from = kept.from.get(c).map_or("Captions", String::as_str);
        let when = format!("{} {}", l.when.day.short(self.today), l.when.clock());
        let words = format!("{} words", text::thousands(l.words));
        let tag = if oldest && !default { "oldest" } else { "" };
        let style = if chosen {
            Style::new().fg(green()).add_modifier(Modifier::BOLD)
        } else if default {
            look::text()
        } else {
            Style::new().fg(MUTED)
        };
        let star = if default {
            Span::raw(if cfg!(windows) { "★  " } else { "⭐ " })
        } else {
            Span::raw("   ")
        };
        // As wide as a video's row: the words, then the tag, at its end.
        let room = (span + 2).saturating_sub(18 + cols.lead + words.len());
        let whole = format!("{from}, {when}");
        let what = match Span::raw(whole.as_str()).width() <= room {
            true => whole,
            false => cut(&format!("{}, {when}", briefly(from)), room),
        };
        let pad = room.saturating_sub(Span::raw(what.as_str()).width());
        let spans = vec![
            marker(chosen),
            Span::raw(" ".repeat(1 + cols.lead)),
            Span::styled("  └ ", Style::new().fg(look::quiet())),
            star,
            Span::styled(what, style),
            Span::raw(" ".repeat(pad)),
            Span::styled(format!(" {words} "), Style::new().fg(MUTED)),
            Span::styled(format!("{tag:>6}"), Style::new().fg(look::faint())),
        ];
        banded(spans, chosen)
    }

    /// What was found, with the words round the first of it.
    fn found_lines(&mut self, history: &History, width: usize, room: usize) -> Vec<Line<'static>> {
        let (chosen, today) = (self.chosen, self.today);
        let icons = self.settings.icons;
        let ids = self.ids();
        let picked: Vec<bool> = ids
            .iter()
            .map(|id| {
                self.video_of
                    .get(id)
                    .is_some_and(|v| self.picked.contains(&self.videos[*v].key))
            })
            .collect();
        let picking = !self.picked.is_empty();
        let Some(found) = &mut self.found else {
            return Vec::new();
        };
        let said = found.search.said();
        let count = match ids.len() {
            0 => format!("No transcripts mention {said}"),
            1 => format!("1 transcript mentions {said}"),
            n => format!("{} transcripts mention {said}", text::thousands(n)),
        };
        let mut lines = vec![Line::from(cut(&count, width))];
        if ids.is_empty() {
            return lines;
        }
        lines.push(Line::default());
        // Only those near the one chosen are looked into, as it takes a
        // moment for each.
        const EACH: usize = 4;
        let near = room / EACH + 1;
        let mut list = List::default();
        for (i, id) in ids.iter().enumerate() {
            let Some(l) = self.places.get(id).and_then(|at| self.all.get(*at)) else {
                continue;
            };
            if i > 0 {
                list.add(Line::default(), None);
            }
            let when = l.when.day.short(today);
            let title = crate::home::shown_title(l);
            let mut spans = vec![marker(i == chosen), Span::raw(" ")];
            if picking {
                spans.push(if picked[i] {
                    Span::styled("●", Style::new().fg(green()).bold())
                } else {
                    Span::styled("○", Style::new().fg(look::quiet()))
                });
                spans.push(Span::raw(" "));
            }
            spans.push(icons.site_mark(&l.site).unwrap_or_else(|| Span::raw(" ")));
            spans.push(Span::raw(" "));
            let room = width.saturating_sub(4 + if picking { 2 } else { 0 } + 10);
            let t = cut(&title, room);
            let pad = room.saturating_sub(Span::raw(t.as_str()).width());
            let style = if i == chosen {
                Style::new().fg(green()).bold()
            } else {
                look::text()
            };
            spans.push(Span::styled(t, style));
            spans.push(Span::raw(" ".repeat(pad)));
            spans.push(Span::styled(format!("{when:>8}"), Style::new().fg(MUTED)));
            list.add(banded(spans, i == chosen), Some(i));
            let under = if i.abs_diff(chosen) <= near {
                let search = &found.search;
                let look = || Under::of(history, search, *id).ok();
                match found.under.get(id) {
                    Some(under) => Some(under.clone()),
                    None => look().inspect(|under| {
                        found.under.insert(*id, under.clone());
                    }),
                }
            } else {
                None
            };
            // Found by its title alone, it has no words to show.
            let (context, count) = under.map_or_else(
                || (Some(Line::default()), String::new()),
                |u| (u.context(width.saturating_sub(4)), u.count()),
            );
            if let Some(context) = context {
                list.add(context, Some(i));
            }
            list.add(Line::from(format!("    {count}")).fg(MUTED), Some(i));
        }
        let room = room.saturating_sub(lines.len());
        lines.extend(self.show(list, room));
        lines
    }

    /// As much of a list as there's room for, with the row that's chosen in
    /// it, and how many more there are after that.
    fn show(&mut self, list: List, room: usize) -> Vec<Line<'static>> {
        let List {
            mut lines,
            rows,
            headings,
        } = list;
        if lines.len() <= room {
            self.top = 0;
            self.page = rows.iter().flatten().max().map_or(1, |last| last + 1);
            return lines;
        }
        // The last line says how many more there are, until the end of the
        // list has been come to.
        let mine = |row: &Option<usize>| *row == Some(self.chosen);
        let first = rows.iter().position(mine).unwrap_or(0);
        let last = rows.iter().rposition(mine).unwrap_or(0);
        let shown = room.saturating_sub(1).max(1);
        // The row itself before the heading it's under, or the words under it.
        let itself = (first..=last)
            .find(|i| !headings.contains(i))
            .unwrap_or(first);
        let first = if last - first < shown { first } else { itself };
        let last = last.min(first + shown - 1);
        let top = self.top.max((last + 1).saturating_sub(shown));
        self.top = top.min(first).min(lines.len() - room);
        let at_end = self.top + room >= lines.len();
        let shown = if at_end { room } else { shown };
        let in_view = rows[self.top..self.top + shown].iter().flatten();
        let (from, to) = (in_view.clone().min(), in_view.max());
        let (from, to) = (from.copied().unwrap_or(0), to.copied().unwrap_or(0));
        self.page = (to - from).max(1);
        lines.drain(..self.top);
        lines.truncate(shown);
        if !at_end {
            let more = rows.iter().flatten().max().map_or(0, |last| last - to);
            let more = format!("↓ {} more", text::thousands(more));
            lines.push(Line::from(more).fg(MUTED));
        }
        lines
    }
}

/// How wide each column is.
struct Cols {
    title: usize,
    words: usize,
    right: usize,
    /// Room in front for whether it's chosen, while choosing several.
    lead: usize,
}

/// Every key the list takes, and what it does.
fn help_box(f: &mut Frame, area: Rect) {
    let keys = [
        ("↑↓", "Choose a video"),
        (ENTER, "Open it"),
        ("→  ←", "Show or hide its copies"),
        ("d", "Make the copy chosen the default"),
        ("o", "Delete its older copies"),
        ("P", "Pin it to the front screen, or unpin"),
        ("Space", "Choose several"),
        ("a", "Choose all of them"),
        ("x", "Delete what's chosen"),
        ("u", "Undo a delete, while it counts down"),
        ("s", "Sort"),
        ("/", "Search"),
        ("Esc", "Back"),
    ];
    look::key_help(f, area, &keys);
}

fn places(all: &[Listed]) -> HashMap<i64, usize> {
    all.iter().enumerate().map(|(i, l)| (l.id, i)).collect()
}

/// Lines to scroll through, and which row each belongs to.
#[derive(Default)]
struct List {
    lines: Vec<Line<'static>>,
    rows: Vec<Option<usize>>,
    /// Which lines are a heading, that the row after is under.
    headings: Vec<usize>,
}

impl List {
    fn add(&mut self, line: Line<'static>, row: Option<usize>) {
        self.lines.push(line);
        self.rows.push(row);
    }
}

impl Under {
    fn of(history: &History, search: &Search, id: i64) -> Result<Under, Trouble> {
        let (hits, blocks) = history.hits(search, id)?;
        let first = hits.at.first().map(|(block, _)| *block);
        let words = first.map_or("", |block| blocks[block].words());
        Ok(Under {
            words: words.to_string(),
            parts: hits
                .at
                .iter()
                .filter(|(block, _)| Some(*block) == first)
                .map(|(_, part)| part.clone())
                .collect(),
            hits,
        })
    }

    fn count(&self) -> String {
        match self.hits.at.len() {
            0 if self.hits.in_title => "in its title".into(),
            0 => String::new(),
            1 => "1 match".into(),
            n => format!("{} matches", text::thousands(n)),
        }
    }

    /// The words round the first match, in one line, with what matches lit.
    fn context(&self, width: usize) -> Option<Line<'static>> {
        let first = self.parts.first()?;
        let part = around(&self.words, first.clone(), width);
        let mut spans = vec![Span::raw("    ")];
        if part.start > 0 {
            spans.push(Span::raw("…"));
        }
        let mut at = part.start;
        for hit in &self.parts {
            let (from, to) = (hit.start.max(at), hit.end.min(part.end));
            if from >= to {
                continue;
            }
            spans.push(Span::raw(self.words[at..from].to_string()));
            let lit = self.words[from..to].to_string();
            spans.push(Span::styled(lit, Style::new().fg(AMBER).bold()));
            at = to;
        }
        spans.push(Span::raw(self.words[at..part.end].to_string()));
        if part.end < self.words.len() {
            spans.push(Span::raw("…"));
        }
        Some(Line::from(spans))
    }
}

/// The part of `words` round `hit` that fits in `width` columns, whole words
/// where it can be, leaving room for a "…" at each end.
fn around(words: &str, hit: Range<usize>, width: usize) -> Range<usize> {
    let wide = |s: &str| textwrap::core::display_width(s);
    let room = width.saturating_sub(2);
    if wide(words) <= width {
        return 0..words.len();
    }
    // Some of what comes before it, from the start of a word.
    let mut start = hit.start;
    let lead = room.saturating_sub(wide(&words[hit.clone()])) / 2;
    for (at, c) in words[..hit.start].char_indices().rev() {
        if wide(&words[at..hit.start]) > lead {
            break;
        }
        if c.is_whitespace() {
            start = at + c.len_utf8();
        } else if at == 0 {
            start = 0;
        }
    }
    // Then as much as there's room for, to the end of a word.
    let mut end = start;
    for (at, c) in words[start..].char_indices() {
        let at = start + at;
        if wide(&words[start..at + c.len_utf8()]) > room {
            break;
        }
        end = at + c.len_utf8();
    }
    if end < words.len()
        && !words[end..].starts_with(char::is_whitespace)
        && let Some(space) = words[start..end].rfind(char::is_whitespace)
        && start + space >= hit.end
    {
        end = start + space;
    }
    start..end
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::{Video, VideoKey};
    use crate::text::Block;
    use crate::{Source, Transcript};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::KeyModifiers;
    use tempfile::TempDir;

    /// Save one of `words` words, and return its id.
    fn put(
        history: &History,
        n: usize,
        title: &str,
        words: usize,
        channel: Option<&str>,
        secs: Option<f64>,
    ) -> i64 {
        let id = VideoKey::youtube(&format!("video{n:06}")).unwrap();
        put_as(history, id, title, words, channel, secs)
    }

    fn put_as(
        history: &History,
        id: VideoKey,
        title: &str,
        words: usize,
        channel: Option<&str>,
        secs: Option<f64>,
    ) -> i64 {
        put_from(history, id, title, words, channel, secs, Source::Parakeet)
    }

    fn put_from(
        history: &History,
        id: VideoKey,
        title: &str,
        words: usize,
        channel: Option<&str>,
        secs: Option<f64>,
        source: Source,
    ) -> i64 {
        let t = Transcript {
            title: title.into(),
            channel: channel.map(str::to_string),
            url: String::new(),
            duration: secs,
            source,
            blocks: vec![Block::Para {
                start: 0.0,
                text: vec!["word"; words].join(" "),
            }],
        };
        let video = Video {
            id,
            link: String::new(),
            channel_id: None,
            language: None,
            had_nothing: Vec::new(),
        };
        history.save(&t, &video).unwrap();
        history.all().unwrap().iter().map(|l| l.id).max().unwrap()
    }

    /// One that's been said yes to, and History on it with the settings as
    /// they start, kept beside it.
    fn open(history: &History, dir: &TempDir) -> Browse {
        let mut browse = Browse::new(history).unwrap();
        browse.settings = Settings::default();
        browse.kept_in = Some(dir.path().join("options"));
        browse.rebuild();
        browse
    }

    fn new() -> (TempDir, History) {
        let dir = tempfile::tempdir().unwrap();
        let history = History::open(&dir.path().join("transclip.db")).unwrap();
        history.turn(true, 1_795_701_600_000).unwrap();
        (dir, history)
    }

    /// Four videos on two channels, at different speeds, the last the newest.
    fn four() -> (TempDir, History, Browse) {
        let (dir, history) = new();
        put(&history, 4, "42 domes", 1500, None, None);
        put(&history, 3, "Cables", 500, Some("Slow talk"), Some(250.0));
        put(&history, 2, "bridges", 2000, Some("Fast talk"), Some(600.0));
        put(&history, 1, "Arches", 6000, Some("Fast talk"), Some(1800.0));
        let browse = open(&history, &dir);
        (dir, history, browse)
    }

    fn press(browse: &mut Browse, history: &History, code: KeyCode) -> Act {
        browse.take(Event::Key(code.into()), history, &mut |_| None)
    }

    fn typed_in(browse: &mut Browse, history: &History, keys: &str) {
        for c in keys.chars() {
            press(browse, history, KeyCode::Char(c));
        }
    }

    /// The headings, each with the titles under it.
    fn sorted(browse: &mut Browse, sort: u8) -> Vec<(String, Vec<String>)> {
        browse.settings.sort = sort;
        browse
            .groups()
            .into_iter()
            .map(|(heading, videos)| {
                let titles = videos
                    .iter()
                    .map(|v| browse.videos[*v].copies[0].title.clone())
                    .collect();
                (heading, titles)
            })
            .collect()
    }

    fn rows(browse: &mut Browse, history: &History, w: u16, h: u16) -> Vec<String> {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| browse.draw(f, history, true)).unwrap();
        let buf = term.backend().buffer();
        (0..h)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect())
            .collect()
    }

    fn group(heading: &str, titles: &[&str]) -> (String, Vec<String>) {
        (
            heading.to_string(),
            titles.iter().map(|t| t.to_string()).collect(),
        )
    }

    #[test]
    fn each_sort_has_its_own_headings() {
        let (_dir, _history, mut browse) = four();
        assert_eq!(
            sorted(&mut browse, 2),
            [
                group("5,000 words or more", &["Arches"]),
                group("1,000 to 4,999 words", &["bridges", "42 domes"]),
                group("Under 1,000 words", &["Cables"]),
            ]
        );
        assert_eq!(
            sorted(&mut browse, 5),
            [
                group("Under 5 minutes", &["Cables"]),
                group("5 to 20 minutes", &["bridges"]),
                group("20 minutes or more", &["Arches"]),
                group("Length not known", &["42 domes"]),
            ]
        );
        assert_eq!(
            sorted(&mut browse, 6),
            [
                group("#", &["42 domes"]),
                group("A", &["Arches"]),
                group("B", &["bridges"]),
                group("C", &["Cables"]),
            ]
        );
        assert_eq!(
            sorted(&mut browse, 8),
            [
                group("Fast talk", &["Arches", "bridges"]),
                group("Slow talk", &["Cables"]),
                group("Channel not known", &["42 domes"]),
            ]
        );
    }

    /// How each copy of a podcast was made: on its own row, and at the end of
    /// the episode's, which its name makes room for. Not of a video.
    #[test]
    fn a_podcasts_copies_say_which_they_are() {
        let (dir, history) = new();
        let from = |id: &str, title: &str, source: Source| {
            let id = VideoKey::extracted("ApplePodcasts", id).unwrap();
            put_from(&history, id, title, 10, None, None, source);
        };
        put(&history, 1, "Arches", 10, None, None);
        from(
            "2",
            "1066: What Happened to the Lighthouse?",
            Source::Parakeet,
        );
        from("1", "12: NoirNet", Source::Parakeet);
        from("1", "12: NoirNet", Source::Captions("en".into()));
        let mut browse = open(&history, &dir);
        press(&mut browse, &history, KeyCode::Down);
        press(&mut browse, &history, KeyCode::Right);
        for (width, wants) in [
            (
                59,
                [
                    "12: NoirNet · publisher's  ×2",
                    "Publisher's, today ",
                    "Parakeet, today ",
                    "1066: What Happened t… · Parakeet ",
                ],
            ),
            (
                100,
                [
                    "12: NoirNet · Apple Podcasts · publisher's  ×2",
                    "Publisher's transcript, today ",
                    "Transcribed locally by Parakeet, today ",
                    "1066: What Happened to the Lighthouse? · Apple Podcasts · Parakeet ",
                ],
            ),
        ] {
            let screen = rows(&mut browse, &history, width, 30);
            for want in wants {
                assert!(
                    screen.iter().any(|r| r.contains(want)),
                    "{want:?} in {screen:#?}"
                );
            }
            let arches = screen.iter().find(|r| r.contains("Arches")).unwrap();
            assert!(!arches.contains("Parakeet"), "{arches}");
        }
        // Where there's no room for it, its name and the time come first.
        press(&mut browse, &history, KeyCode::Left);
        for width in [40, 46] {
            let screen = rows(&mut browse, &history, width, 30);
            for name in ["12: Noir", "1066: Wh"] {
                let row = screen.iter().find(|r| r.contains(name));
                let row = row.unwrap_or_else(|| panic!("{name} at {width}: {screen:#?}"));
                let time = row.trim_end_matches([' ', '│']).rsplit(' ').next().unwrap();
                assert!(time.len() == 5 && time.contains(':'), "{width}: {row}");
            }
        }
    }

    #[test]
    fn by_site_is_youtube_facebook_then_apple_podcasts() {
        let (dir, history) = new();
        for (extractor, title) in [
            ("ApplePodcasts", "An episode"),
            ("TikTok", "A dance"),
            ("Facebook", "A reel"),
        ] {
            let id = VideoKey::extracted(extractor, "1").unwrap();
            put_as(&history, id, title, 10, None, None);
        }
        put(&history, 1, "Arches", 10, None, None);
        assert_eq!(
            sorted(&mut open(&history, &dir), 7),
            [
                group("YouTube", &["Arches"]),
                group("Facebook", &["A reel"]),
                group("Apple Podcasts", &["An episode"]),
                group("TikTok", &["A dance"]),
            ]
        );
    }

    /// Words a minute: a video's words over its length; a channel's, all its
    /// videos' words over all their minutes.
    #[test]
    fn speed_is_words_over_minutes() {
        let (_dir, history, mut browse) = four();
        assert_eq!(
            sorted(&mut browse, 9),
            [
                group("Fast · over 180 words a minute", &["Arches", "bridges"]),
                group("Slow · under 130", &["Cables"]),
                group("Length not known", &["42 domes"]),
            ]
        );
        assert_eq!(
            sorted(&mut browse, 10)[0],
            group("Slow · under 130", &["Cables"])
        );
        assert_eq!(
            sorted(&mut browse, 11),
            [
                group(
                    "Fast talk · 200 a minute · 2 videos",
                    &["Arches", "bridges"]
                ),
                group("Slow talk · 120 a minute · 1 video", &["Cables"]),
                group("Speed not known", &["42 domes"]),
            ]
        );
        assert_eq!(
            sorted(&mut browse, 12)[0],
            group("Slow talk · 120 a minute · 1 video", &["Cables"])
        );
        // What's on the right goes with it.
        browse.settings.sort = 9;
        let screen = rows(&mut browse, &history, 80, 24).join("\n");
        assert!(screen.contains("PER MIN ▼"), "{screen}");
        assert!(screen.contains(" 200"), "{screen}");
        assert!(screen.contains(" 120"), "{screen}");
    }

    /// s opens the menu at the sort there is; the one chosen is kept.
    #[test]
    fn the_sort_chosen_is_remembered() {
        let (dir, history, mut browse) = four();
        press(&mut browse, &history, KeyCode::Down);
        typed_in(&mut browse, &history, "s");
        assert_eq!(browse.sorting, Some(0));
        press(&mut browse, &history, KeyCode::Down);
        press(&mut browse, &history, KeyCode::Down);
        press(&mut browse, &history, KeyCode::Enter);
        assert_eq!((browse.sorting, browse.settings.sort), (None, 2));
        assert_eq!(Settings::read(&dir.path().join("options")).sort, 2);
        // Anything else closes it as it was.
        typed_in(&mut browse, &history, "s");
        press(&mut browse, &history, KeyCode::Down);
        press(&mut browse, &history, KeyCode::Esc);
        assert_eq!((browse.sorting, browse.settings.sort), (None, 2));
    }

    #[test]
    fn sorting_is_in_sight_whichever_way_history_is_opened() {
        let (_dir, history, mut browse) = four();
        let edge = |browse: &mut Browse| rows(browse, &history, 59, 24).last().unwrap().clone();
        // On the search box, where s is typing.
        assert!(edge(&mut browse).contains("↓  List and sort"));
        // On the list, where it sorts.
        browse.start_in_list();
        assert!(edge(&mut browse).contains("s  Sort"));
        press(&mut browse, &history, KeyCode::Char('s'));
        assert!(
            rows(&mut browse, &history, 59, 24)
                .join("\n")
                .contains("SORT BY")
        );
        press(&mut browse, &history, KeyCode::Esc);
        // What's found in a search is in the order of the search.
        typed_in(&mut browse, &history, "/c");
        assert!(!edge(&mut browse).contains("sort"));
    }

    /// Every link starts with an h, and that opens History. The rest of it says
    /// what it was, however it comes and however long after.
    #[test]
    fn a_link_whose_h_opened_history_is_known_for_one() {
        for start in ["ttps://", "ttp://"] {
            // Typed, or as keys one at a time.
            let (_dir, history, mut browse) = four();
            browse.start_in_list();
            typed_in(&mut browse, &history, start.strip_suffix('/').unwrap());
            let last = press(&mut browse, &history, KeyCode::Char('/'));
            assert_eq!(last, Act::Link);
            assert_eq!(browse.field.text(), start);
        }
        // All at once, with an Enter behind it.
        let (_dir, history, mut browse) = four();
        browse.start_in_list();
        let mut rest: VecDeque<Event> = "tps://youtu.be/abc123XYZ_0"
            .chars()
            .map(|c| Event::Key(KeyCode::Char(c).into()))
            .chain([Event::Key(KeyCode::Enter.into())])
            .collect();
        let t = Event::Key(KeyCode::Char('t').into());
        let act = browse.take(t, &history, &mut |_| rest.pop_front());
        assert_eq!(act, Act::Link);
        assert_eq!(browse.field.text(), "ttps://youtu.be/abc123XYZ_0");
        // Nothing else is.
        let (_dir, history, mut browse) = four();
        typed_in(&mut browse, &history, "https:/");
        assert_eq!(
            press(&mut browse, &history, KeyCode::Char('/')),
            Act::Search
        );
    }

    #[test]
    fn the_columns_are_named_once_at_the_top() {
        let (_dir, history, mut browse) = four();
        let screen = rows(&mut browse, &history, 80, 24);
        let names: Vec<&String> = screen
            .iter()
            .filter(|r| r.contains("NAME OF VIDEO"))
            .collect();
        assert_eq!(names.len(), 1, "{screen:#?}");
        assert!(names[0].contains("WORDS"), "{}", names[0]);
        assert!(names[0].contains("TIME ▼"), "{}", names[0]);
        assert!(screen.iter().any(|r| r.contains("Today")), "{screen:#?}");
        // Letters are typed in the box until ↓ goes into the list.
        typed_in(&mut browse, &history, "s");
        assert_eq!(browse.field.text(), "s");
        assert_eq!(browse.sorting, None);
    }

    /// x asks; n keeps it; y takes it off the list but it can be brought
    /// back with u until the time runs out.
    #[test]
    fn deleting_asks_and_can_be_undone() {
        let (_dir, history, mut browse) = four();
        press(&mut browse, &history, KeyCode::Down);
        typed_in(&mut browse, &history, "x");
        let question = browse.confirm.as_ref().map(|c| c.question.clone());
        assert_eq!(question.as_deref(), Some("Delete this transcript? y or n?"));
        typed_in(&mut browse, &history, "n");
        assert!(browse.confirm.is_none() && browse.pending.is_none());
        assert_eq!(history.count().unwrap(), 4);

        typed_in(&mut browse, &history, "xy");
        assert!(browse.pending.is_some());
        assert_eq!(browse.entries.len(), 3);
        // Not yet for good.
        assert_eq!(history.count().unwrap(), 4);
        let screen = rows(&mut browse, &history, 80, 24).join("\n");
        assert!(screen.contains("Deleted 1 transcript."), "{screen}");
        assert!(screen.contains(" u  Undo 10s"), "{screen}");
        typed_in(&mut browse, &history, "u");
        assert!(browse.pending.is_none());
        assert_eq!(browse.entries.len(), 4);

        typed_in(&mut browse, &history, "xy");
        browse.finish_deleting(&history);
        assert_eq!(history.count().unwrap(), 3);
        assert_eq!(browse.entries.len(), 3);
        // With no time to undo in, it goes at once.
        browse.settings.undo = 0;
        typed_in(&mut browse, &history, "xy");
        assert!(browse.pending.is_none());
        assert_eq!(history.count().unwrap(), 2);
        assert_eq!(browse.note.as_deref(), Some("Deleted 1 transcript."));
    }

    /// Space chooses and moves on, a chooses all, Esc lets go of them first.
    /// Deleting says how many of them are pinned.
    #[test]
    fn several_are_chosen_and_deleted_together() {
        let (_dir, history, mut browse) = four();
        press(&mut browse, &history, KeyCode::Down);
        typed_in(&mut browse, &history, "p ");
        assert_eq!((browse.picked.len(), browse.chosen), (1, 1));
        typed_in(&mut browse, &history, " ");
        assert_eq!(browse.picked.len(), 2);
        typed_in(&mut browse, &history, "x");
        let question = browse.confirm.as_ref().map(|c| c.question.clone());
        assert_eq!(
            question.as_deref(),
            Some("Delete these 2 transcripts? 1 of them pinned. y or n?")
        );
        typed_in(&mut browse, &history, "n");
        assert_eq!(browse.picked.len(), 2);
        assert_eq!(press(&mut browse, &history, KeyCode::Esc), Act::Nothing);
        assert!(browse.picked.is_empty());
        assert_eq!(press(&mut browse, &history, KeyCode::Esc), Act::Back);

        typed_in(&mut browse, &history, "a");
        assert_eq!(browse.picked.len(), 4);
        browse.settings.undo = 0;
        typed_in(&mut browse, &history, "xy");
        assert_eq!(history.count().unwrap(), 0);
        assert!(browse.picked.is_empty());
    }

    /// p pins and unpins, up to as many as Options allows.
    #[test]
    fn pinning_goes_up_to_the_most_allowed() {
        let (_dir, history, mut browse) = four();
        browse.settings.pins_most = 2;
        press(&mut browse, &history, KeyCode::Down);
        typed_in(&mut browse, &history, "p");
        assert_eq!(history.pins().unwrap(), ["video000001"]);
        press(&mut browse, &history, KeyCode::Down);
        typed_in(&mut browse, &history, "p");
        // The last pinned first.
        assert_eq!(history.pins().unwrap(), ["video000002", "video000001"]);
        press(&mut browse, &history, KeyCode::Down);
        typed_in(&mut browse, &history, "p");
        assert_eq!(history.pins().unwrap().len(), 2);
        assert_eq!(
            browse.note.as_deref(),
            Some("You can pin up to 2. Unpin one first, or allow more in Options.")
        );
        press(&mut browse, &history, KeyCode::Up);
        typed_in(&mut browse, &history, "p");
        assert_eq!(history.pins().unwrap(), ["video000001"]);
        assert_eq!(browse.note.as_deref(), Some("Unpinned."));
        browse.settings.pins_most = 0;
        typed_in(&mut browse, &history, "p");
        assert_eq!(browse.note.as_deref(), Some("Pinning is off in Options."));
    }

    /// → shows a video's copies under it, the default starred; d makes the
    /// one chosen the default, and o deletes the rest.
    #[test]
    fn copies_open_under_their_video() {
        let (dir, history) = new();
        let old = put(&history, 1, "Bridges", 10, None, None);
        let new = put(&history, 1, "Bridges", 20, None, None);
        put(&history, 2, "Arches", 30, None, None);
        let mut browse = open(&history, &dir);
        assert_eq!(browse.entries.len(), 2);
        press(&mut browse, &history, KeyCode::Down);
        let screen = rows(&mut browse, &history, 80, 24).join("\n");
        // Saved again in the same second, the copy is a second on, so newest,
        // first and chosen. (YouTube's mark is ► on Windows.)
        let row = format!("▌ {} Bridges  ×2", crate::icons::PLAY);
        assert!(screen.contains(&row), "{screen}");
        press(&mut browse, &history, KeyCode::Right);
        assert_eq!(
            browse.entries,
            [
                Entry::Video(0),
                Entry::Copy(0, 0),
                Entry::Copy(0, 1),
                Entry::Video(1)
            ]
        );
        let screen = rows(&mut browse, &history, 80, 24).join("\n");
        // The star is two wide, but Windows has only a narrow one.
        let star = if cfg!(windows) { "★" } else { "⭐" };
        let default = format!("└ {star}  Transcribed locally by Parakeet, today");
        assert!(screen.contains(&default), "{screen}");
        assert!(screen.contains("oldest"), "{screen}");
        // On a phone it says less, and still when it was made.
        let phone = rows(&mut browse, &history, 59, 24).join("\n");
        let row = phone.lines().find(|l| l.contains(star)).unwrap();
        assert!(
            row.contains(&format!("└ {star}  Parakeet, today ")),
            "{row}"
        );
        let clock = row.split("today ").nth(1).unwrap().split(' ').next();
        assert_eq!(clock.unwrap().len(), 5, "{row}");

        // d on a video's own row says where to do it.
        typed_in(&mut browse, &history, "d");
        assert_eq!(
            browse.note.as_deref(),
            Some("Open a video's copies with → to choose the default.")
        );
        press(&mut browse, &history, KeyCode::Down);
        press(&mut browse, &history, KeyCode::Down);
        typed_in(&mut browse, &history, "d");
        assert_eq!(
            browse.note.as_deref(),
            Some("That copy is now the default.")
        );
        let bridges = &history.videos().unwrap()[0];
        assert_eq!(bridges.copies[bridges.main].id, old);

        typed_in(&mut browse, &history, "o");
        let question = browse.confirm.as_ref().map(|c| c.question.clone());
        assert_eq!(
            question.as_deref(),
            Some("Delete the other copy? The ⭐ one stays. y or n?")
        );
        browse.settings.undo = 0;
        typed_in(&mut browse, &history, "y");
        let ids: Vec<i64> = history.all().unwrap().iter().map(|l| l.id).collect();
        assert!(ids.contains(&old) && !ids.contains(&new), "{ids:?}");
        typed_in(&mut browse, &history, "o");
        assert_eq!(browse.note.as_deref(), Some("It has only the one copy."));

        // ← closes them, back on the video.
        press(&mut browse, &history, KeyCode::Left);
        assert!(matches!(browse.entries[browse.chosen], Entry::Video(_)));
    }

    /// What a search found: the hits are transcripts, so x deletes just the
    /// one shown, not its video's other copies, and copies aren't opened.
    #[test]
    fn in_a_search_only_what_is_shown_is_deleted() {
        let (dir, history) = new();
        let old = put(&history, 1, "Cables", 10, None, None);
        put(&history, 1, "Bridges", 20, None, None);
        put(&history, 2, "Arches", 30, None, None);
        let mut browse = open(&history, &dir);
        browse.settings.undo = 0;
        // Picked before searching: let go of once the search changes.
        press(&mut browse, &history, KeyCode::Down);
        typed_in(&mut browse, &history, " ");
        assert_eq!(browse.picked.len(), 1);
        typed_in(&mut browse, &history, "/cables");
        browse.look_again(&history);
        assert!(browse.picked.is_empty());
        assert_eq!(browse.ids(), [old]);
        press(&mut browse, &history, KeyCode::Down);
        for key in [
            KeyCode::Right,
            KeyCode::Left,
            KeyCode::Char('o'),
            KeyCode::Char('d'),
        ] {
            press(&mut browse, &history, key);
            assert_eq!(
                browse.note.as_deref(),
                Some("Clear the search to see a video's copies."),
                "{key:?}"
            );
            assert_eq!(browse.chosen, 0);
        }
        typed_in(&mut browse, &history, " x");
        let question = browse.confirm.as_ref().map(|c| c.question.clone());
        assert_eq!(question.as_deref(), Some("Delete this transcript? y or n?"));
        typed_in(&mut browse, &history, "y");
        let ids: Vec<i64> = history.all().unwrap().iter().map(|l| l.id).collect();
        assert_eq!(ids.len(), 2);
        assert!(!ids.contains(&old));
    }

    /// A search can find more than there are rows in the whole list; each
    /// of them can be chosen, and stays chosen as the screen is drawn.
    #[test]
    fn every_hit_can_be_chosen() {
        let (dir, history) = new();
        for n in 0..3 {
            put(&history, 1, &format!("Bridge {n}"), 10, None, None);
        }
        put(&history, 2, "Arches", 30, None, None);
        let mut browse = open(&history, &dir);
        typed_in(&mut browse, &history, "bridge");
        browse.look_again(&history);
        assert_eq!((browse.ids().len(), browse.entries.len()), (3, 2));
        for _ in 0..3 {
            press(&mut browse, &history, KeyCode::Down);
        }
        rows(&mut browse, &history, 80, 24);
        assert_eq!(browse.chosen, 2);
    }

    /// From the box, the undo countdown says ↓ first, as u is typing there.
    #[test]
    fn undo_from_the_box_says_to_go_back_to_the_list() {
        let (_dir, history, mut browse) = four();
        press(&mut browse, &history, KeyCode::Down);
        typed_in(&mut browse, &history, "xy");
        assert!(
            rows(&mut browse, &history, 80, 24)
                .join("\n")
                .contains(" u  Undo")
        );
        typed_in(&mut browse, &history, "b");
        assert!(!browse.in_list);
        let screen = rows(&mut browse, &history, 80, 24).join("\n");
        assert!(screen.contains(" ↓   u  Undo"), "{screen}");
        press(&mut browse, &history, KeyCode::Down);
        typed_in(&mut browse, &history, "u");
        assert!(browse.pending.is_none());
    }

    /// Several keys at once, as a paste comes on Windows, are typing: its
    /// letters don't delete, pin or choose.
    #[test]
    fn a_paste_that_comes_as_keys_is_typing() {
        let (_dir, history, mut browse) = four();
        browse.settings.undo = 0;
        press(&mut browse, &history, KeyCode::Down);
        let mut rest = "y and more".chars();
        let mut behind = |_| rest.next().map(|c| Event::Key(KeyCode::Char(c).into()));
        let act = browse.take(Event::Key(KeyCode::Char('x').into()), &history, &mut behind);
        assert_eq!(act, Act::Search);
        assert_eq!(browse.field.text(), "xy and more");
        assert!(browse.confirm.is_none() && !browse.in_list);
        assert_eq!(history.count().unwrap(), 4);
    }

    /// Only a plain y on its own deletes: not Ctrl-Y, or a paste that came
    /// as keys and starts with y.
    #[test]
    fn only_a_plain_y_on_its_own_deletes() {
        let (_dir, history, mut browse) = four();
        browse.settings.undo = 0;
        press(&mut browse, &history, KeyCode::Down);
        typed_in(&mut browse, &history, "x");
        let ctrl_y = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL);
        browse.take(Event::Key(ctrl_y), &history, &mut |_| None);
        assert!(browse.confirm.is_none());
        typed_in(&mut browse, &history, "x");
        let mut rest = "es please".chars();
        let mut behind = |_| rest.next().map(|c| Event::Key(KeyCode::Char(c).into()));
        browse.take(Event::Key(KeyCode::Char('y').into()), &history, &mut behind);
        assert!(browse.confirm.is_none());
        assert_eq!(history.count().unwrap(), 4);
        typed_in(&mut browse, &history, "xY");
        assert_eq!(history.count().unwrap(), 3);
    }

    /// After a search that couldn't be done, nothing is listed, so there's
    /// nothing to delete.
    #[test]
    fn nothing_is_deleted_after_a_search_that_failed() {
        let (_dir, history, mut browse) = four();
        press(&mut browse, &history, KeyCode::Down);
        browse.failed = true;
        typed_in(&mut browse, &history, "x");
        assert!(browse.confirm.is_none());
        typed_in(&mut browse, &history, "d");
        assert_ne!(
            browse.note.as_deref(),
            Some("That copy is now the default.")
        );
    }

    /// Any size of screen will do, whatever's showing.
    #[test]
    fn any_size_of_screen_will_do() {
        let (_dir, history, mut browse) = four();
        let sizes = [1, 2, 3, 5, 8, 12, 20, 24, 40, 59, 80, 120];
        let draw_all = |browse: &mut Browse| {
            for w in sizes {
                for h in sizes.into_iter().filter(|h| *h <= 50) {
                    rows(browse, &history, w, h);
                }
            }
        };
        draw_all(&mut browse);
        press(&mut browse, &history, KeyCode::Down);
        for sort in 0..SORTS.len() as u8 {
            browse.settings.sort = sort;
            draw_all(&mut browse);
        }
        typed_in(&mut browse, &history, " a");
        draw_all(&mut browse);
        typed_in(&mut browse, &history, "x");
        draw_all(&mut browse);
        typed_in(&mut browse, &history, "y");
        draw_all(&mut browse);
        typed_in(&mut browse, &history, "us");
        draw_all(&mut browse);
        press(&mut browse, &history, KeyCode::Esc);
        typed_in(&mut browse, &history, "?");
        draw_all(&mut browse);
    }

    /// A copy on its own can be deleted, leaving the others.
    #[test]
    fn one_copy_is_deleted_on_its_own() {
        let (dir, history) = new();
        put(&history, 1, "Bridges", 10, None, None);
        let new = put(&history, 1, "Bridges", 20, None, None);
        let mut browse = open(&history, &dir);
        browse.settings.undo = 0;
        press(&mut browse, &history, KeyCode::Down);
        press(&mut browse, &history, KeyCode::Right);
        press(&mut browse, &history, KeyCode::Down);
        typed_in(&mut browse, &history, "x");
        let question = browse.confirm.as_ref().map(|c| c.question.clone());
        assert_eq!(question.as_deref(), Some("Delete this transcript? y or n?"));
        typed_in(&mut browse, &history, "y");
        let ids: Vec<i64> = history.all().unwrap().iter().map(|l| l.id).collect();
        assert_eq!(ids.len(), 1);
        assert!(!ids.contains(&new));
    }
}
