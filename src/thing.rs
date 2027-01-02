//! A file's or a link's own page: its transcripts, its audio, and what it's
//! made from or part of, each a press away.

use std::collections::VecDeque;

use anyhow::Result;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::{DefaultTerminal, Frame};

use crate::dates::Day;
use crate::field::{self, Field, Look};
use crate::history::VideoKey;
use crate::library::{Item, Kind};
use crate::look::{self, DEL, ENTER, Hint, MORE, MUTED, RED, Strand, capped, green, marker};
use crate::platform::Site;
use crate::saving::size;
use crate::scribe::Model;
use crate::{cleanup, icons, save, saver, text, typing, viewer};

/// A transcript of it.
#[derive(Clone, Debug)]
pub struct Words {
    pub id: i64,
    /// "Parakeet", "its own captions".
    pub by: String,
    pub count: usize,
    pub day: Day,
}

/// One that it's made from, or part of.
#[derive(Clone, Debug)]
pub struct Other {
    pub key: VideoKey,
    pub title: String,
    pub strand: Strand,
    pub length: Option<f64>,
}

/// All that's known of it.
#[derive(Clone, Debug)]
pub struct Thing {
    pub key: VideoKey,
    pub title: String,
    pub site: Site,
    /// For one that's from a link.
    pub link: Option<String>,
    pub whose: Option<String>,
    /// Where a file of theirs was when it was transcribed.
    pub was: Option<String>,
    pub length: Option<f64>,
    /// The file it is, if that's in the library: a video, or audio.
    pub file: Option<Item>,
    /// Audio that's been taken from it, or that's all that's kept of it.
    pub audio: Option<Item>,
    /// Newest first.
    pub words: Vec<Words>,
    pub made_from: Vec<Other>,
    pub part_of: Vec<Other>,
    /// Each file it's made from has words, and they haven't been put together.
    pub can_put_together: bool,
}

impl Thing {
    /// Whether there's nothing left of it.
    pub fn is_empty(&self) -> bool {
        self.file.is_none() && self.audio.is_none() && self.words.is_empty()
    }

    fn joined(&self) -> bool {
        !self.made_from.is_empty()
    }

    pub fn mark(&self) -> Span<'static> {
        match (&self.site, &self.file) {
            (Site::Own, Some(file)) => Strand::from(file.media.kind).mark(),
            (Site::Own, None) if self.joined() => Strand::Words.mark(),
            (Site::Own, None) => own_mark(self.was.as_deref().unwrap_or_default()),
            (site, _) => icons::mark(site),
        }
    }
}

/// The mark for a file of theirs, by where it is; or for what's been put
/// together from several, which isn't anywhere.
pub fn own_mark(place: &str) -> Span<'static> {
    match crate::media::is_video(std::path::Path::new(place)) {
        Some(true) => Strand::Video,
        Some(false) => Strand::Audio,
        None => Strand::Words,
    }
    .mark()
}

#[derive(Debug, PartialEq, Eq)]
pub enum Asked {
    Back,
    Quit,
    /// Open a transcript.
    Words(i64),
    /// Put the words of the files it's made from together.
    PutTogether,
    Transcribe,
    TakeAudio,
    /// Go to another's page.
    Other(VideoKey),
    /// Put a transcript, or a file that's kept, in the bin.
    DeleteWords(i64),
    DeleteFile(i64),
    /// The map of it all.
    Map,
    /// Call it this.
    Rename(String),
    /// Choose what transcribes.
    Model,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Words(usize),
    PutTogether,
    Transcribe,
    Audio,
    TakeAudio,
    /// The file it is, if Transclip has kept that.
    File,
    From(usize),
    PartOf(usize),
}

pub struct Page {
    pub thing: Thing,
    pub model: Model,
    at: usize,
    said: Option<(String, bool)>,
    today: Day,
    help: bool,
    /// Its new name, while that's typed.
    typing: Option<Field>,
    /// Whether there's a way to the map from here.
    pub has_map: bool,
}

impl Page {
    pub fn new(thing: Thing, model: Model) -> Page {
        Page {
            thing,
            model,
            at: 0,
            said: None,
            today: Day::today(),
            help: false,
            typing: None,
            has_map: false,
        }
    }

    /// Start on its audio, as when that's just been kept.
    pub fn on_its_audio(&mut self) {
        let at = self.rows().iter().position(|r| *r == Row::Audio);
        self.at = at.unwrap_or(self.at);
    }

    /// Go to the transcript that's just been made.
    pub fn on_the_newest(&mut self) {
        self.at = 0;
    }

    /// As it is now.
    pub fn set(&mut self, thing: Thing) {
        self.thing = thing;
        self.at = self.at.min(self.rows().len().saturating_sub(1));
    }

    pub fn say(&mut self, words: impl Into<String>, wrong: bool) {
        self.said = Some((words.into(), wrong));
    }

    fn rows(&self) -> Vec<Row> {
        let t = &self.thing;
        let mut rows: Vec<Row> = (0..t.words.len()).map(Row::Words).collect();
        if t.can_put_together {
            rows.push(Row::PutTogether);
        }
        let here = |item: &Option<Item>| item.as_ref().is_some_and(Item::there);
        if here(&t.file) || here(&t.audio) || t.link.is_some() {
            rows.push(Row::Transcribe);
        }
        match &t.audio {
            Some(_) => rows.push(Row::Audio),
            None if t.file.as_ref().is_some_and(|f| f.media.kind == Kind::Audio) => {}
            None if here(&t.file) || t.link.is_some() => rows.push(Row::TakeAudio),
            None => {}
        }
        if t.file.as_ref().is_some_and(|f| f.media.kept) {
            rows.push(Row::File);
        }
        rows.extend((0..t.made_from.len()).map(Row::From));
        rows.extend((0..t.part_of.len()).map(Row::PartOf));
        rows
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
            match event {
                Event::Key(k) if k.kind == KeyEventKind::Press => {
                    if let Some(asked) = self.key(&k, alone) {
                        return Ok(asked);
                    }
                }
                Event::Paste(words) => {
                    if let Some(field) = &mut self.typing {
                        field.insert(words.trim());
                    }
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
        if self.typing.is_some() {
            return self.type_in(k).map(Asked::Rename);
        }
        if matches!(k.code, KeyCode::Char(_)) && (!alone || typing::held(k)) {
            return None;
        }
        if self.help {
            self.help = false;
            let again = k.code == KeyCode::Char('?') && self.has_map;
            return again.then_some(Asked::Map);
        }
        self.said = None;
        let rows = self.rows();
        let row = rows.get(self.at).copied();
        let last = rows.len().saturating_sub(1);
        match k.code {
            KeyCode::Esc | KeyCode::Char('i' | 'I') => return Some(Asked::Back),
            KeyCode::Up => self.at = self.at.saturating_sub(1),
            KeyCode::Down => self.at = (self.at + 1).min(last),
            KeyCode::Home => self.at = 0,
            KeyCode::Char('?') => self.help = true,
            // A person's own file is called what they call it.
            KeyCode::Char('r' | 'R') if self.thing.joined() => {
                let mut field = Field::new();
                field.insert(&self.thing.title);
                self.typing = Some(field);
            }
            KeyCode::End => self.at = last,
            KeyCode::Char('m' | 'M') if rows.contains(&Row::Transcribe) => {
                return Some(Asked::Model);
            }
            KeyCode::Enter => {
                return Some(match row? {
                    Row::Words(i) => Asked::Words(self.thing.words[i].id),
                    Row::PutTogether => Asked::PutTogether,
                    Row::Transcribe => Asked::Transcribe,
                    Row::TakeAudio => Asked::TakeAudio,
                    Row::From(i) => Asked::Other(self.thing.made_from[i].key.clone()),
                    Row::PartOf(i) => Asked::Other(self.thing.part_of[i].key.clone()),
                    // Where it is is said while it's chosen.
                    Row::Audio | Row::File => return None,
                });
            }
            // Held down, it's not for one after another.
            KeyCode::Delete | KeyCode::Backspace | KeyCode::Char('x' | 'X') if repeats => {
                self.say(typing::LET_GO, false);
            }
            KeyCode::Delete | KeyCode::Backspace | KeyCode::Char('x' | 'X') => {
                return match row? {
                    Row::Words(i) => Some(Asked::DeleteWords(self.thing.words[i].id)),
                    Row::Audio => Some(Asked::DeleteFile(self.thing.audio.as_ref()?.id)),
                    Row::File => Some(Asked::DeleteFile(self.thing.file.as_ref()?.id)),
                    _ => None,
                };
            }
            _ => {}
        }
        None
    }

    /// A key while its name is typed: what it's to be called, once it's said.
    fn type_in(&mut self, k: &KeyEvent) -> Option<String> {
        let field = self.typing.as_mut()?;
        match (k.code, typing::typed(k)) {
            (KeyCode::Esc, _) => self.typing = None,
            (KeyCode::Enter, _) => {
                let name: String = field.text().trim().chars().take(LONGEST).collect();
                self.typing = None;
                return (!name.is_empty()).then_some(name);
            }
            (_, Some(c)) => {
                field.insert(&c.to_string());
            }
            _ => {
                field.key(k);
            }
        }
        None
    }

    fn keys(&self) -> Vec<Hint<'static>> {
        if self.typing.is_some() {
            return vec![(ENTER, "Rename")];
        }
        let row = self.rows().get(self.at).copied();
        let mut keys = Vec::new();
        keys.extend(match row {
            Some(Row::Words(_) | Row::From(_) | Row::PartOf(_)) => Some((ENTER, "Open")),
            Some(Row::Transcribe) => Some((ENTER, "Transcribe")),
            Some(Row::PutTogether) => Some((ENTER, "Do it")),
            Some(Row::TakeAudio) => Some((ENTER, "Do it")),
            Some(Row::Audio | Row::File) | None => None,
        });
        if matches!(row, Some(Row::Words(_) | Row::Audio | Row::File)) {
            keys.push(DEL);
        }
        keys.push(MORE);
        keys
    }

    /// What every key here does, in plain words.
    fn what_keys_do(&self) -> Vec<look::Keys<'static>> {
        let mut page = vec![
            (ENTER, "Open what's chosen, or make it"),
            ("Del", "Put a transcript or a file that's kept in the bin"),
        ];
        if self.rows().contains(&Row::Transcribe) {
            page.push(match self.model {
                Model::Parakeet => ("M", "Change what transcribes: it's Parakeet now"),
                Model::ElevenLabs => ("M", "Change what transcribes: it's ElevenLabs now"),
            });
        }
        if self.thing.joined() {
            page.push(("R", "Rename it, with its files and its folder"));
        }
        let mut anywhere = vec![("Esc", "Back")];
        if self.has_map {
            anywhere.insert(0, ("?", "Again: a map of it all, to go anywhere"));
        }
        vec![("On this page", page), ("Anywhere", anywhere)]
    }

    fn draw(&self, f: &mut Frame) {
        let whole = capped(f.area());
        if self.help {
            return look::more(f, whole, &self.what_keys_do());
        }
        let area = look::above_keys(whole);
        let width = area.width.saturating_sub(4) as usize;
        let room = area.height.saturating_sub(2) as usize;
        let (mut lines, chosen) = self.lines(width);
        let under = self.under(width);
        // What's less often wanted goes under it all, as much as there's room
        // for. On a short screen, it's from as far down as shows the row
        // that's chosen.
        let about = self.about(width);
        let left = room.saturating_sub(lines.len() + under.len());
        if left > 3 {
            lines.extend(about.into_iter().take(left));
        }
        lines.extend(under);
        if lines.len() > room {
            let skip = (chosen + 2).saturating_sub(room);
            lines.drain(..skip.min(lines.len()));
            lines.truncate(room);
        }
        let label = look::cut(&self.thing.title, width.saturating_sub(6).min(60));
        let frame = look::boxed(&label, None);
        let frame = look::edges(f, area, frame, &self.keys(), ("Esc", "Back"));
        f.render_widget(Paragraph::new(lines).block(frame), area);
    }

    /// What's said under it all, if anything is.
    fn under(&self, width: usize) -> Vec<Line<'static>> {
        let (words, style) = match (&self.said, self.rows().get(self.at)) {
            (Some((said, true)), _) => (said.clone(), Style::new().fg(RED)),
            (Some((said, false)), _) => (said.clone(), Style::new().fg(green())),
            (None, Some(row @ (Row::Audio | Row::File))) => {
                let item = match row {
                    Row::Audio => self.thing.audio.as_ref(),
                    _ => self.thing.file.as_ref(),
                };
                let place = item.map_or(String::new(), |i| save::display(&i.media.path));
                (format!("It's at {place}"), look::text())
            }
            _ => return Vec::new(),
        };
        let mut lines = vec![Line::default(), look::rule(width)];
        let words = textwrap::wrap(&words, width.saturating_sub(4).max(1));
        lines.extend(words.iter().map(|l| Line::styled(format!("  {l}"), style)));
        lines
    }

    /// What it is, as its name's on the frame.
    fn heading(&self, width: usize) -> Line<'static> {
        let t = &self.thing;
        let file = t.file.as_ref();
        let what = match &t.site {
            Site::Own if t.joined() => format!("Made from {} files", t.made_from.len()),
            Site::Own => {
                let film = |f: &Item| f.media.kind == Kind::Video;
                match file
                    .map(film)
                    .or_else(|| crate::media::is_video(t.was.as_ref()?.as_ref()))
                {
                    Some(true) => "Your video".to_string(),
                    Some(false) => "Your recording".into(),
                    None => "Your file".into(),
                }
            }
            site => match &t.whose {
                Some(whose) => format!("{} · {whose}", site.name()),
                None => site.name().to_string(),
            },
        };
        let gone = file.is_some_and(|f| !f.there());
        let facts: Vec<String> = [
            Some(what),
            t.length.map(text::clock),
            file.map(|f| size(f.media.bytes)),
            gone.then(|| "not where it was".into()),
        ]
        .into_iter()
        .flatten()
        .collect();
        let facts = look::cut(&facts.join(" · "), width.saturating_sub(4).max(1));
        Line::from(vec![
            Span::raw("  "),
            t.mark(),
            Span::raw(" "),
            Span::styled(facts, Style::new().fg(MUTED)),
        ])
    }

    /// The page, and which line the row that's chosen is on.
    fn lines(&self, width: usize) -> (Vec<Line<'static>>, usize) {
        let t = &self.thing;
        let rows = self.rows();
        let on = rows.get(self.at).copied();
        let mut lines = vec![Line::default(), self.heading(width)];
        let mut chosen = 0;
        if let Some(field) = &self.typing {
            let look = Look {
                label: "",
                placeholder: "",
                key: None,
                glow: Default::default(),
                focus: Some(field.blink()),
                ..Look::default()
            };
            lines.push(Line::default());
            lines.push(look::heading("  Name"));
            lines.extend(field.lines(width, &look));
            return (lines, 0);
        }
        let end_w = if width >= 30 { 13 } else { 0 };
        let name_w = width.saturating_sub(5 + end_w).max(4);
        let mut put = |lines: &mut Vec<Line<'static>>, row: Row| {
            let on = on == Some(row);
            if on {
                chosen = lines.len();
            }
            let style = match on {
                true => Style::new().fg(green()).add_modifier(Modifier::BOLD),
                false => look::text(),
            };
            let muted = if on { style } else { Style::new().fg(MUTED) };
            let kept = |item: &Option<Item>, strand: Strand| {
                let m = &item.as_ref().expect("there's a row for it").media;
                (strand.mark(), saver::name_of(&m.path), size(m.bytes))
            };
            let (mark, name, end) = match row {
                Row::Words(i) => {
                    let w = &t.words[i];
                    let count = match w.count {
                        1 => "1 word".to_string(),
                        n => format!("{} words", text::thousands(n)),
                    };
                    // Which it is, if that alone doesn't say.
                    let same = t.words.iter().filter(|o| o.by == w.by).count() > 1;
                    let by = match same {
                        true => format!("{}, {}", w.by, w.day.short(self.today)),
                        false => w.by.clone(),
                    };
                    (Strand::Words.mark(), by, count)
                }
                Row::Audio => kept(&t.audio, Strand::Audio),
                Row::File => kept(&t.file, self.file_strand()),
                Row::From(i) | Row::PartOf(i) => {
                    let (o, ending) = match row {
                        Row::From(_) => (&t.made_from[i], ""),
                        _ => (&t.part_of[i], ", joined"),
                    };
                    let length = o.length.map_or("—".into(), text::clock);
                    (o.strand.mark(), o.title.clone() + ending, length)
                }
                Row::PutTogether | Row::Transcribe | Row::TakeAudio => {
                    let model = self.model.name();
                    let words = match row {
                        Row::PutTogether => "Put its files' words together".to_string(),
                        Row::TakeAudio if t.file.is_some() => "Take the sound out".into(),
                        Row::TakeAudio => "Get its audio".into(),
                        _ if t.words.is_empty() => format!("Transcribe it ({model})"),
                        _ => format!("Transcribe it again ({model})"),
                    };
                    let words = look::cut(&words, width.saturating_sub(4));
                    let pad = width.saturating_sub(4 + Span::raw(words.as_str()).width());
                    let spans = vec![
                        marker(on),
                        Span::styled(format!(" + {words}{}", " ".repeat(pad)), muted),
                    ];
                    lines.push(look::banded(spans, on));
                    return;
                }
            };
            let name = look::cut(&name, name_w);
            let pad = name_w.saturating_sub(Span::raw(name.as_str()).width());
            let end = match end_w {
                0 => String::new(),
                w => format!("{end:>w$}"),
            };
            let spans = vec![
                marker(on),
                Span::raw(" "),
                mark,
                Span::raw(" "),
                Span::styled(name + &" ".repeat(pad), style),
                Span::styled(end, muted),
                Span::raw(" "),
            ];
            lines.push(look::banded(spans, on));
        };
        for name in ["Words", "Audio", "Video", "Made from", "Joined into"] {
            let some = rows.iter().filter(|r| {
                let of = match r {
                    Row::Words(_) | Row::PutTogether | Row::Transcribe => "Words",
                    Row::Audio | Row::TakeAudio => "Audio",
                    Row::File if self.file_strand() == Strand::Audio => "Audio",
                    Row::File => "Video",
                    Row::From(_) => "Made from",
                    Row::PartOf(_) => "Joined into",
                };
                of == name
            });
            let mut some = some.peekable();
            if some.peek().is_none() {
                continue;
            }
            lines.push(Line::default());
            lines.push(look::heading(format!("  {name}")));
            for row in some {
                put(&mut lines, *row);
            }
        }
        (lines, chosen)
    }

    fn file_strand(&self) -> Strand {
        let file = self.thing.file.as_ref();
        file.map_or(Strand::Video, |f| f.media.kind.into())
    }

    /// The rest of what's known, a line each, and what's said of it.
    fn about(&self, width: usize) -> Vec<Line<'static>> {
        let t = &self.thing;
        let mut facts: Vec<(&str, String)> = Vec::new();
        if let Some(link) = &t.link {
            let short = link.trim_start_matches("https://");
            facts.push(("Link", short.trim_start_matches("www.").to_string()));
        }
        let item = t.file.as_ref().or(t.audio.as_ref());
        if let Some(item) = item {
            let m = &item.media;
            let mut more = |name, value: &Option<String>| {
                facts.extend(value.clone().map(|value| (name, value)));
            };
            more("Published", &m.published);
            more("Filmed", &m.filmed);
            more("Picture", &m.picture);
            more("Sound", &m.sound);
            if t.site == Site::Own && m.kept && !t.joined() {
                more("Taken from", &m.imported_from);
            }
            facts.push(("Added", item.added.day.full()));
            if !m.kept {
                facts.push(("Left at", save::display(&m.path)));
            }
        }
        if facts.is_empty() {
            return Vec::new();
        }
        let mut lines = vec![Line::default(), look::heading("  About it")];
        lines.extend(facts.into_iter().map(|f| fact(f, width)));
        let said = item.and_then(|i| i.media.description.as_deref());
        if let Some(said) = said.filter(|s| !s.trim().is_empty()) {
            lines.extend([Line::default(), look::heading("  What it says")]);
            for l in said.lines() {
                for l in textwrap::wrap(l, width.saturating_sub(2).max(1)) {
                    let muted = Style::new().fg(MUTED);
                    lines.push(Line::styled(format!("  {l}"), muted));
                }
            }
        }
        lines
    }
}

/// A fact, and what it's called.
pub fn fact((name, value): (&str, String), width: usize) -> Line<'static> {
    let room = width.saturating_sub(15);
    let value = match name {
        "Kept at" | "Left at" | "Not found" | "Taken from" => look::cut_start(&value, room),
        _ => look::cut(&value, room),
    };
    Line::from(vec![
        Span::styled(format!("  {name:<12} "), Style::new().fg(MUTED)),
        Span::styled(value, look::text()),
    ])
}

/// The longest name, in letters.
const LONGEST: usize = 120;

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::library::Media;
    use crate::platform::Platform;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn item(kind: Kind, path: &std::path::Path, kept: bool) -> Item {
        Item {
            id: 5,
            added: crate::dates::When::read("2026-12-30 09:00").unwrap(),
            deleted: None,
            media: Media {
                path: path.to_path_buf(),
                kept,
                picture: (kind == Kind::Video).then(|| "1080p H.264".into()),
                sound: Some("AAC stereo, 48 kHz".into()),
                filmed: Some("12 Aug 2026".into()),
                ..Media::known(kind, "Beach day 2", 1360.0)
            },
        }
    }

    fn words(id: i64, by: &str) -> Words {
        Words {
            id,
            by: by.into(),
            count: 3310,
            day: Day::today(),
        }
    }

    fn other(title: &str, strand: Strand) -> Other {
        Other {
            key: VideoKey::file(title),
            title: title.into(),
            strand,
            length: Some(2892.0),
        }
    }

    /// A film of theirs that's there, with a transcript.
    fn film() -> (tempfile::TempDir, Page) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Beach day 2.mov");
        std::fs::write(&path, "x").unwrap();
        let thing = Thing {
            key: VideoKey::file("b2"),
            title: "Beach day 2".into(),
            site: Site::Own,
            link: None,
            whose: None,
            was: None,
            length: Some(1360.0),
            file: Some(item(Kind::Video, &path, false)),
            audio: None,
            words: vec![words(9, "ElevenLabs (Scribe v3)"), words(4, "Parakeet")],
            made_from: Vec::new(),
            part_of: vec![other("Beach day", Strand::Audio)],
            can_put_together: false,
        };
        (dir, Page::new(thing, Model::Parakeet))
    }

    fn press(page: &mut Page, code: KeyCode) -> Option<Asked> {
        page.key(&code.into(), true)
    }

    fn screen(page: &Page, w: u16, h: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        terminal.draw(|f| page.draw(f)).unwrap();
        let buf = terminal.backend().buffer();
        let row = |y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>();
        (0..h).map(row).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn all_that_is_made_from_a_file_is_on_its_page() {
        let (_dir, mut page) = film();
        let shown = screen(&page, 59, 40);
        for there in [
            "─ Beach day 2 ",
            "▷ Your video · 22:40 · 1 MB",
            "Left at",
            "1080p H.264",
            "¶ ElevenLabs (Scribe v3)",
            "3,310 words",
            "+ Transcribe it again (Parakeet)",
            "+ Take the sound out",
            "Joined into",
            "♫ Beach day, joined",
            "48:12",
            "Filmed       12 Aug 2026",
        ] {
            assert!(shown.contains(there), "{there}\n{shown}");
        }
        assert_eq!(press(&mut page, KeyCode::Enter), Some(Asked::Words(9)));
        assert_eq!(
            press(&mut page, KeyCode::Delete),
            Some(Asked::DeleteWords(9))
        );
        assert_eq!(press(&mut page, KeyCode::Char('m')), Some(Asked::Model));
        for (asked, deletes) in [
            (Asked::Words(4), true),
            (Asked::Transcribe, false),
            (Asked::TakeAudio, false),
            (Asked::Other(VideoKey::file("Beach day")), false),
        ] {
            press(&mut page, KeyCode::Down);
            assert_eq!(press(&mut page, KeyCode::Enter), Some(asked));
            assert_eq!(press(&mut page, KeyCode::Delete).is_some(), deletes);
        }
        // The map's only for where there's nothing it would leave behind.
        press(&mut page, KeyCode::Char('?'));
        assert!(!screen(&page, 59, 40).contains("a map of it all"));
        assert_eq!(press(&mut page, KeyCode::Char('?')), None);
        page.has_map = true;
        press(&mut page, KeyCode::Char('?'));
        assert_eq!(press(&mut page, KeyCode::Char('?')), Some(Asked::Map));
        assert_eq!(press(&mut page, KeyCode::Esc), Some(Asked::Back));
    }

    /// Held down, it's not for one after another, however long its first repeat
    /// takes to come.
    #[test]
    fn a_held_delete_key_is_for_one_of_them() {
        let (_dir, mut page) = film();
        assert!(press(&mut page, KeyCode::Delete).is_some());
        for later in [500, 90, 30] {
            typing::pressed_sooner(Duration::from_millis(later));
            assert_eq!(press(&mut page, KeyCode::Delete), None);
            assert!(screen(&page, 59, 40).contains(typing::LET_GO));
        }
        typing::pressed_sooner(typing::Last::ONE_PRESS);
        assert!(press(&mut page, KeyCode::Delete).is_some());
    }

    /// Two by the same one say when, to tell them apart.
    #[test]
    fn two_by_the_same_model_say_when_each_was() {
        let (_dir, mut page) = film();
        assert!(!screen(&page, 59, 40).contains("Parakeet, "));
        let mut older = words(2, "Parakeet");
        older.day = Day {
            year: 2026,
            month: 3,
            day: 9,
        };
        page.thing.words.push(older);
        let shown = screen(&page, 59, 40);
        assert!(
            shown.contains("Parakeet, today") && shown.contains("Parakeet, 9 Mar"),
            "{shown}"
        );
    }

    /// A video that Transclip's kept is there to be deleted, as its audio is.
    #[test]
    fn a_video_that_is_kept_has_a_row_and_a_persons_own_does_not() {
        let (dir, mut page) = film();
        assert!(!page.rows().contains(&Row::File));
        let path = dir.path().join("Beach day 2.mov");
        page.thing.file = Some(item(Kind::Video, &path, true));
        assert!(page.rows().contains(&Row::File));
        let shown = screen(&page, 59, 40);
        assert!(
            shown.contains("  Video  ") && shown.contains("▷ Beach day 2.mov"),
            "{shown}"
        );
        page.at = page.rows().iter().position(|r| *r == Row::File).unwrap();
        assert!(screen(&page, 59, 40).contains("It's at "));
        assert_eq!(
            press(&mut page, KeyCode::Delete),
            Some(Asked::DeleteFile(5))
        );
    }

    #[test]
    fn its_audio_says_where_it_is_and_goes_in_the_bin() {
        let (dir, mut page) = film();
        let path = dir.path().join("Beach day 2.m4a");
        page.thing.audio = Some(item(Kind::Audio, &path, true));
        page.on_its_audio();
        let shown = screen(&page, 59, 40);
        assert!(
            shown.contains("♫ Beach day 2.m4a") && shown.contains("It's at "),
            "{shown}"
        );
        assert!(!shown.contains("Take the sound out"));
        // There's nothing to do with it here but delete it.
        assert_eq!(press(&mut page, KeyCode::Enter), None);
        assert_eq!(
            press(&mut page, KeyCode::Delete),
            Some(Asked::DeleteFile(5))
        );
    }

    #[test]
    fn what_can_be_done_goes_by_what_there_is() {
        // A file that's gone can't be listened to, but its words are there.
        let (dir, mut page) = film();
        std::fs::remove_file(dir.path().join("Beach day 2.mov")).unwrap();
        let shown = screen(&page, 59, 40);
        assert!(shown.contains("not where it was"), "{shown}");
        assert!(!shown.contains("Transcribe it") && !shown.contains("Take the sound out"));
        assert_eq!(press(&mut page, KeyCode::Char('m')), None);
        // A link can always be done again.
        page.thing.file = None;
        page.thing.site = Site::Known(Platform::YouTube);
        page.thing.link = Some("https://www.youtube.com/watch?v=abc123XYZ_0".into());
        page.thing.whose = Some("Channel name".into());
        let shown = screen(&page, 59, 40);
        for there in [
            "YouTube · Channel name",
            "+ Transcribe it again",
            "+ Get its audio",
            "youtube.com/watch?v=abc123XYZ_0",
        ] {
            assert!(shown.contains(there), "{there}\n{shown}");
        }
        // Nothing at all.
        page.thing.words.clear();
        assert!(page.thing.is_empty());
    }

    #[test]
    fn a_joined_one_goes_to_what_it_is_made_from() {
        let (dir, mut page) = film();
        page.thing.title = "Beach day".into();
        page.thing.words.clear();
        page.thing.part_of.clear();
        page.thing.made_from = vec![
            other("Beach day 1", Strand::Video),
            other("Walk home", Strand::Audio),
        ];
        page.thing.can_put_together = true;
        let shown = screen(&page, 59, 40);
        for there in [
            "─ Beach day ",
            "Made from 2 files",
            "+ Put its files' words together",
            "+ Transcribe it (Parakeet)",
            "▷ Beach day 1",
            "♫ Walk home",
        ] {
            assert!(shown.contains(there), "{there}\n{shown}");
        }
        assert_eq!(press(&mut page, KeyCode::Enter), Some(Asked::PutTogether));
        press(&mut page, KeyCode::End);
        let to = Some(Asked::Other(VideoKey::file("Walk home")));
        assert_eq!(press(&mut page, KeyCode::Enter), to);
        // Only its words, put together: there's no file to listen to.
        page.thing.file = None;
        page.thing.words = vec![words(3, "From its 2 files")];
        page.thing.can_put_together = false;
        let shown = screen(&page, 59, 40);
        assert!(shown.contains("¶ Made from 2 files"), "{shown}");
        assert!(!shown.contains("Transcribe it"));
        drop(dir);
    }

    #[test]
    fn it_fits_any_screen_with_the_row_chosen_in_sight() {
        for in_word in [false, true] {
            look::set_words(look::Words {
                in_word,
                ..look::words()
            });
            let (_dir, mut page) = film();
            for (w, h) in [
                (59, 40),
                (59, 12),
                (40, 20),
                (30, 9),
                (12, 5),
                (4, 2),
                (150, 60),
            ] {
                page.at = 0;
                for name in ["Eleven", "Para", "Trans", "Take", "Beach"] {
                    let shown = screen(&page, w, h);
                    assert!(w < 30 || shown.contains(name), "{name} {w}x{h}\n{shown}");
                    press(&mut page, KeyCode::Down);
                }
            }
        }
    }
}
