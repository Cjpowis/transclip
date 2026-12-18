//! The History screen: every transcript, newest first under dates, and a box
//! at the top to search them with.

use std::collections::{HashMap, VecDeque};
use std::ops::Range;
use std::time::Duration;

use anyhow::Result;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, MouseEventKind};
use ratatui::style::{Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::{DefaultTerminal, Frame};

use crate::dates::Day;
use crate::field::{Edit, Field, Look};
use crate::history::{History, Hits, Listed, Search, Trouble};
use crate::home::{TICKED, transcripts};
use crate::look::{AMBER, ENTER, MUTED, RED, capped, cut, fitted, keys_on_edge_to_fit, page, row};
use crate::progress::CROSS;
use crate::text;
use crate::typing::{Run, right_behind, typed};
use crate::{cleanup, viewer};

/// What was asked for.
pub enum Asked {
    /// A transcript, and what was being searched for.
    Open(i64, Option<Search>),
    Back,
    Quit,
}

#[derive(Debug, PartialEq, Eq)]
enum Act {
    Nothing,
    /// What's in the box changed.
    Search,
    Open,
    Back,
    Quit,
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
    all: Vec<Listed>,
    /// Where each is in that.
    places: HashMap<i64, usize>,
    today: Day,
    /// While there's something in the box.
    found: Option<Found>,
    /// What's in the box couldn't be looked for, so there's nothing to open.
    failed: bool,
    /// Something that went wrong.
    problem: Option<String>,
    chosen: usize,
    /// The first line of the list that's shown.
    top: usize,
    /// How many rows to move by a page.
    page: usize,
}

impl Browse {
    pub fn new(history: &History) -> Result<Browse, Trouble> {
        let all = history.all()?;
        Ok(Browse {
            field: Field::new(),
            next: VecDeque::new(),
            places: places(&all),
            all,
            today: history.today()?,
            found: None,
            failed: false,
            problem: None,
            chosen: 0,
            top: 0,
            page: 1,
        })
    }

    /// After one was opened, and maybe deleted. What was chosen stays so if
    /// it's still there, and otherwise the one that has taken its place is.
    pub fn refresh(&mut self, history: &History) -> Result<(), Trouble> {
        let id = self.chosen_id();
        self.all = history.all()?;
        self.places = places(&self.all);
        self.today = history.today()?;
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

    fn ids(&self) -> Vec<i64> {
        match &self.found {
            Some(found) => found.ids.clone(),
            None if self.failed => Vec::new(),
            None => self.all.iter().map(|l| l.id).collect(),
        }
    }

    fn chosen_id(&self) -> Option<i64> {
        match &self.found {
            Some(found) => found.ids.get(self.chosen).copied(),
            None if self.failed => None,
            None => self.all.get(self.chosen).map(|l| l.id),
        }
    }

    /// Show it until something's asked for.
    pub fn ask(&mut self, terminal: &mut DefaultTerminal, history: &History) -> Result<Asked> {
        self.field.touch();
        self.drop_what_was_for_a_transcript();
        loop {
            let cursor = self.field.blink();
            cleanup::on_screen(|| terminal.draw(|f| self.draw(f, history, cursor)))?;
            let event = match self.next.pop_front() {
                Some(event) => event,
                None if event::poll(Duration::from_millis(250))? => event::read()?,
                None => continue,
            };
            self.hears(&event);
            match self.take(event, &mut right_behind) {
                Act::Nothing => {}
                Act::Search => {
                    self.problem = None;
                    self.search(history);
                    (self.chosen, self.top) = (0, 0);
                }
                Act::Open if self.quitting() => return Ok(Asked::Quit),
                Act::Open => {
                    if let Some(id) = self.chosen_id() {
                        let search = self.found.as_ref().map(|f| f.search.clone());
                        return Ok(Asked::Open(id, search));
                    }
                }
                Act::Back => return Ok(Asked::Back),
                Act::Quit => return Ok(Asked::Quit),
            }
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

    fn take(&mut self, event: Event, behind: &mut impl FnMut(Duration) -> Option<Event>) -> Act {
        match event {
            Event::Paste(pasted) => self.insert(pasted.trim()),
            Event::Mouse(m) => {
                match m.kind {
                    MouseEventKind::ScrollDown => self.move_by(1),
                    MouseEventKind::ScrollUp => self.move_by(-1),
                    _ => {}
                }
                Act::Nothing
            }
            Event::Key(k) if k.kind == KeyEventKind::Press => match typed(&k) {
                Some(first) => {
                    let run = Run::from(first, behind);
                    self.next.extend(run.next);
                    let act = self.insert(&run.words);
                    if !run.enter {
                        act
                    } else if act == Act::Search {
                        // Enter on what was typed a moment before opens it
                        // once it's been looked for.
                        self.next.push_front(Event::Key(KeyCode::Enter.into()));
                        act
                    } else {
                        Act::Open
                    }
                }
                None => self.key(&k),
            },
            _ => Act::Nothing,
        }
    }

    fn insert(&mut self, words: &str) -> Act {
        if self.field.insert(words) {
            Act::Search
        } else {
            Act::Nothing
        }
    }

    fn key(&mut self, k: &KeyEvent) -> Act {
        if viewer::is_ctrl_c(k) {
            return Act::Quit;
        }
        match k.code {
            KeyCode::Esc if self.field.is_empty() => return Act::Back,
            KeyCode::Esc => {
                self.field.clear();
                return Act::Search;
            }
            KeyCode::Up => self.move_by(-1),
            KeyCode::Down => self.move_by(1),
            KeyCode::PageUp => self.move_by(-(self.page as isize)),
            KeyCode::PageDown => self.move_by(self.page as isize),
            _ if self.field.key(k) == Edit::Changed => return Act::Search,
            _ => {}
        }
        Act::Nothing
    }

    fn move_by(&mut self, by: isize) {
        let count = match &self.found {
            Some(found) => found.ids.len(),
            None if self.failed => 0,
            None => self.all.len(),
        };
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
                self.all = history.all()?;
                self.places = places(&self.all);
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
        let area = capped(f.area());
        let width = area.width.saturating_sub(4).max(10) as usize;
        let room = (area.height as usize).saturating_sub(2);
        let look = Look {
            label: "Search",
            placeholder: "Search your transcripts",
            key: None,
            focus: Some(cursor),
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
        let room = room.saturating_sub(lines.len());
        lines.extend(if self.found.is_some() {
            self.found_lines(history, width, room)
        } else if self.failed {
            Vec::new()
        } else {
            self.all_lines(width, room)
        });
        let keys = keys_on_edge_to_fit(
            &[
                &[("↑↓", "Choose"), (ENTER, "Open"), ("Esc", "Back")],
                &[(ENTER, "Open"), ("Esc", "Back")],
                &[("Esc", "Back")],
            ],
            area.width,
        );
        let today = Some(self.today.written());
        let frame = page("HISTORY", Some(count), today, area.width).title_bottom(keys);
        fitted(f, area, frame, lines);
    }

    /// Every transcript, under dates.
    fn all_lines(&mut self, width: usize, room: usize) -> Vec<Line<'static>> {
        let when: Vec<String> = self
            .all
            .iter()
            .map(|l| l.when.in_history(self.today))
            .collect();
        let mut list = List::default();
        let mut under = None;
        let rows = transcripts(&self.all, &when, width);
        for (i, (l, (words, right))) in self.all.iter().zip(rows).enumerate() {
            let heading = l.when.day.heading(self.today);
            if under.as_ref() != Some(&heading) {
                if i > 0 {
                    list.add(Line::default(), None);
                }
                // Moving up to a row shows what it's under as well.
                list.headings.push(list.lines.len());
                list.add(Line::from(heading.clone()).bold(), Some(i));
                under = Some(heading);
            }
            let line = row(TICKED, &words, &right, width, i == self.chosen);
            list.add(line, Some(i));
        }
        if self.all.is_empty() {
            list.add(Line::from("No transcripts yet.").fg(MUTED), None);
        }
        self.show(list, room)
    }

    /// What was found, with the words round the first of it.
    fn found_lines(&mut self, history: &History, width: usize, room: usize) -> Vec<Line<'static>> {
        let (chosen, today) = (self.chosen, self.today);
        let Some(found) = &mut self.found else {
            return Vec::new();
        };
        let said = found.search.said();
        let count = match found.ids.len() {
            0 => format!("No transcripts mention {said}"),
            1 => format!("1 transcript mentions {said}"),
            n => format!("{} transcripts mention {said}", text::thousands(n)),
        };
        let mut lines = vec![Line::from(cut(&count, width))];
        if found.ids.is_empty() {
            return lines;
        }
        lines.push(Line::default());
        // Only those near the one chosen are looked into, as it takes a
        // moment for each.
        const EACH: usize = 4;
        let near = room / EACH + 1;
        let mut list = List::default();
        for (i, id) in found.ids.iter().enumerate() {
            let Some(l) = self.places.get(id).and_then(|at| self.all.get(*at)) else {
                continue;
            };
            if i > 0 {
                list.add(Line::default(), None);
            }
            let when = format!("  {:>6} ", l.when.day.short(today));
            let title = crate::home::shown_title(l);
            list.add(row(TICKED, &title, &when, width, i == chosen), Some(i));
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
        // The row itself before the date it's under, or the words under it.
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

fn places(all: &[Listed]) -> HashMap<i64, usize> {
    all.iter().enumerate().map(|(i, l)| (l.id, i)).collect()
}

/// Lines to scroll through, and which row each belongs to.
#[derive(Default)]
struct List {
    lines: Vec<Line<'static>>,
    rows: Vec<Option<usize>>,
    /// Which lines are a date, that the row after is under.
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
    use crate::dates::When;
    use crate::history::{Video, VideoKey};
    use crate::text::Block;
    use crate::{Source, Transcript};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use tempfile::TempDir;

    fn put(history: &History, n: usize, title: &str, paras: &[&str]) {
        let t = Transcript {
            title: title.into(),
            channel: None,
            url: String::new(),
            duration: None,
            source: Source::Parakeet,
            blocks: paras
                .iter()
                .map(|text| Block::Para {
                    start: 0.0,
                    text: (*text).into(),
                })
                .collect(),
        };
        let video = Video {
            id: VideoKey::youtube(&format!("video{n:06}")).unwrap(),
            link: String::new(),
            channel_id: None,
            language: None,
            had_nothing: Vec::new(),
        };
        history.save(&t, &video).unwrap();
    }

    /// One that's been said yes to.
    fn new() -> (TempDir, History) {
        let dir = tempfile::tempdir().unwrap();
        let history = History::open(&dir.path().join("transclip.db")).unwrap();
        history.turn(true, 1_795_701_600_000).unwrap();
        (dir, history)
    }

    /// With this many, every one an hour before the last.
    fn many(n: usize) -> (TempDir, History, Browse) {
        let (dir, history) = new();
        for i in 0..n {
            put(&history, i, &format!("Bridge {i}"), &["It has cables."]);
        }
        let mut browse = Browse::new(&history).unwrap();
        let today = browse.today;
        for (i, l) in browse.all.iter_mut().enumerate() {
            l.title = format!("Bridge {i}");
            l.when = When {
                day: today,
                hour: 23 - (i as u32 % 24),
                minute: 2,
            };
        }
        (dir, history, browse)
    }

    fn rows(browse: &mut Browse, history: &History, w: u16, h: u16) -> Vec<String> {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| browse.draw(f, history, true)).unwrap();
        let buf = term.backend().buffer();
        (0..h)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect())
            .collect()
    }

    /// Which row is a bar right across.
    fn bar(browse: &mut Browse, history: &History, w: u16, h: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| browse.draw(f, history, true)).unwrap();
        let buf = term.backend().buffer();
        let lit = |x, y| buf[(x, y)].bg == crate::look::GREEN;
        let bars: Vec<u16> = (0..h).filter(|y| (2..w - 2).all(|x| lit(x, *y))).collect();
        assert_eq!(bars.len(), 1, "{w}x{h}");
        (0..w).map(|x| buf[(x, bars[0])].symbol()).collect()
    }

    fn delete(history: &History, id: i64) {
        let mark = history.saved(id).unwrap().unwrap().mark;
        history.delete(&mark).unwrap();
    }

    fn press(browse: &mut Browse, code: KeyCode) -> Act {
        browse.take(Event::Key(code.into()), &mut |_| None)
    }

    fn type_in(browse: &mut Browse, history: &History, words: &str) {
        for c in words.chars() {
            assert_eq!(press(browse, KeyCode::Char(c)), Act::Search);
            browse.search(history);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn every_transcript_under_dates() {
        let (_dir, history) = new();
        let mut browse = Browse::new(&history).unwrap();
        let listed = |title: &str, words, when: &str| Listed {
            id: 1,
            title: title.into(),
            words,
            when: When::read(when).unwrap(),
            site: crate::platform::Site::Known(crate::platform::Platform::YouTube),
        };
        browse.today = When::read("2026-11-23 16:00").unwrap().day;
        browse.all = vec![
            listed("How bridges hold themselves up", 2277, "2026-11-23 15:02"),
            listed("Google's Neon is wild...", 2881, "2026-11-23 09:40"),
            listed("From the day before", 1, "2026-11-22 23:59"),
            listed(
                "The bridge that tore itself apart",
                3104,
                "2026-11-21 20:31",
            ),
            listed(
                "Arches: the oldest trick in the book",
                1512,
                "2026-11-16 10:00",
            ),
            listed("Building a bridge across a fjord", 3388, "2026-11-09 10:00"),
            listed("How engineers test a new bridge", 2045, "2026-10-28 10:00"),
            listed("Swing bridges", 1233, "2025-10-17 10:00"),
        ];
        let want = [
            "╭─ HISTORY  8 transcripts ──────── Mon 23rd November 2026 ╮",
            "│ ╭─────────────────────────────────────────────────────╮ │",
            "│ │ Search  Search your transcripts                     │ │",
            "│ ╰─────────────────────────────────────────────────────╯ │",
            "│                                                         │",
            "│ Today                                                   │",
            "│   ✓ How bridges hold themselves…   2,277 words   15:02  │",
            "│   ✓ Google's Neon is wild...       2,881 words   09:40  │",
            "│                                                         │",
            "│ Yesterday                                               │",
            "│   ✓ From the day before                1 word    23:59  │",
            "│                                                         │",
            "│ Saturday 21 November                                    │",
            "│   ✓ The bridge that tore itself…   3,104 words   20:31  │",
            "│                                                         │",
            "│ Earlier in November                                     │",
            "│   ✓ Arches: the oldest trick in…   1,512 words  16 Nov  │",
            "│   ✓ Building a bridge across a f…  3,388 words   9 Nov  │",
            "│                                                         │",
            "│ October                                                 │",
            "│   ✓ How engineers test a new bri…  2,045 words  28 Oct  │",
            "│                                                         │",
            "│ October 2025                                            │",
            "│   ✓ Swing bridges                  1,233 words  17 Oct  │",
            "╰─ ↑↓  Choose   ⏎  Open   Esc  Back ──────────────────────╯",
        ];
        assert_eq!(rows(&mut browse, &history, 59, 30)[..25], want);
        // A narrow screen hasn't room for the date on its edge.
        let top = rows(&mut browse, &history, 40, 30).remove(0);
        assert!(
            !top.contains("2026") && top.contains("8 transcripts"),
            "{top}"
        );
    }

    #[test]
    fn a_long_list_fills_the_screen_and_scrolls() {
        let (_dir, history, mut browse) = many(60);
        let all = rows(&mut browse, &history, 59, 24);
        assert!(all[23].starts_with('╰'), "{all:#?}");
        assert!(all[22].contains("↓ 44 more"), "{all:#?}");
        assert!(bar(&mut browse, &history, 59, 24).contains("Bridge 0 "));
        // Wherever it's gone to, the row that's chosen can be seen, and what
        // it says comes after is right.
        for step in [
            KeyCode::Down,
            KeyCode::PageDown,
            KeyCode::Up,
            KeyCode::PageUp,
        ] {
            for _ in 0..70 {
                press(&mut browse, step);
                let bar = bar(&mut browse, &history, 59, 24);
                let title = format!("Bridge {} ", browse.chosen);
                assert!(bar.contains(&title), "{bar}");
                let all = rows(&mut browse, &history, 59, 24).join("\n");
                let last = (0..60).rfind(|i| all.contains(&format!("Bridge {i} ")));
                let more = 59 - last.unwrap();
                assert_eq!(all.contains(&format!("↓ {more} more")), more > 0, "{all}");
                assert_eq!(all.contains("more"), more > 0, "{all}");
                assert_eq!(all.lines().count(), 24);
                assert!(all.lines().last().unwrap().starts_with('╰'), "{all}");
            }
        }
        assert_eq!(browse.chosen, 0);
        // Back at the top, the first date is in view again.
        let all = rows(&mut browse, &history, 59, 24).join("\n");
        assert!(all.contains("Today"), "{all}");
        // The end of it needs no row to say there's more.
        for _ in 0..70 {
            press(&mut browse, KeyCode::Down);
        }
        assert!(rows(&mut browse, &history, 59, 24)[22].contains("Bridge 59"));
    }

    #[test]
    fn the_wheel_chooses_too() {
        let (_dir, history, mut browse) = many(3);
        for (kind, want) in [
            (MouseEventKind::ScrollDown, 1),
            (MouseEventKind::ScrollDown, 2),
            (MouseEventKind::ScrollDown, 2),
            (MouseEventKind::ScrollUp, 1),
        ] {
            let mouse = ratatui::crossterm::event::MouseEvent {
                kind,
                column: 0,
                row: 0,
                modifiers: ratatui::crossterm::event::KeyModifiers::NONE,
            };
            browse.take(Event::Mouse(mouse), &mut |_| None);
            assert_eq!(browse.chosen, want);
        }
        assert_eq!(history.count().unwrap(), 3);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn what_a_search_finds() {
        let (_dir, history) = new();
        put(
            &history,
            0,
            "How bridges hold themselves up",
            &[
                "On a beam bridge it presses straight down into the piers.",
                "Suspension bridges turn the whole idea around. The deck hangs from cables, the cables pull on the towers, and the towers push the load down.",
                "So the cables matter.",
            ],
        );
        put(&history, 1, "Arches", &["No such thing here."]);
        put(&history, 2, "Cables: a history", &["Rope came first."]);
        let mut browse = Browse::new(&history).unwrap();
        browse.today = When::read("2026-11-23 16:00").unwrap().day;
        for l in &mut browse.all {
            l.when = When::read("2026-11-21 10:00").unwrap();
        }
        type_in(&mut browse, &history, "cables");
        let want = [
            "╭─ HISTORY  3 transcripts ──────── Mon 23rd November 2026 ╮",
            "│ ╭─────────────────────────────────────────────────────╮ │",
            "│ │ Search cables                                       │ │",
            "│ ╰─────────────────────────────────────────────────────╯ │",
            "│                                                         │",
            "│ 2 transcripts mention \"cables\"                          │",
            "│                                                         │",
            "│   ✓ Cables: a history                              Sat  │",
            "│     in its title                                        │",
            "│                                                         │",
            "│   ✓ How bridges hold themselves up                 Sat  │",
            "│     …The deck hangs from cables, the cables pull on…    │",
            "│     3 matches                                           │",
            "╰─ ↑↓  Choose   ⏎  Open   Esc  Back ──────────────────────╯",
        ];
        assert_eq!(rows(&mut browse, &history, 59, 30)[..14], want);
        // One, and none.
        type_in(&mut browse, &history, " matter");
        let all = rows(&mut browse, &history, 59, 30).join("\n");
        assert!(
            all.contains("1 transcript mentions \"cables matter\""),
            "{all}"
        );
        assert!(all.contains("So the cables matter."), "{all}");
        assert!(all.contains("1 match "), "{all}");
        type_in(&mut browse, &history, "x");
        let all = rows(&mut browse, &history, 59, 30).join("\n");
        assert!(
            all.contains("No transcripts mention \"cables matterx\""),
            "{all}"
        );
        assert_eq!(press(&mut browse, KeyCode::Enter), Act::Open);
        assert_eq!(browse.chosen_id(), None);
    }

    #[test]
    fn what_matches_is_amber() {
        let (_dir, history) = new();
        put(&history, 0, "Bridges", &["The deck hangs from cables."]);
        let mut browse = Browse::new(&history).unwrap();
        type_in(&mut browse, &history, "cab");
        let mut term = Terminal::new(TestBackend::new(59, 30)).unwrap();
        term.draw(|f| browse.draw(f, &history, true)).unwrap();
        let buf = term.backend().buffer();
        let amber: String = (0..30)
            .flat_map(|y| (0..59).map(move |x| (x, y)))
            .filter(|at| buf[*at].fg == AMBER)
            .map(|at| buf[at].symbol())
            .collect();
        assert_eq!(amber, "cables");
    }

    #[test]
    fn typing_searches_and_esc_clears_it_then_goes_back() {
        let (_dir, history, mut browse) = many(30);
        press(&mut browse, KeyCode::Down);
        // q is typing here.
        type_in(&mut browse, &history, "q");
        assert!(browse.found.as_ref().unwrap().ids.is_empty());
        assert_eq!(press(&mut browse, KeyCode::Backspace), Act::Search);
        browse.search(&history);
        assert!(browse.found.is_none());
        // Backspace with nothing in the box does nothing: it's typing.
        assert_eq!(press(&mut browse, KeyCode::Backspace), Act::Nothing);
        type_in(&mut browse, &history, "bridge");
        assert_eq!(browse.found.as_ref().unwrap().ids.len(), 30);
        assert_eq!(press(&mut browse, KeyCode::Esc), Act::Search);
        browse.search(&history);
        assert!(browse.found.is_none());
        assert_eq!(press(&mut browse, KeyCode::Esc), Act::Back);
        let ctrl_c = KeyEvent::new(
            KeyCode::Char('c'),
            ratatui::crossterm::event::KeyModifiers::CONTROL,
        );
        assert_eq!(browse.take(Event::Key(ctrl_c), &mut |_| None), Act::Quit);
    }

    #[test]
    fn enter_right_behind_what_is_typed_opens_what_it_finds() {
        let (_dir, history) = new();
        put(&history, 0, "Arches", &["stone"]);
        put(&history, 1, "Bridges", &["cables"]);
        let mut browse = Browse::new(&history).unwrap();
        let mut behind: std::collections::VecDeque<Event> = "rch\n"
            .chars()
            .map(|c| match c {
                '\n' => Event::Key(KeyCode::Enter.into()),
                c => Event::Key(KeyCode::Char(c).into()),
            })
            .collect();
        let first = Event::Key(KeyCode::Char('a').into());
        assert_eq!(browse.take(first, &mut |_| behind.pop_front()), Act::Search);
        browse.search(&history);
        let next = browse.next.pop_front().unwrap();
        assert_eq!(browse.take(next, &mut |_| None), Act::Open);
        let id = browse.chosen_id().unwrap();
        assert_eq!(history.saved(id).unwrap().unwrap().t.title, "Arches");
    }

    #[test]
    fn ctrl_c_right_behind_a_search_and_enter_quits() {
        let (_dir, history, mut browse) = many(3);
        let ctrl_c = KeyEvent::new(
            KeyCode::Char('c'),
            ratatui::crossterm::event::KeyModifiers::CONTROL,
        );
        let mut behind: VecDeque<Event> = [
            Event::Key(KeyCode::Char('a').into()),
            Event::Key(KeyCode::Enter.into()),
            Event::Key(ctrl_c),
        ]
        .into();
        let first = Event::Key(KeyCode::Char('c').into());
        assert_eq!(browse.take(first, &mut |_| behind.pop_front()), Act::Search);
        browse.search(&history);
        // The Enter, and the Ctrl-C still behind it.
        let next = browse.next.pop_front().unwrap();
        assert_eq!(browse.take(next, &mut |_| None), Act::Open);
        assert!(browse.quitting());
        let next = browse.next.pop_front().unwrap();
        assert_eq!(browse.take(next, &mut |_| None), Act::Quit);
        assert!(!browse.quitting());
    }

    #[test]
    fn one_saved_elsewhere_since_is_found_and_listed() {
        let (_dir, history, mut browse) = many(2);
        put(&history, 7, "Arches", &["stone"]);
        assert_eq!(browse.all.len(), 2);
        type_in(&mut browse, &history, "stone");
        assert!(browse.chosen_id().is_some());
        let all = rows(&mut browse, &history, 59, 24).join("\n");
        assert!(all.contains("1 transcript mentions"), "{all}");
        assert!(all.contains("Arches") && all.contains("1 match"), "{all}");
        press(&mut browse, KeyCode::Esc);
        browse.search(&history);
        let all = rows(&mut browse, &history, 59, 24).join("\n");
        assert!(
            all.contains("3 transcripts") && all.contains("Arches"),
            "{all}"
        );
        // One deleted elsewhere isn't found, nor listed once the search is
        // cleared.
        let id = browse.all[0].id;
        delete(&history, id);
        type_in(&mut browse, &history, "stone");
        assert_eq!(browse.chosen_id(), None);
        press(&mut browse, KeyCode::Esc);
        browse.search(&history);
        assert!(browse.all.iter().all(|t| t.id != id));
        let all = rows(&mut browse, &history, 59, 24).join("\n");
        assert!(all.contains("2 transcripts"), "{all}");
    }

    #[test]
    fn coming_back_is_to_the_same_place() {
        let (_dir, history, mut browse) = many(30);
        type_in(&mut browse, &history, "cables");
        for _ in 0..5 {
            press(&mut browse, KeyCode::Down);
        }
        let id = browse.chosen_id().unwrap();
        browse.refresh(&history).unwrap();
        assert_eq!(browse.chosen_id(), Some(id));
        assert_eq!(browse.field.text(), "cables");
        // Deleted, so the one after it has its place.
        let after = browse.ids()[6];
        delete(&history, id);
        browse.refresh(&history).unwrap();
        assert_eq!(browse.chosen_id(), Some(after));
        // The last one deleted leaves the one before it.
        for _ in 0..40 {
            press(&mut browse, KeyCode::Down);
        }
        let last = browse.chosen_id().unwrap();
        delete(&history, last);
        browse.refresh(&history).unwrap();
        assert_eq!(browse.chosen, 27);
        // And all of them leaves none.
        for id in browse.ids() {
            delete(&history, id);
        }
        browse.refresh(&history).unwrap();
        assert!(browse.is_empty());
        rows(&mut browse, &history, 59, 24);
    }

    /// So that Enter, pressed right behind what's typed, can't open the first
    /// of everything instead.
    #[test]
    fn a_search_that_fails_leaves_nothing_to_open() {
        let (dir, history, mut browse) = many(3);
        let db = rusqlite::Connection::open(dir.path().join("transclip.db")).unwrap();
        db.execute_batch("ALTER TABLE transcript_search RENAME TO elsewhere")
            .unwrap();
        browse.insert("cables");
        browse.search(&history);
        assert_eq!(browse.chosen_id(), None);
        let all = rows(&mut browse, &history, 59, 24).join("\n");
        assert!(all.contains("Couldn't search: "), "{all}");
        assert!(!all.contains("Bridge 0"), "{all}");
        assert_eq!(press(&mut browse, KeyCode::Enter), Act::Open);
        assert_eq!(browse.chosen_id(), None);
        for code in [KeyCode::Down, KeyCode::PageDown, KeyCode::Up] {
            press(&mut browse, code);
            assert_eq!(browse.chosen_id(), None);
        }
        // Clearing it goes back to everything.
        assert_eq!(press(&mut browse, KeyCode::Esc), Act::Search);
        browse.problem = None;
        browse.search(&history);
        assert!(browse.chosen_id().is_some());
        let all = rows(&mut browse, &history, 59, 24).join("\n");
        assert!(
            all.contains("Bridge 0") && !all.contains("Couldn't"),
            "{all}"
        );
    }

    /// On Windows a key is heard again as it's let go. What's said stays
    /// until the next is pressed.
    #[test]
    fn what_is_said_stays_until_a_key_is_pressed() {
        let (_dir, history, mut browse) = many(3);
        browse.say("Couldn't delete it: the disk is full".into());
        let mut let_go = KeyEvent::from(KeyCode::Enter);
        let_go.kind = KeyEventKind::Release;
        browse.hears(&Event::Key(let_go));
        browse.hears(&Event::FocusGained);
        let all = rows(&mut browse, &history, 59, 24).join("\n");
        assert!(all.contains("Couldn't delete it"), "{all}");
        browse.hears(&Event::Key(KeyCode::Down.into()));
        let all = rows(&mut browse, &history, 59, 24).join("\n");
        assert!(!all.contains("Couldn't delete it"), "{all}");
        browse.say("Couldn't delete it".into());
        browse.hears(&Event::Paste("x".into()));
        assert_eq!(browse.problem, None);
    }

    #[test]
    fn the_row_chosen_shows_before_the_date_it_is_under() {
        let (_dir, history, mut browse) = many(30);
        for h in 6..12 {
            for chosen in [0, 1, 29] {
                browse.chosen = chosen;
                let all = rows(&mut browse, &history, 59, h).join("\n");
                assert!(all.contains(&format!("Bridge {chosen} ")), "{h}: {all}");
            }
        }
    }

    #[test]
    fn any_size_of_screen_will_do() {
        let (_dir, history, mut browse) = many(30);
        for search in ["", "cables", "nothing like it"] {
            browse.field.clear();
            browse.insert(search);
            browse.search(&history);
            for chosen in [0, 7, 29] {
                browse.chosen = chosen;
                for w in [12, 30, 59, 100, 200] {
                    for h in 3..40 {
                        rows(&mut browse, &history, w, h);
                        if h > 8 && w > 20 && search != "nothing like it" {
                            bar(&mut browse, &history, w.min(100), h);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn something_going_wrong_is_said() {
        let (_dir, history, mut browse) = many(2);
        browse.say("Couldn't open that transcript: its file is damaged".into());
        let all = rows(&mut browse, &history, 59, 24).join("\n");
        assert!(all.contains("Couldn't open that transcript"), "{all}");
        assert!(all.contains("Bridge 0"), "{all}");
    }

    #[test]
    fn the_words_round_a_match_fit_and_hold_it() {
        let text = "Suspension bridges turn the whole idea around. The deck hangs from cables, the cables pull on the towers.";
        for word in ["Suspension", "deck", "towers"] {
            let at = text.find(word).unwrap();
            let hit = at..at + word.len();
            for width in 12..120 {
                let part = around(text, hit.clone(), width);
                let shown = &text[part.clone()];
                assert!(shown.contains(word), "{width}: {shown}");
                let marks = usize::from(part.start > 0) + usize::from(part.end < text.len());
                assert!(shown.len() + marks <= width, "{width}: {shown}");
            }
        }
        // Whole words, where they fit.
        let at = text.find("deck").unwrap();
        let part = around(text, at..at + 4, 40);
        assert!(!text[part.clone()].starts_with(' '));
        assert!(text[..part.start].ends_with(' '));
        assert!(text[part.end..].starts_with(' '));
        // Letters that take up two columns, and one long word.
        let wide = "日本語の橋のビデオ".repeat(9);
        let at = wide.find("橋").unwrap();
        let part = around(&wide, at..at + "橋".len(), 20);
        assert!(textwrap::core::display_width(&wide[part]) <= 20);
    }
}
