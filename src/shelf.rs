//! Audio and Videos: what's been kept, from links and a person's own.

use std::collections::VecDeque;

use anyhow::Result;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};
use ratatui::{DefaultTerminal, Frame};

use crate::dates::Day;
use crate::field::{self, Edit, Field, Look};
use crate::history::{Keeping, VideoKey};
use crate::library::{Item, Kind, Library};
use crate::look::{self, DEL, ENTER, Hint, MORE, MUTED, RED, Strand, capped, green, marker};
use crate::saving::size;
use crate::scribe::Model;
use crate::typing::{self, typed};
use crate::{cleanup, icons, text, viewer};

/// The library's pages, which Tab goes across.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    History,
    Audio,
    Videos,
    Bin,
}

impl Tab {
    pub fn next(self) -> Tab {
        match self {
            Tab::History => Tab::Audio,
            Tab::Audio => Tab::Videos,
            Tab::Videos => Tab::Bin,
            Tab::Bin => Tab::History,
        }
    }

    pub fn of(kind: Kind) -> Tab {
        match kind {
            Kind::Audio => Tab::Audio,
            Kind::Video => Tab::Videos,
        }
    }

    /// The frame of a page `width` wide, with all of them on it and this one lit.
    pub fn frame(self, width: u16) -> Block<'static> {
        let names = ["History", "Audio", "Videos", "Bin"];
        look::tabbed(&names, self as usize, width)
    }
}

/// What's asked for.
#[derive(Debug, PartialEq)]
pub enum Asked {
    Back,
    Quit,
    /// The next tab.
    Next,
    /// The map of it all.
    Map,
    /// Go to its own page.
    Open(Box<Item>),
    /// Make something of these, in the order they were chosen in.
    Use(Vec<Item>),
    /// Open its transcript.
    Transcript(i64),
    /// Make one.
    Transcribe(Box<Item>),
    /// Choose what transcribes.
    Model,
    /// Choose a file of theirs to add.
    Add,
}

pub struct Shelf<'a> {
    library: &'a Library,
    kind: Kind,
    keeping: Keeping,
    today: Day,
    /// From links, and then their own, each with its transcript in
    /// History, if it has one.
    all: Vec<(Item, Option<i64>)>,
    /// Which of those are listed: all of them, but for what's searched for.
    listed: Vec<usize>,
    /// The one chosen, by its place in that.
    at: usize,
    field: Field,
    /// Whether typing goes in the box.
    searching: bool,
    help: bool,
    /// Those chosen with Space, in that order.
    ticked: Vec<i64>,
    said: Option<(String, bool)>,
    /// What would transcribe one.
    pub model: Model,
}

impl<'a> Shelf<'a> {
    pub fn new(library: &'a Library, kind: Kind, keeping: Keeping) -> Shelf<'a> {
        Shelf {
            library,
            kind,
            keeping,
            today: Day::today(),
            all: Vec::new(),
            listed: Vec::new(),
            at: 0,
            field: Field::new(),
            searching: false,
            help: false,
            ticked: Vec::new(),
            said: None,
            model: Model::default(),
        }
    }

    /// Read them again. `words` finds a video's transcript.
    pub fn refresh(&mut self, words: impl Fn(&VideoKey) -> Option<i64>) {
        let all = match self.library.list(self.kind) {
            Ok(all) => all,
            Err(e) => {
                self.said = Some((format!("Couldn't read the list: {e}"), true));
                return;
            }
        };
        let (own, links): (Vec<Item>, Vec<Item>) = all.into_iter().partition(Item::own);
        self.all = [links, own]
            .concat()
            .into_iter()
            .map(|i| (words(&VideoKey::kept_as(&i.media.video_id)), i))
            .map(|(words, i)| (i, words))
            .collect();
        self.ticked
            .retain(|id| self.all.iter().any(|(i, _)| i.id == *id));
        self.look();
    }

    /// List those with what's in the box in their name, or in whose they are.
    fn look(&mut self) {
        let wanted = self.field.text().trim().to_lowercase();
        let has = |words: &str| words.to_lowercase().contains(&wanted);
        let found = |i: &usize| {
            let media = &self.all[*i].0.media;
            has(&media.title) || media.whose.as_deref().is_some_and(has)
        };
        self.listed = (0..self.all.len()).filter(found).collect();
        self.at = self.at.min(self.listed.len().saturating_sub(1));
    }

    /// None are chosen any more.
    pub fn untick(&mut self) {
        self.ticked.clear();
    }

    pub fn say(&mut self, words: impl Into<String>, wrong: bool) {
        self.said = Some((words.into(), wrong));
    }

    fn one(&self) -> Option<&Item> {
        self.listed.get(self.at).map(|i| &self.all[*i].0)
    }

    /// Its transcript, if it has one.
    fn words(&self) -> Option<i64> {
        self.listed.get(self.at).and_then(|i| self.all[*i].1)
    }

    pub fn ask(&mut self, terminal: &mut DefaultTerminal) -> Result<Asked> {
        let mut waiting: VecDeque<(Event, bool)> = VecDeque::new();
        loop {
            cleanup::draw(terminal, |f| self.draw(f))?;
            let Some((event, alone)) = waiting.pop_front() else {
                if event::poll(field::stays_for(self.searching.then_some(&self.field)))? {
                    let first = typing::read()?;
                    waiting.extend(typing::arrived_alone(first, &mut typing::right_behind));
                }
                continue;
            };
            match event {
                Event::Key(k) if k.kind == KeyEventKind::Press => {
                    if let Some(asked) = self.key(&k, alone) {
                        return Ok(asked);
                    }
                }
                Event::Paste(pasted) if self.searching => {
                    self.field.insert(pasted.trim());
                    self.look();
                }
                _ => {}
            }
        }
    }

    /// `alone`: whether it came on its own, not as part of a paste.
    fn key(&mut self, k: &KeyEvent, alone: bool) -> Option<Asked> {
        if viewer::is_ctrl_c(k) {
            return Some(Asked::Quit);
        }
        let repeats = typing::repeats(k);
        if self.help {
            self.help = false;
            return (k.code == KeyCode::Char('?')).then_some(Asked::Map);
        }
        if self.searching && self.search_key(k) {
            return None;
        }
        if matches!(k.code, KeyCode::Char(_)) && (!alone || typing::held(k)) {
            return None;
        }
        self.said = None;
        let last = self.listed.len().saturating_sub(1);
        match k.code {
            KeyCode::Char('/') => self.searching = true,
            KeyCode::Char('?') => self.help = true,
            // What was searched for, before the page.
            KeyCode::Esc if !self.field.is_empty() => {
                self.field.clear();
                self.look();
            }
            KeyCode::Esc if !self.ticked.is_empty() => self.ticked.clear(),
            KeyCode::Esc => return Some(Asked::Back),
            KeyCode::Tab => return Some(Asked::Next),
            KeyCode::Char(' ') => {
                let item = self.one()?;
                let (id, there) = (item.id, item.there());
                match self.ticked.iter().position(|t| *t == id) {
                    Some(at) => {
                        self.ticked.remove(at);
                    }
                    None if !there => self.gone(),
                    None => self.ticked.push(id),
                }
            }
            KeyCode::Up => self.at = self.at.saturating_sub(1),
            KeyCode::Down => self.at = (self.at + 1).min(last),
            KeyCode::Home => self.at = 0,
            KeyCode::End => self.at = last,
            KeyCode::Char('a' | 'A') => return Some(Asked::Add),
            KeyCode::Char('m' | 'M') if self.one().is_some() && self.words().is_none() => {
                return Some(Asked::Model);
            }
            KeyCode::Char('t' | 'T') => {
                let item = self.one()?;
                return match self.words() {
                    Some(id) => Some(Asked::Transcript(id)),
                    None if !item.there() => {
                        self.gone();
                        None
                    }
                    None => Some(Asked::Transcribe(Box::new(item.clone()))),
                };
            }
            KeyCode::Enter if !self.ticked.is_empty() => {
                let item = |id: &i64| {
                    let mut all = self.all.iter().map(|(item, _)| item);
                    all.find(|i| i.id == *id).cloned()
                };
                return Some(Asked::Use(self.ticked.iter().filter_map(item).collect()));
            }
            KeyCode::Enter => return Some(Asked::Open(Box::new(self.one()?.clone()))),
            // Held down, it's not for one after another.
            KeyCode::Delete | KeyCode::Backspace | KeyCode::Char('x' | 'X') if repeats => {
                self.said = Some((typing::LET_GO.into(), false));
            }
            KeyCode::Delete | KeyCode::Backspace | KeyCode::Char('x' | 'X') => {
                let id = self.one()?.id;
                self.said = Some(match self.library.delete(id) {
                    Ok(true) => (self.keeping.until_when(self.today), false),
                    Ok(false) => (
                        "Off the list. Your own file hasn't been touched.".into(),
                        false,
                    ),
                    Err(e) => (format!("Couldn't delete it: {e}"), true),
                });
                // What's left is as it was, without being looked up again.
                if self
                    .library
                    .one(id)
                    .is_ok_and(|i| i.is_none_or(|i| i.deleted.is_some()))
                {
                    self.all.retain(|(i, _)| i.id != id);
                    self.ticked.retain(|t| *t != id);
                    self.look();
                }
            }
            _ => {}
        }
        None
    }

    /// A key while typing goes in the box. Whether it was for that.
    fn search_key(&mut self, k: &KeyEvent) -> bool {
        match k.code {
            KeyCode::Esc if self.field.is_empty() => self.searching = false,
            KeyCode::Esc => self.field.clear(),
            KeyCode::Down | KeyCode::Enter => {
                self.searching = false;
                return true;
            }
            KeyCode::Tab => return false,
            _ => match typed(k) {
                Some(c) => {
                    self.field.insert(&c.to_string());
                }
                // With nothing left to rub out, it still isn't for the list.
                None if self.field.key(k) == Edit::Nothing => {
                    return matches!(k.code, KeyCode::Backspace | KeyCode::Delete);
                }
                None => {}
            },
        }
        self.at = 0;
        self.look();
        true
    }

    fn gone(&mut self) {
        self.say(
            "That file isn't where it was. It's been moved, renamed or deleted.",
            true,
        );
    }

    /// The keys at the bottom, and what Esc does.
    fn keys(&self) -> (Vec<(&'static str, String)>, Hint<'static>) {
        let said = |hints: &[Hint<'static>]| -> Vec<_> {
            hints.iter().map(|(k, w)| (*k, w.to_string())).collect()
        };
        if self.searching {
            return (said(&[(ENTER, "List")]), ("Esc", "Back"));
        }
        match (self.ticked.len(), self.one()) {
            (0, None) => (said(&[("A", "Add"), MORE]), ("Esc", "Back")),
            (0, Some(_)) => (said(&[(ENTER, "Open"), DEL, MORE]), ("Esc", "Back")),
            (n, _) => {
                let these = match n {
                    1 => "Use this one".to_string(),
                    n => format!("Use these {n}"),
                };
                let mut keys = vec![(ENTER, these)];
                keys.extend(said(&[("Space", "Choose"), MORE]));
                (keys, ("Esc", "Unselect"))
            }
        }
    }

    /// What every key here does, in plain words.
    fn what_keys_do(&self) -> Vec<look::Keys<'static>> {
        let mut one = vec![
            (ENTER, "Open its own page"),
            ("Del", "Bin it, or take your own off the list"),
        ];
        match (self.one(), self.words()) {
            (None, _) => one.clear(),
            (_, Some(_)) => one.push(("T", "Read its transcript")),
            (_, None) => {
                one.push(match self.model {
                    Model::ElevenLabs => ("T", "Transcribe it with ElevenLabs"),
                    Model::Parakeet => ("T", "Transcribe it with Parakeet"),
                });
                one.push(("M", "Change what transcribes it"));
            }
        }
        let list = vec![
            ("/", "Search"),
            ("Space", "Choose several, to make something of them"),
            ("A", "Add files of your own"),
        ];
        let anywhere = vec![
            ("Tab", "History, Audio, Videos and the bin"),
            ("?", "Again: a map of it all, to go anywhere"),
            ("Esc", "Back"),
        ];
        let name = match self.kind {
            Kind::Audio => "On this recording",
            Kind::Video => "On this video",
        };
        let groups = [(name, one), ("On the list", list), ("Anywhere", anywhere)];
        groups.into_iter().filter(|(_, k)| !k.is_empty()).collect()
    }

    fn draw(&self, f: &mut Frame) {
        let whole = capped(f.area());
        if self.help {
            return look::more(f, whole, &self.what_keys_do());
        }
        let area = look::above_keys(whole);
        let width = area.width.saturating_sub(4) as usize;
        let room = area.height.saturating_sub(2) as usize;
        let lines = self.list(width, room);
        let (keys, way_out) = self.keys();
        let keys: Vec<Hint> = keys.iter().map(|(k, w)| (*k, w.as_str())).collect();
        let frame = Tab::of(self.kind).frame(area.width);
        let frame = look::edges(f, area, frame, &keys, way_out);
        f.render_widget(Paragraph::new(lines).block(frame), area);
    }

    /// The search, as a quiet line until it's wanted.
    fn top(&self, width: usize) -> Vec<Line<'static>> {
        if self.searching || !self.field.is_empty() {
            let look = Look {
                label: "",
                placeholder: match self.kind {
                    Kind::Audio => "Search your audio",
                    Kind::Video => "Search your videos",
                },
                key: None,
                glow: Default::default(),
                focus: self.searching.then_some(self.field.blink()),
                ..Look::default()
            };
            return self.field.lines(width, &look).into();
        }
        let one = match self.kind {
            Kind::Audio => "recording",
            Kind::Video => "video",
        };
        let kept: u64 = self
            .all
            .iter()
            .filter(|(i, _)| i.media.kept)
            .map(|(i, _)| i.media.bytes)
            .sum();
        let what = match (self.all.len(), kept) {
            (0, _) => return Vec::new(),
            (1, 0) => format!("1 {one}"),
            (n, 0) => format!("{n} {one}s"),
            (1, kept) => format!("1 {one} · {}", size(kept)),
            (n, kept) => format!("{n} {one}s · {}", size(kept)),
        };
        look::search_box(&what, width).into()
    }

    fn list(&self, width: usize, room: usize) -> Vec<Line<'static>> {
        let muted = Style::new().fg(MUTED);
        // On a narrow screen the length goes.
        let (length_w, size_w) = if width >= 34 { (9, 9) } else { (0, 9) };
        let tick_w = if self.ticked.is_empty() { 0 } else { 2 };
        let name_w = width.saturating_sub(5 + tick_w + length_w + size_w).max(4);
        let right = |s: &str, w: usize| match w {
            0 => String::new(),
            w => format!("{s:>w$}"),
        };
        let row = |at: usize| {
            let item = &self.all[self.listed[at]].0;
            let on = at == self.at;
            let style = if on {
                Style::new().fg(green()).add_modifier(Modifier::BOLD)
            } else if item.there() {
                look::text()
            } else {
                Style::new().fg(look::faint())
            };
            let value = if on { style } else { muted };
            let title = look::cut(&item.media.title, name_w);
            let pad = name_w.saturating_sub(Span::raw(title.as_str()).width());
            let length = item.media.length.map_or("—".into(), text::clock);
            let mut spans = vec![marker(on), Span::raw(" ")];
            if tick_w > 0 {
                spans.push(look::tick(self.ticked.contains(&item.id)));
                spans.push(Span::raw(" "));
            }
            spans.extend([
                mark(item),
                Span::raw(" "),
                Span::styled(title + &" ".repeat(pad), style),
                Span::styled(right(&length, length_w), value),
                Span::styled(right(&size(item.media.bytes), size_w), value),
            ]);
            look::banded(spans, on)
        };
        // The list, and which line the row that's chosen is on.
        let mut list = Vec::new();
        let mut chosen = 0;
        let links = self
            .listed
            .iter()
            .filter(|i| !self.all[**i].0.own())
            .count();
        for (name, rows) in [
            ("From links", 0..links),
            ("Yours", links..self.listed.len()),
        ] {
            if rows.is_empty() {
                continue;
            }
            if !list.is_empty() {
                list.push(Line::default());
            }
            list.push(look::heading(name));
            for at in rows {
                if at == self.at {
                    chosen = list.len();
                }
                list.push(row(at));
            }
        }
        if list.is_empty() {
            let none = match (self.all.is_empty(), self.kind) {
                (false, _) => "None with that in the name.",
                (true, Kind::Audio) => {
                    "Nothing yet. Audio you keep from links goes here, and your own recordings \
                     once you've made something from them."
                }
                (true, Kind::Video) => {
                    "Nothing yet. Videos you keep from links go here, and your own once you've \
                     made something from them."
                }
            };
            for l in textwrap::wrap(none, width.saturating_sub(2).max(1)) {
                list.push(Line::styled(format!("  {l}"), muted));
            }
        }
        // On a short screen the list comes before the gaps round the search.
        let gap = usize::from(room > 10);
        let mut lines = vec![Line::default(); gap];
        let top = self.top(width);
        if !top.is_empty() {
            lines.extend(top);
            lines.extend(vec![Line::default(); gap]);
        }
        let said = self.said_line(width);
        let under = usize::from(said.is_some()) * (1 + gap);
        let view = room.saturating_sub(lines.len() + under).max(1);
        let from = (chosen + 1).saturating_sub(view);
        let from = if list.len() <= view { 0 } else { from };
        lines.extend(list.into_iter().skip(from).take(view));
        if let Some(said) = said {
            lines.resize(room.saturating_sub(1), Line::default());
            lines.push(said);
        }
        lines
    }

    fn said_line(&self, width: usize) -> Option<Line<'static>> {
        let (said, wrong) = self.said.as_ref()?;
        Some(Line::styled(
            format!("  {}", look::cut(said, width.saturating_sub(2))),
            Style::new().fg(if *wrong { RED } else { green() }),
        ))
    }
}

/// Where it's from: a site's mark, or that it's a person's own.
pub fn mark(item: &Item) -> Span<'static> {
    match (item.site(), item.media.kind) {
        (Some(site), _) => icons::mark(&site),
        (None, kind) => Strand::from(kind).mark(),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::library::Media;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::KeyModifiers;

    fn some() -> (tempfile::TempDir, Library) {
        let dir = tempfile::tempdir().unwrap();
        let library = Library::open(&dir.path().join("library.db")).unwrap();
        for (kind, title, link, kept) in [
            (Kind::Video, "They said it had diamonds inside", true, true),
            (Kind::Video, "Beach day", false, false),
            (Kind::Audio, "They said it had diamonds inside", true, true),
        ] {
            let path = dir.path().join(format!("{title}.{}", kind.word()));
            std::fs::write(&path, "x").unwrap();
            let media = Media {
                kind,
                video_id: title.into(),
                title: title.into(),
                whose: link.then(|| "Channel name".into()),
                link: link.then(|| "https://www.youtube.com/watch?v=abc123XYZ_0".into()),
                published: Some("27 Dec 2026".into()),
                path,
                kept,
                imported_from: None,
                length: Some(680.0),
                bytes: 212_000_000,
                picture: (kind == Kind::Video).then(|| "1080p H.264".into()),
                sound: Some("Opus stereo, 48 kHz".into()),
                filmed: None,
                description: Some("All about it.".into()),
            };
            library.add(&media).unwrap();
        }
        (dir, library)
    }

    fn shelf(library: &Library, kind: Kind) -> Shelf<'_> {
        let mut shelf = Shelf::new(library, kind, Keeping::default());
        shelf.refresh(|key| key.as_str().starts_with("They").then_some(7));
        shelf
    }

    fn press(shelf: &mut Shelf, code: KeyCode) -> Option<Asked> {
        shelf.key(&KeyEvent::new(code, KeyModifiers::NONE), true)
    }

    fn screen(shelf: &Shelf, w: u16, h: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| shelf.draw(f)).unwrap();
        let buf = term.backend().buffer();
        let row = |y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>();
        (0..h).map(row).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn links_and_a_persons_own_are_listed_apart() {
        let (_dir, library) = some();
        let mut shelf = shelf(&library, Kind::Video);
        let shown = screen(&shelf, 59, 34);
        for word in [
            "│  Type / to search 2 videos · 212 MB  ",
            "From links",
            "Yours",
            "Beach day",
            "11:20",
        ] {
            assert!(shown.contains(word), "{word}\n{shown}");
        }
        assert_eq!(
            press(&mut shelf, KeyCode::Char('t')),
            Some(Asked::Transcript(7))
        );
        press(&mut shelf, KeyCode::Down);
        assert_eq!(press(&mut shelf, KeyCode::Char('?')), None);
        let more = screen(&shelf, 59, 34);
        assert!(more.contains("Transcribe it with Parakeet"), "{more}");
        assert_eq!(press(&mut shelf, KeyCode::Char('?')), Some(Asked::Map));
        let asked = press(&mut shelf, KeyCode::Char('t'));
        assert!(matches!(asked, Some(Asked::Transcribe(i)) if i.media.title == "Beach day"));
        assert_eq!(press(&mut shelf, KeyCode::Char('a')), Some(Asked::Add));
        // All of it is on its own page.
        let asked = press(&mut shelf, KeyCode::Enter);
        assert!(matches!(asked, Some(Asked::Open(i)) if i.media.title == "Beach day"));
        assert_eq!(press(&mut shelf, KeyCode::Tab), Some(Asked::Next));
        assert_eq!(press(&mut shelf, KeyCode::Esc), Some(Asked::Back));
    }

    #[test]
    fn space_chooses_several_to_make_something_of() {
        let (dir, library) = some();
        let mut shelf = shelf(&library, Kind::Video);
        press(&mut shelf, KeyCode::Down);
        press(&mut shelf, KeyCode::Char(' '));
        assert!(screen(&shelf, 59, 34).contains("Use this one"));
        press(&mut shelf, KeyCode::Up);
        press(&mut shelf, KeyCode::Char(' '));
        let shown = screen(&shelf, 59, 34);
        assert!(shown.contains("✓ ▷ Beach day") || cfg!(windows), "{shown}");
        assert!(shown.contains("Use these 2"), "{shown}");
        let Some(Asked::Use(items)) = press(&mut shelf, KeyCode::Enter) else {
            panic!("they weren't used");
        };
        let titles: Vec<&str> = items.iter().map(|i| i.media.title.as_str()).collect();
        assert_eq!(titles, ["Beach day", "They said it had diamonds inside"]);
        // One that's deleted isn't chosen any more, nor any after Esc.
        press(&mut shelf, KeyCode::Delete);
        assert_eq!(shelf.ticked.len(), 1);
        assert_eq!(press(&mut shelf, KeyCode::Esc), None);
        assert!(shelf.ticked.is_empty());
        // One that isn't there can't be.
        std::fs::remove_file(dir.path().join("Beach day.video")).unwrap();
        press(&mut shelf, KeyCode::Char(' '));
        assert!(shelf.ticked.is_empty());
        assert!(screen(&shelf, 59, 34).contains("isn't where it was"));
    }

    #[test]
    fn tab_goes_round_the_library() {
        let mut tab = Tab::History;
        let mut round = Vec::new();
        for _ in 0..4 {
            round.push(tab);
            tab = tab.next();
        }
        assert_eq!(round, [Tab::History, Tab::Audio, Tab::Videos, Tab::Bin]);
        assert_eq!(tab, Tab::History);
        let (_dir, library) = some();
        let shown = screen(&shelf(&library, Kind::Audio), 59, 34);
        assert!(shown.contains("History   Audio   Videos   Bin"), "{shown}");
    }

    #[test]
    fn a_search_finds_them_by_name_or_by_whose_they_are() {
        let (_dir, library) = some();
        let mut shelf = shelf(&library, Kind::Video);
        let typed = |shelf: &mut Shelf, words: &str| {
            for c in words.chars() {
                assert_eq!(press(shelf, KeyCode::Char(c)), None);
            }
        };
        typed(&mut shelf, "/ t");
        let shown = screen(&shelf, 59, 34);
        assert!(
            shown.contains("They said") && !shown.contains("Beach"),
            "{shown}"
        );
        press(&mut shelf, KeyCode::Esc);
        assert!(screen(&shelf, 59, 34).contains("Beach"));
        // Whose it is, whatever the letters are, and keys that are letters.
        typed(&mut shelf, "CHANNEL");
        assert_eq!(shelf.listed.len(), 1);
        typed(&mut shelf, "ax?/");
        assert!(screen(&shelf, 59, 34).contains("None with that in the name."));
        press(&mut shelf, KeyCode::Esc);
        // Out of the box to what's found, where they're keys again.
        typed(&mut shelf, "beach");
        assert_eq!(press(&mut shelf, KeyCode::Enter), None);
        let asked = press(&mut shelf, KeyCode::Enter);
        assert!(matches!(asked, Some(Asked::Open(i)) if i.media.title == "Beach day"));
        // Esc clears it before it leaves the page.
        assert_eq!(press(&mut shelf, KeyCode::Esc), None);
        assert_eq!(shelf.listed.len(), 2);
        // With nothing in the box, Esc only puts it away.
        press(&mut shelf, KeyCode::Char('/'));
        assert_eq!(press(&mut shelf, KeyCode::Esc), None);
        assert_eq!(press(&mut shelf, KeyCode::Esc), Some(Asked::Back));
    }

    #[test]
    fn deleting_says_what_became_of_it() {
        let (dir, library) = some();
        let mut shelf = shelf(&library, Kind::Video);
        press(&mut shelf, KeyCode::Backspace);
        assert!(screen(&shelf, 59, 34).contains("In the bin until "));
        assert_eq!(library.binned().unwrap().len(), 1);
        press(&mut shelf, KeyCode::Delete);
        assert!(screen(&shelf, 59, 34).contains("Your own file hasn't been touched."));
        assert!(dir.path().join("Beach day.video").exists());
        assert!(screen(&shelf, 59, 34).contains("Nothing yet."));
        for key in [
            KeyCode::Enter,
            KeyCode::Delete,
            KeyCode::Char('t'),
            KeyCode::Down,
        ] {
            assert_eq!(press(&mut shelf, key), None);
        }
    }

    #[test]
    fn one_that_has_been_moved_says_so() {
        let (dir, library) = some();
        std::fs::remove_file(dir.path().join("Beach day.video")).unwrap();
        let mut shelf = shelf(&library, Kind::Video);
        press(&mut shelf, KeyCode::Down);
        assert_eq!(press(&mut shelf, KeyCode::Char('t')), None);
        assert!(screen(&shelf, 59, 34).contains("isn't where it was"));
    }

    #[test]
    fn it_fits_any_screen_with_the_one_chosen_in_sight() {
        let (_dir, library) = some();
        for in_word in [false, true] {
            look::set_words(look::Words {
                in_word,
                ..look::words()
            });
            let mut shelf = shelf(&library, Kind::Video);
            press(&mut shelf, KeyCode::Down);
            for (w, h) in [
                (59, 40),
                (59, 14),
                (59, 8),
                (30, 12),
                (12, 5),
                (4, 2),
                (150, 60),
            ] {
                let shown = screen(&shelf, w, h);
                assert!(w < 30 || shown.contains("Beach"), "{w}x{h}\n{shown}");
            }
        }
    }

    /// Held down to rub out what's been typed, it stops at that.
    #[test]
    fn rubbing_out_a_search_never_deletes_what_is_listed() {
        let (_dir, library) = some();
        for key in [KeyCode::Backspace, KeyCode::Delete] {
            let mut shelf = shelf(&library, Kind::Video);
            let all = shelf.all.len();
            assert_eq!(all, 2);
            press(&mut shelf, KeyCode::Char('/'));
            press(&mut shelf, KeyCode::Char('b'));
            press(&mut shelf, KeyCode::Char('e'));
            for _ in 0..6 {
                press(&mut shelf, key);
            }
            assert_eq!((shelf.all.len(), shelf.searching), (all, true));
        }
    }

    /// However long its first repeat takes to come.
    #[test]
    fn del_held_down_takes_only_one() {
        let (_dir, library) = some();
        let mut shelf = shelf(&library, Kind::Video);
        let all = shelf.all.len();
        press(&mut shelf, KeyCode::Delete);
        for later in [500, 90, 30, 0] {
            typing::pressed_sooner(Duration::from_millis(later));
            press(&mut shelf, KeyCode::Delete);
            assert_eq!(shelf.all.len(), all - 1);
            assert!(screen(&shelf, 59, 34).contains(typing::LET_GO));
        }
        typing::pressed_sooner(typing::Last::ONE_PRESS);
        press(&mut shelf, KeyCode::Delete);
        assert_eq!(shelf.all.len(), all - 2);
    }
}
