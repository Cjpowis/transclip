//! Choosing videos and audio files of a person's own: where to look, and then
//! a folder, where Return takes one and Space chooses several, from there and
//! from others. Only folders, videos and audio are shown.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use anyhow::Result;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::{DefaultTerminal, Frame};

use crate::look::{self, ENTER, Hint, MORE, MUTED, RED, Strand, capped, green, marker};
use crate::saver::name_of;
use crate::saving::size;
use crate::{HERE, cleanup, field, media, text, typing, viewer};

#[derive(Debug, PartialEq, Eq)]
pub enum Asked {
    Back,
    Quit,
    /// These, in the order they were chosen in.
    Chosen(Vec<PathBuf>),
}

/// Something in a folder.
struct Entry {
    path: PathBuf,
    name: String,
    /// None for a folder.
    video: Option<bool>,
    bytes: u64,
}

/// A folder that's open.
struct Folder {
    path: PathBuf,
    entries: Vec<Entry>,
    at: usize,
    /// What's typed to look for, and whether it's still being typed: until the
    /// arrows are used, when Space and the rest are keys again.
    find: Option<String>,
    typing: bool,
}

/// One that's been chosen with Space, and how big it is.
struct Ticked {
    path: PathBuf,
    bytes: u64,
}

pub struct Picker {
    places: Vec<(PathBuf, String, bool)>,
    at: usize,
    /// Each folder on the way to the one that's shown. None: it's where to
    /// look that's shown.
    folders: Vec<Folder>,
    /// In the order they were chosen in, whichever folders they're in.
    ticked: Vec<Ticked>,
    said: Option<String>,
    help: bool,
}

/// The most that can be chosen at once.
pub const MOST_AT_ONCE: usize = 99;

/// More than this in one folder and only the first are shown.
const MOST: usize = 5000;

impl Picker {
    /// `from`: the folder files were last chosen from, if there's been one.
    pub fn new(from: Option<&Path>) -> Picker {
        let mut picker = Picker {
            places: places(),
            at: 0,
            folders: Vec::new(),
            ticked: Vec::new(),
            said: None,
            help: false,
        };
        if let Some(from) = from.filter(|f| f.is_dir()) {
            picker.open(from.to_path_buf());
            // If it can't be opened any more, that's no news.
            picker.said = None;
        }
        picker
    }

    /// Start with these chosen, as when there are to be more of them.
    pub fn with(&mut self, files: &[PathBuf]) {
        self.ticked = files
            .iter()
            .map(|path| Ticked {
                bytes: std::fs::metadata(path).map_or(0, |m| m.len()),
                path: path.clone(),
            })
            .collect();
    }

    /// The folder that's open.
    pub fn folder(&self) -> Option<&Path> {
        self.folders.last().map(|f| f.path.as_path())
    }

    /// Something to say, on coming back to it.
    pub fn say(&mut self, words: String) {
        self.said = Some(words);
    }

    pub fn ask(&mut self, terminal: &mut DefaultTerminal) -> Result<Asked> {
        let mut waiting: VecDeque<(Event, bool)> = VecDeque::new();
        loop {
            cleanup::draw(terminal, |f| self.draw(f))?;
            let Some((event, alone)) = waiting.pop_front() else {
                if event::poll(field::stays_for(None))? {
                    let first = typing::read()?;
                    waiting.extend(typing::arrived_alone(first, &mut typing::right_behind));
                }
                continue;
            };
            if let Some(asked) = self.take(event, alone) {
                return Ok(asked);
            }
        }
    }

    fn take(&mut self, event: Event, alone: bool) -> Option<Asked> {
        match event {
            // Files dropped on the window, or where they are pasted.
            Event::Paste(pasted) => {
                self.said = None;
                match &pasted_paths(&pasted)[..] {
                    [path] if path.is_dir() => self.open(path.clone()),
                    [] => self.said = Some("There's no file there.".into()),
                    // With those chosen already, if there are any.
                    files if self.ticked.is_empty() => {
                        return Some(Asked::Chosen(files.to_vec()));
                    }
                    files => files.iter().for_each(|f| self.tick(f, true)),
                }
                None
            }
            Event::Key(k) if k.kind == KeyEventKind::Press => {
                if viewer::is_ctrl_c(&k) {
                    return Some(Asked::Quit);
                }
                self.said = None;
                if self.help {
                    self.help = false;
                    return None;
                }
                match self.folders.is_empty() {
                    true => self.places_key(&k),
                    false => self.folder_key(&k, alone),
                }
            }
            _ => None,
        }
    }

    fn places_key(&mut self, k: &KeyEvent) -> Option<Asked> {
        match k.code {
            KeyCode::Esc if !self.ticked.is_empty() => self.ticked.clear(),
            KeyCode::Esc | KeyCode::Backspace => return Some(Asked::Back),
            KeyCode::Char('?') => self.help = true,
            KeyCode::Up => self.at = self.at.saturating_sub(1),
            KeyCode::Down => self.at = (self.at + 1).min(self.places.len().saturating_sub(1)),
            KeyCode::Enter | KeyCode::Right => {
                if let Some((path, ..)) = self.places.get(self.at) {
                    self.open(path.clone());
                }
            }
            _ => {}
        }
        None
    }

    /// Open a folder, or say why it can't be.
    pub fn open(&mut self, path: PathBuf) {
        match read(&path) {
            Ok(entries) => {
                self.folders.push(Folder {
                    path,
                    entries,
                    at: 0,
                    find: None,
                    typing: false,
                });
            }
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                self.said = Some(if cfg!(target_os = "macos") {
                    "macOS won't let Transclip look there. Allow it in Privacy & Security.".into()
                } else {
                    "You're not allowed to look there.".into()
                });
            }
            Err(e) => self.said = Some(format!("That can't be opened: {e}")),
        }
    }

    /// Choose one, or not: `on` says which, or else it's the other way.
    fn tick(&mut self, path: &Path, on: bool) {
        let at = self.ticked.iter().position(|t| t.path == path);
        match (at, on) {
            (None, true) if self.ticked.len() >= MOST_AT_ONCE => {
                self.said = Some(format!("That's {MOST_AT_ONCE}, the most at once."));
            }
            (None, true) => self.ticked.push(Ticked {
                path: path.to_path_buf(),
                bytes: std::fs::metadata(path).map_or(0, |m| m.len()),
            }),
            (Some(at), false) => {
                self.ticked.remove(at);
            }
            _ => {}
        }
    }

    fn is_ticked(&self, path: &Path) -> bool {
        self.ticked.iter().any(|t| t.path == path)
    }

    /// `alone`: whether it came on its own, as a key that's pressed does.
    fn folder_key(&mut self, k: &KeyEvent, alone: bool) -> Option<Asked> {
        let folder = self.folders.last_mut()?;
        let shown = folder.shown();
        let last = shown.len().saturating_sub(1);
        // Return counts as typed, but it's a key here.
        let letter = typing::typed(k).filter(|c| !c.is_control());
        match (k.code, letter) {
            (KeyCode::Esc, _) if folder.find.is_some() => {
                (folder.find, folder.typing, folder.at) = (None, false, 0);
            }
            (KeyCode::Backspace, _) if folder.typing => {
                let empty = folder.find.as_mut().is_none_or(|f| {
                    f.pop();
                    f.is_empty()
                });
                if empty {
                    (folder.find, folder.typing) = (None, false);
                }
                folder.at = 0;
            }
            (KeyCode::Esc, _) if !self.ticked.is_empty() => self.ticked.clear(),
            (KeyCode::Esc | KeyCode::Left | KeyCode::Backspace, _) => {
                self.folders.pop();
            }
            (KeyCode::Up, _) => {
                (folder.at, folder.typing) = (folder.at.saturating_sub(1), false);
            }
            (KeyCode::Down, _) => {
                // The first of what's found, on coming to it from the typing.
                let by = usize::from(!folder.typing);
                (folder.at, folder.typing) = ((folder.at + by).min(last), false);
            }
            (KeyCode::PageUp, _) => folder.at = folder.at.saturating_sub(10),
            (KeyCode::PageDown, _) => folder.at = (folder.at + 10).min(last),
            (KeyCode::Home, _) => folder.at = 0,
            (KeyCode::End, _) => folder.at = last,
            (KeyCode::Enter | KeyCode::Right, _) => {
                let entry = shown.get(folder.at).map(|i| &folder.entries[*i])?;
                let (path, is_folder) = (entry.path.clone(), entry.video.is_none());
                if is_folder {
                    self.open(path);
                } else if k.code == KeyCode::Enter {
                    let all = self.ticked.iter().map(|t| t.path.clone());
                    let all: Vec<PathBuf> = all.collect();
                    let one = vec![path];
                    return Some(Asked::Chosen(if all.is_empty() { one } else { all }));
                }
            }
            (_, Some('/')) if !folder.typing => {
                folder.find.get_or_insert_default();
                (folder.typing, folder.at) = (true, 0);
            }
            (_, Some(c)) if folder.typing => {
                let find = folder.find.get_or_insert_default();
                if find.chars().count() < 60 {
                    find.push(c);
                }
                folder.at = 0;
            }
            // The rest are keys, not part of what's pasted.
            _ if !alone || typing::held(k) => {}
            (_, Some(' ')) => {
                let entry = shown.get(folder.at).map(|i| &folder.entries[*i])?;
                match entry.video {
                    Some(_) => {
                        let path = entry.path.clone();
                        self.tick(&path, !self.is_ticked(&path));
                    }
                    None => self.said = Some("Open the folder to choose what's in it.".into()),
                }
            }
            (_, Some('?')) => self.help = true,
            // All of those shown, or none of them if they all are.
            (_, Some('a' | 'A')) => {
                let files = shown.iter().map(|i| &folder.entries[*i]);
                let files = files.filter(|e| e.video.is_some());
                let files: Vec<PathBuf> = files.map(|e| e.path.clone()).collect();
                let on = !files.iter().all(|f| self.is_ticked(f));
                files.iter().for_each(|f| self.tick(f, on));
            }
            _ => {}
        }
        None
    }

    /// What every key here does, in plain words.
    fn what_keys_do(&self) -> Vec<look::Keys<'static>> {
        let anywhere = ("Anywhere", vec![("Esc", "Take the ticks off, or go back")]);
        let page = match self.folders.is_empty() {
            true => vec![(ENTER, "Open that folder or drive")],
            false => vec![
                ("Space", "Tick it, or take the tick away"),
                ("A", "Tick all of them, or none"),
                (ENTER, "Use those that are ticked, or else this one"),
                ("→", "Open a folder"),
                ("←", "Back to the folder it's in, or to other drives"),
                ("/", "Search this folder"),
            ],
        };
        vec![("On this page", page), anywhere]
    }

    fn draw(&self, f: &mut Frame) {
        let whole = capped(f.area());
        if self.help {
            return look::more(f, whole, &self.what_keys_do());
        }
        let area = look::above_keys(whole);
        let width = area.width.saturating_sub(4) as usize;
        let room = area.height.saturating_sub(2) as usize;
        let many = self.ticked.len();
        let use_them = match many {
            0 => "Use this one".to_string(),
            1 => "Use the ticked one".into(),
            n => format!("Use these {n}"),
        };
        const LABEL: &str = "Choose files";
        let (note, lines, keys): (_, Vec<Line<'static>>, Vec<Hint>) = match self.folders.last() {
            None => (
                None,
                self.places_lines(width, room),
                vec![(ENTER, "Open"), MORE],
            ),
            Some(folder) => {
                let keys = match folder.chosen().map(|e| e.video.is_some()) {
                    _ if folder.typing => vec![("↓", "To the list"), (ENTER, "Open")],
                    Some(true) => vec![("Space", "Tick"), (ENTER, use_them.as_str()), MORE],
                    _ => vec![(ENTER, "Open"), MORE],
                };
                let note = trail(&folder.path, width.saturating_sub(LABEL.len() + 7));
                (Some(note), self.folder_lines(folder, width, room), keys)
            }
        };
        let esc = match (self.folders.last().is_some_and(|f| f.find.is_some()), many) {
            (true, _) => "Clear",
            (_, 0) => "Back",
            _ => "Unselect",
        };
        let frame = look::boxed(LABEL, note);
        let frame = look::edges(f, area, frame, &keys, ("Esc", esc));
        f.render_widget(Paragraph::new(lines).block(frame), area);
    }

    /// "3 videos and 1 recording, 1.0 GB."
    fn many_ticked(&self) -> Option<String> {
        let bytes = self.ticked.iter().map(|t| t.bytes).sum();
        let is_film = |t: &&Ticked| media::is_video(&t.path) == Some(true);
        let films = self.ticked.iter().filter(is_film).count();
        let count = |n: usize, one: &str| match n {
            0 => None,
            1 => Some(format!("1 {one}")),
            n => Some(format!("{n} {one}s")),
        };
        let both = [
            count(films, "video"),
            count(self.ticked.len() - films, "recording"),
        ];
        let both: Vec<String> = both.into_iter().flatten().collect();
        (!both.is_empty()).then(|| format!("{} chosen, {}.", both.join(" and "), size(bytes)))
    }

    /// What's said at the end of the page: what went wrong, or what's ticked.
    fn under(&self, width: usize, or: &str) -> Vec<Line<'static>> {
        let (words, style) = match (&self.said, self.many_ticked()) {
            (Some(said), _) => (said.clone(), Style::new().fg(RED)),
            (None, Some(ticked)) => (ticked, look::text()),
            (None, None) if or.is_empty() => return Vec::new(),
            (None, None) => (or.to_string(), Style::new().fg(MUTED)),
        };
        let mut lines = vec![Line::default(), look::rule(width)];
        let said = textwrap::wrap(&words, width.saturating_sub(4).max(1));
        lines.extend(said.iter().map(|l| Line::styled(format!("  {l}"), style)));
        lines
    }

    fn places_lines(&self, width: usize, room: usize) -> Vec<Line<'static>> {
        let mut lines = vec![Line::default()];
        let mut chosen = 0;
        let here = format!("  On {HERE}");
        for (heading, other) in [(here.as_str(), false), ("  Other drives", true)] {
            if !self.places.iter().any(|p| p.2 == other) {
                continue;
            }
            if lines.len() > 1 {
                lines.push(Line::default());
            }
            lines.push(look::heading(heading));
            for (i, (_, name, _)) in self.places.iter().enumerate().filter(|(_, p)| p.2 == other) {
                let on = i == self.at;
                if on {
                    chosen = lines.len();
                }
                let mark = if other { "▤" } else { "▸" };
                let name = look::cut(&format!("{mark} {name}"), width.saturating_sub(2));
                let pad = width.saturating_sub(2 + Span::raw(name.as_str()).width());
                let spans = vec![
                    marker(on),
                    Span::raw(" "),
                    Span::styled(name + &" ".repeat(pad), folder_style(on)),
                ];
                lines.push(look::banded(spans, on));
            }
        }
        lines.extend(self.under(
            width,
            "You can also drop files here, or paste where one is.",
        ));
        if lines.len() > room {
            let skip = (chosen + 1).saturating_sub(room);
            lines.drain(..skip.min(lines.len()));
        }
        lines
    }

    fn folder_lines(&self, folder: &Folder, width: usize, room: usize) -> Vec<Line<'static>> {
        let muted = Style::new().fg(MUTED);
        let shown = folder.shown();
        let mut lines = vec![Line::default()];
        lines.push(match &folder.find {
            None => look::search_line("this folder", "", width),
            Some(find) => {
                let cursor = if folder.typing { "▏" } else { "" };
                let find = look::cut_start(&format!("{find}{cursor}"), width.saturating_sub(4));
                Line::from(vec![
                    Span::styled("  / ", look::key_style()),
                    Span::styled(find, look::text()),
                ])
            }
        });
        lines.push(Line::default());
        let under = self.under(width, "");
        let size_w = if width >= 26 { 9 } else { 0 };
        let name_w = width.saturating_sub(7 + size_w).max(4);
        // A short screen has room for the list before the gaps.
        if room < lines.len() + under.len() + 2 {
            lines.truncate(2);
        }
        let view = room.saturating_sub(lines.len() + under.len()).max(1);
        let from = (folder.at + 1).saturating_sub(view);
        if shown.is_empty() {
            let none = match folder.find {
                Some(_) => "  Nothing with that in its name.",
                None => "  No videos or recordings here.",
            };
            lines.push(Line::styled(none, muted));
        }
        for (at, i) in shown.iter().enumerate().skip(from).take(view) {
            let entry = &folder.entries[*i];
            let on = at == folder.at;
            let (tick, mark, style) = match entry.video {
                None => {
                    let style = folder_style(on);
                    (Span::raw(" "), Span::styled("▸", style), style)
                }
                Some(video) => {
                    let strand = if video { Strand::Video } else { Strand::Audio };
                    let style = if on { folder_style(true) } else { look::text() };
                    let ticked = look::tick(self.is_ticked(&entry.path));
                    (ticked, strand.mark(), style)
                }
            };
            let value = if on { style } else { muted };
            let name = look::cut(&entry.name, name_w);
            let pad = name_w.saturating_sub(Span::raw(name.as_str()).width());
            let bytes = match (entry.video, size_w) {
                (None, _) | (_, 0) => " ".repeat(size_w),
                (Some(_), w) => format!("{:>w$}", size(entry.bytes)),
            };
            let spans = vec![
                marker(on),
                Span::raw(" "),
                tick,
                Span::raw(" "),
                mark,
                Span::raw(" "),
                Span::styled(name + &" ".repeat(pad), style),
                Span::styled(bytes, value),
                Span::raw(" "),
            ];
            lines.push(look::banded(spans, on));
        }
        lines.extend(under);
        lines
    }
}

fn folder_style(on: bool) -> Style {
    match on {
        true => Style::new().fg(green()).add_modifier(Modifier::BOLD),
        false => Style::new().fg(ratatui::style::Color::Rgb(91, 157, 255)),
    }
}

impl Folder {
    /// Which entries are shown: those with what's looked for in their names.
    fn shown(&self) -> Vec<usize> {
        let find = self.find.as_deref().unwrap_or_default().to_lowercase();
        (0..self.entries.len())
            .filter(|i| find.is_empty() || self.entries[*i].name.to_lowercase().contains(&find))
            .collect()
    }

    fn chosen(&self) -> Option<&Entry> {
        self.shown().get(self.at).map(|i| &self.entries[*i])
    }
}

/// What's in a folder that's to be shown: folders first, then by name. Hidden
/// ones aren't, or what macOS keeps as one thing though it's a folder.
fn read(path: &Path) -> std::io::Result<Vec<Entry>> {
    let mut entries: Vec<Entry> = std::fs::read_dir(path)?
        .flatten()
        .take(MOST * 4)
        .filter_map(|e| {
            let path = e.path();
            let name = text::strip_controls(&e.file_name().to_string_lossy());
            if name.starts_with('.') {
                return None;
            }
            // What a link is to.
            let meta = std::fs::metadata(&path).ok()?;
            let video = match meta.is_dir() {
                true if path.extension().is_some_and(|e| {
                    ["app", "photoslibrary", "fcpbundle", "imovielibrary", "band"]
                        .iter()
                        .any(|p| e.eq_ignore_ascii_case(p))
                }) =>
                {
                    return None;
                }
                true => None,
                false => Some(media::is_video(&path)?),
            };
            Some(Entry {
                name,
                video,
                bytes: meta.len(),
                path,
            })
        })
        .collect();
    entries.sort_by_cached_key(|e| (e.video.is_some(), e.name.to_lowercase()));
    entries.truncate(MOST);
    Ok(entries)
}

/// Where to look: the usual folders that are there, home, and other drives.
fn places() -> Vec<(PathBuf, String, bool)> {
    let named = |path: Option<PathBuf>, name: &str| {
        path.filter(|p| p.is_dir())
            .map(|p| (p, name.to_string(), false))
    };
    let mut all: Vec<_> = [
        named(dirs::video_dir(), "Movies"),
        named(dirs::audio_dir(), "Music"),
        named(dirs::download_dir(), "Downloads"),
        named(dirs::desktop_dir(), "Desktop"),
        named(dirs::document_dir(), "Documents"),
        named(dirs::home_dir(), "Home"),
    ]
    .into_iter()
    .flatten()
    .collect();
    all.extend(drives().into_iter().map(|p| {
        let name = name_of(&p);
        (p, name, true)
    }));
    all
}

fn drives() -> Vec<PathBuf> {
    if !cfg!(target_os = "macos") {
        return Vec::new();
    }
    let mut all: Vec<PathBuf> = std::fs::read_dir("/Volumes")
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        // The Mac's own disk is there too, as a link.
        .filter(|p| p.is_dir() && !p.is_symlink() && !name_of(p).starts_with('.'))
        .collect();
    all.sort();
    all
}

/// Whether a file's on a drive that could be taken out.
pub fn on_another_drive(file: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let disk = |p: &Path| std::fs::metadata(p).ok().map(|m| m.dev());
        let home = dirs::home_dir().and_then(|h| disk(&h));
        disk(file).zip(home).is_some_and(|(a, b)| a != b)
    }
    #[cfg(not(unix))]
    {
        let _ = file;
        false
    }
}

/// "Home › Movies", its end if there isn't room.
fn trail(path: &Path, width: usize) -> String {
    let home = dirs::home_dir();
    let (start, rest) = match home.as_ref().and_then(|h| path.strip_prefix(h).ok()) {
        Some(rest) => (Some("Home".to_string()), rest),
        None => (None, path.strip_prefix("/Volumes").unwrap_or(path)),
    };
    let names = rest.components().filter_map(|c| match c {
        std::path::Component::Normal(name) => Some(text::strip_controls(&name.to_string_lossy())),
        _ => None,
    });
    let mut names: Vec<String> = start.into_iter().chain(names).collect();
    if names.is_empty() {
        names.push("/".into());
    }
    let mut cut = false;
    while names.len() > 1 && names.join(" › ").chars().count() + if cut { 4 } else { 0 } > width {
        names.remove(0);
        cut = true;
    }
    let all = names.join(" › ");
    look::cut(&if cut { format!("… › {all}") } else { all }, width)
}

/// Where files are, as a terminal gives them when several are dropped there:
/// one after another, each in quotes or with its own spaces marked. Only those
/// that are there; none, if any of it's something else.
pub fn pasted_paths(pasted: &str) -> Vec<PathBuf> {
    if let Some(one) = pasted_path(pasted).filter(|p| p.exists()) {
        return vec![one];
    }
    let mut each = vec![String::new()];
    let (mut quote, mut chars) = (None, pasted.trim().chars());
    while let Some(c) = chars.next() {
        let last = each.last_mut().expect("there's always one");
        match (quote, c) {
            (None, '\\') if cfg!(not(windows)) => {
                last.push(c);
                last.extend(chars.next());
            }
            (None, '"' | '\'') => {
                quote = Some(c);
                last.push(c);
            }
            (Some(q), c) if q == c => {
                quote = None;
                last.push(c);
            }
            (None, c) if c.is_whitespace() => {
                if !last.is_empty() {
                    each.push(String::new());
                }
            }
            (_, c) => last.push(c),
        }
    }
    let all: Option<Vec<PathBuf>> = each
        .iter()
        .filter(|one| !one.is_empty())
        .map(|one| pasted_path(one).filter(|p| p.is_file()))
        .collect();
    all.unwrap_or_default()
}

/// Where a file is, as a terminal gives it when one's dropped there: maybe in
/// quotes, with its spaces marked, or as an address.
pub fn pasted_path(pasted: &str) -> Option<PathBuf> {
    let pasted = pasted.trim();
    let quoted = ['"', '\'']
        .iter()
        .find_map(|q| pasted.strip_prefix(*q)?.strip_suffix(*q));
    let plain = match quoted {
        Some(inside) => inside.to_string(),
        None => {
            let mut out = String::new();
            let mut chars = pasted.chars();
            while let Some(c) = chars.next() {
                match c {
                    '\\' if cfg!(not(windows)) => out.extend(chars.next()),
                    c => out.push(c),
                }
            }
            out
        }
    };
    let path = match plain.strip_prefix("~/") {
        Some(rest) => dirs::home_dir()?.join(rest),
        None => PathBuf::from(plain),
    };
    path.is_absolute().then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::KeyModifiers;

    /// One with a folder open, that has some of everything in it.
    fn some() -> (tempfile::TempDir, Picker) {
        let dir = tempfile::tempdir().unwrap();
        for name in ["Holiday 2026", ".hidden", "Editor.app"] {
            std::fs::create_dir(dir.path().join(name)).unwrap();
        }
        for name in [
            "Beach day.mp4",
            "a birthday.MOV",
            "Voice memo.m4a",
            "notes.txt",
            ".secret.mp4",
        ] {
            std::fs::write(dir.path().join(name), vec![0; 2_000_000]).unwrap();
        }
        let mut picker = Picker::new(None);
        picker.open(dir.path().to_path_buf());
        (dir, picker)
    }

    /// Go down to one that's shown.
    fn go_to(picker: &mut Picker, name: &str) {
        press(picker, KeyCode::Home);
        let folder = picker.folders.last().unwrap();
        let shown = folder.shown();
        let at = shown.iter().position(|i| folder.entries[*i].name == name);
        for _ in 0..at.unwrap() {
            press(picker, KeyCode::Down);
        }
    }

    fn press(picker: &mut Picker, code: KeyCode) -> Option<Asked> {
        picker.take(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)), true)
    }

    fn screen(picker: &Picker, w: u16, h: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| picker.draw(f)).unwrap();
        let buf = term.backend().buffer();
        let row = |y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>();
        (0..h).map(row).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn only_folders_videos_and_audio_are_shown() {
        let (_dir, mut picker) = some();
        let shown = screen(&picker, 59, 24);
        for there in [
            "Choose files",
            "/ Search this folder",
            "Holiday 2026",
            "Beach day.mp4",
            "2 MB",
        ] {
            assert!(shown.contains(there), "{there}\n{shown}");
        }
        for not in ["notes", "secret", "hidden", "Editor"] {
            assert!(!shown.contains(not), "{not}\n{shown}");
        }
        // Folders first, then by name whatever the capitals.
        let at = |name: &str| shown.find(name).unwrap();
        assert!(at("Holiday") < at("a birthday") && at("a birthday") < at("Beach"));
        // Only / looks for one, so that letters can be keys. Esc goes back to
        // all of them.
        press(&mut picker, KeyCode::Char('b'));
        assert!(screen(&picker, 59, 24).contains("Search this folder"));
        for c in "/beach a".chars() {
            press(&mut picker, KeyCode::Char(c));
        }
        assert!(screen(&picker, 59, 24).contains("/ beach a▏"));
        for _ in 0..2 {
            press(&mut picker, KeyCode::Backspace);
        }
        let found = screen(&picker, 59, 24);
        assert!(
            found.contains("/ beach▏") && !found.contains("Holiday"),
            "{found}"
        );
        // The arrows go to what's found, where Space chooses.
        press(&mut picker, KeyCode::Down);
        press(&mut picker, KeyCode::Char(' '));
        assert!(screen(&picker, 59, 24).contains("1 video chosen, 2 MB."));
        press(&mut picker, KeyCode::Char(' '));
        assert!(screen(&picker, 59, 24).contains("/ beach  "));
        press(&mut picker, KeyCode::Esc);
        // Into a folder, out again, and back to where to look.
        press(&mut picker, KeyCode::Enter);
        assert!(screen(&picker, 59, 24).contains("No videos or recordings here."));
        press(&mut picker, KeyCode::Left);
        assert!(screen(&picker, 59, 24).contains("Beach day.mp4"));
        press(&mut picker, KeyCode::Esc);
        assert!(screen(&picker, 59, 24).contains("You can also drop files here"));
        press(&mut picker, KeyCode::Char('?'));
        assert!(screen(&picker, 59, 24).contains("Open that folder or drive"));
        assert_eq!(press(&mut picker, KeyCode::Esc), None);
        assert_eq!(press(&mut picker, KeyCode::Esc), Some(Asked::Back));
    }

    #[test]
    fn space_chooses_several_in_order_and_return_uses_them() {
        let (dir, mut picker) = some();
        let at = |name: &str| dir.path().join(name);
        go_to(&mut picker, "Voice memo.m4a");
        // With none chosen, it's the one that's on.
        let one = press(&mut picker, KeyCode::Enter);
        assert_eq!(one, Some(Asked::Chosen(vec![at("Voice memo.m4a")])));
        press(&mut picker, KeyCode::Char(' '));
        go_to(&mut picker, "a birthday.MOV");
        press(&mut picker, KeyCode::Char(' '));
        let shown = screen(&picker, 59, 24);
        for there in [
            "1 video and 1 recording chosen, 4 MB.",
            "▷ a birthday.MOV",
            "○ ▷ Beach day.mp4",
            "Use these 2",
        ] {
            assert!(shown.contains(there), "{there}\n{shown}");
        }
        let both = vec![at("Voice memo.m4a"), at("a birthday.MOV")];
        let asked = press(&mut picker, KeyCode::Enter);
        assert_eq!(asked, Some(Asked::Chosen(both.clone())));
        // They stay chosen in other folders. A folder itself can't be.
        go_to(&mut picker, "Holiday 2026");
        press(&mut picker, KeyCode::Char(' '));
        assert!(screen(&picker, 59, 24).contains("Open the folder to choose"));
        press(&mut picker, KeyCode::Enter);
        assert!(screen(&picker, 59, 24).contains("1 video and 1 recording chosen"));
        press(&mut picker, KeyCode::Left);
        // Those that weren't are put after them. Again, and none are.
        press(&mut picker, KeyCode::Char('a'));
        go_to(&mut picker, "Beach day.mp4");
        assert!(screen(&picker, 59, 24).contains("2 videos and 1 recording chosen"));
        press(&mut picker, KeyCode::Char('A'));
        assert!(picker.ticked.is_empty());
        // Esc takes them off before it goes back.
        picker.with(&both);
        press(&mut picker, KeyCode::Left);
        let shown = screen(&picker, 59, 24);
        assert!(shown.contains("1 video and 1 recording chosen"), "{shown}");
        picker.open(dir.path().to_path_buf());
        press(&mut picker, KeyCode::Esc);
        assert!(picker.ticked.is_empty() && !picker.folders.is_empty());
        press(&mut picker, KeyCode::Esc);
        assert!(picker.folders.is_empty());
    }

    #[test]
    fn it_opens_where_files_were_last_chosen_if_that_is_there() {
        let (dir, picker) = some();
        assert_eq!(picker.folder(), Some(dir.path()));
        assert_eq!(Picker::new(Some(dir.path())).folder(), Some(dir.path()));
        for gone in [dir.path().join("gone"), dir.path().join("Beach day.mp4")] {
            let picker = Picker::new(Some(&gone));
            assert!(picker.folder().is_none() && picker.said.is_none());
        }
    }

    /// Part of a paste isn't keys, but what's pasted can be where files are.
    #[test]
    fn several_can_be_dropped_at_once() {
        let (dir, mut picker) = some();
        let at = |name: &str| dir.path().join(name).display().to_string();
        let both = vec![
            dir.path().join("Beach day.mp4"),
            dir.path().join("Voice memo.m4a"),
        ];
        let [one, two] = [at("Beach day.mp4"), at("Voice memo.m4a")];
        let marked = |s: &str| s.replace(' ', "\\ ");
        for dropped in [
            format!("'{one}' '{two}'"),
            format!("\"{one}\"\n\"{two}\"\n"),
            format!("{} {} ", marked(&one), marked(&two)),
        ] {
            assert_eq!(pasted_paths(&dropped), both, "{dropped}");
            let asked = picker.take(Event::Paste(dropped), true);
            assert_eq!(asked, Some(Asked::Chosen(both.clone())));
        }
        // One, as before, whether or not its spaces are marked.
        assert_eq!(pasted_paths(&one), both[..1]);
        // Not some of them, if one isn't there.
        for no in [
            format!("'{one}' '{two}x'"),
            "Beach day.mp4".into(),
            String::new(),
        ] {
            assert!(pasted_paths(&no).is_empty(), "{no}");
        }
        // With one chosen already, they go with it.
        go_to(&mut picker, "a birthday.MOV");
        press(&mut picker, KeyCode::Char(' '));
        assert_eq!(
            picker.take(Event::Paste(format!("'{one}' '{two}'")), true),
            None
        );
        assert_eq!(picker.ticked.len(), 3);
        let asked = picker.take(Event::Key(KeyCode::Char('a').into()), false);
        assert!(asked.is_none() && picker.ticked.len() == 3);
    }

    #[test]
    fn where_a_file_is_can_be_pasted_as_a_terminal_gives_it() {
        let want = Path::new("/Films/Beach day.mp4");
        for pasted in [
            "/Films/Beach day.mp4",
            " '/Films/Beach day.mp4'\n",
            "\"/Films/Beach day.mp4\"",
            "/Films/Beach\\ day.mp4",
        ] {
            assert_eq!(pasted_path(pasted).as_deref(), Some(want), "{pasted}");
        }
        assert_eq!(pasted_path("Beach day.mp4"), None);
        assert_eq!(pasted_path("https://youtu.be/abc"), None);
        assert_eq!(pasted_path(""), None);
    }

    #[test]
    fn it_fits_any_screen_with_the_one_chosen_in_sight() {
        for in_word in [false, true] {
            look::set_words(look::Words {
                in_word,
                ..look::words()
            });
            let (dir, mut picker) = some();
            let all = ["Beach day.mp4", "Voice memo.m4a"].map(|n| dir.path().join(n));
            press(&mut picker, KeyCode::End);
            let folder = dir.path().to_path_buf();
            for (w, h) in [(59, 40), (59, 8), (30, 9), (12, 5), (4, 2), (150, 60)] {
                for ticked in [false, true] {
                    picker.with(if ticked { &all[..] } else { &[] });
                    let shown = screen(&picker, w, h);
                    assert!(w < 30 || shown.contains("Voice mem"), "{w}x{h}\n{shown}");
                    assert!(w < 12 || h < 5 || shown.contains("Esc"), "{w}x{h}\n{shown}");
                }
                picker.folders.clear();
                screen(&picker, w, h);
                picker.open(folder.clone());
                press(&mut picker, KeyCode::End);
            }
        }
    }
}
