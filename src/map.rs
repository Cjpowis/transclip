//! The map: how Transclip's pages join up, and a way to go to any of them. Each
//! line is what's kept: words, audio or video, in the colour it has everywhere.

use std::collections::VecDeque;

use anyhow::Result;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::{DefaultTerminal, Frame};

use crate::look::{self, ENTER, MUTED, Strand, capped, green, label_style, marker};
use crate::{HERE, cleanup, field, typing, viewer};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    Link,
    MyFiles,
    Choose,
    Want,
    History,
    Audio,
    Videos,
    ItsPage,
    Bin,
    Search,
    Options,
    Podcasts,
}

use Stop::*;

/// Each one: its name, where its middle is on the map, and where the arrows go
/// from it: left, right, up and down.
type Way = Option<Stop>;
type Place = (Stop, &'static str, (usize, usize), [Way; 4]);
#[rustfmt::skip]
const STOPS: [Place; 12] = [
    (Link,     "Link",              (8, 1),   [None, Some(MyFiles), None, Some(History)]),
    (MyFiles,  "My files",          (46, 1),  [Some(Link), None, None, Some(Choose)]),
    (Choose,   "Choose files",      (46, 3),  [Some(Link), None, Some(MyFiles), Some(Want)]),
    (Want,     "What do you want?", (44, 5),  [Some(Link), None, Some(Choose), Some(Videos)]),
    (History,  "History",           (8, 10),  [None, Some(Audio), Some(Link), Some(ItsPage)]),
    (Audio,    "Audio",             (27, 10), [Some(History), Some(Videos), Some(Link), Some(ItsPage)]),
    (Videos,   "Videos",            (47, 10), [Some(Audio), None, Some(Want), Some(ItsPage)]),
    (ItsPage,  "Its own page",      (27, 13), [Some(History), Some(Videos), Some(Audio), Some(Bin)]),
    (Bin,      "Bin",               (27, 15), [None, None, Some(ItsPage), Some(Options)]),
    (Search,   "/ Search",          (16, 17), [None, Some(Options), Some(Bin), None]),
    (Options,  "Options",           (29, 17), [Some(Search), Some(Podcasts), Some(Bin), None]),
    (Podcasts, "Podcast sources",   (45, 17), [Some(Options), None, Some(Bin), None]),
];

/// How much room the map takes, with what's said of the stop under it.
const WIDTH: usize = 55;
const HEIGHT: usize = 20;

impl Stop {
    fn about(self) -> String {
        match self {
            Link => "Paste a link, for its words, its audio or both.".into(),
            MyFiles => format!("Videos and recordings on {HERE}, or on another drive."),
            Choose => "One, or as many as you like.".into(),
            Want => "Join them or not, then a transcript, audio or video.".into(),
            History => "Every transcript.".into(),
            Audio => "Audio you've kept or joined, and your own.".into(),
            Videos => "Videos you've kept or joined, and your own.".into(),
            ItsPage => "All there is of one file or link. I goes there.".into(),
            Bin => "What you've deleted, to put back.".into(),
            Search => "Finds words in every transcript.".into(),
            Options => "How it looks, what it keeps and what transcribes.".into(),
            Podcasts => "Where podcasts publish their transcripts.".into(),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Asked {
    Back,
    Quit,
    Go(Stop),
}

pub struct Page {
    at: Stop,
    /// There wasn't room for the map, so it's a list, where up and down go to
    /// the next.
    list: std::cell::Cell<bool>,
}

impl Page {
    pub fn new(at: Stop) -> Page {
        Page {
            at,
            list: std::cell::Cell::new(false),
        }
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
            if let Event::Key(k) = event
                && k.kind == KeyEventKind::Press
                && let Some(asked) = self.key(&k, alone)
            {
                return Ok(asked);
            }
        }
    }

    /// `alone`: whether it came on its own, not as part of a paste.
    fn key(&mut self, k: &KeyEvent, alone: bool) -> Option<Asked> {
        if viewer::is_ctrl_c(k) {
            return Some(Asked::Quit);
        }
        if matches!(k.code, KeyCode::Char(_)) && (!alone || typing::held(k)) {
            return None;
        }
        let ways = STOPS[self.at as usize].3;
        let along = |by: isize| {
            let at = (self.at as usize).checked_add_signed(by);
            at.and_then(|at| STOPS.get(at)).map(|(stop, ..)| *stop)
        };
        let to = match (k.code, self.list.get()) {
            (KeyCode::Esc | KeyCode::Char('?'), _) => return Some(Asked::Back),
            (KeyCode::Enter, _) => return Some(Asked::Go(self.at)),
            (KeyCode::Up, true) => along(-1),
            (KeyCode::Down, true) => along(1),
            (KeyCode::Left, false) => ways[0],
            (KeyCode::Right, false) => ways[1],
            (KeyCode::Up, false) => ways[2],
            (KeyCode::Down, false) => ways[3],
            _ => None,
        };
        self.at = to.unwrap_or(self.at);
        None
    }

    fn draw(&self, f: &mut Frame) {
        let area = look::above_keys(capped(f.area()));
        let width = area.width.saturating_sub(4) as usize;
        let room = area.height.saturating_sub(2) as usize;
        self.list.set(width < WIDTH || room < HEIGHT);
        let (lines, moves) = match self.list.get() {
            true => (self.as_list(width, room), "↑↓"),
            false => (self.as_map(width), "↑↓←→"),
        };
        let page = look::fitting(area, lines.len());
        let frame = look::boxed("Map", None);
        let keys = [(moves, "Move"), (ENTER, "Go there")];
        let frame = look::edges(f, page, frame, &keys, ("Esc", "Back"));
        f.render_widget(Paragraph::new(lines).block(frame), page);
    }

    fn as_map(&self, width: usize) -> Vec<Line<'static>> {
        let mut map = Map::new();
        let [words, audio, video] =
            [Strand::Words, Strand::Audio, Strand::Video].map(|s| Style::new().fg(s.colour()));
        let faint = Style::new().fg(look::faint());
        let quiet = Style::new().fg(look::quiet());
        for (y, zone) in [(0, "START"), (9, "KEPT"), (17, "ANY TIME")] {
            map.put(0, y, zone, faint);
        }
        // Down from a link, and from a person's own files, any of the three.
        for from in [7, 45] {
            for y in 2..=5 {
                map.put(from, y, "│", words);
                map.put(from + 1, y, "│", audio);
                map.put(from + 2, y, "│", video);
            }
        }
        // Along to where each is kept, one under another. Where two cross,
        // the one going down is over the one going along.
        map.put(7, 6, &format!("├{}╯", "─".repeat(37)), words);
        map.put(8, 6, "│", audio);
        map.put(9, 6, "│", video);
        map.put(46, 6, "│", audio);
        map.put(47, 6, "│", video);
        map.put(7, 7, "│", words);
        map.put(
            8,
            7,
            &format!("╰{}┬{}╯", "─".repeat(18), "─".repeat(18)),
            audio,
        );
        map.put(9, 7, "│", video);
        map.put(47, 7, "│", video);
        map.put(7, 8, "│", words);
        map.put(9, 8, &format!("╰{}┤", "─".repeat(37)), video);
        map.put(27, 8, "│", audio);
        for (x, strand) in [(7, words), (27, audio), (47, video)] {
            map.put(x, 9, "▼", strand);
        }
        for x in [14, 32] {
            map.put(x, 10, "┄┄┄┄┄┄┄┄┄", quiet);
        }
        // All of them to a page of its own, and the bin.
        map.put(7, 11, "│", words);
        map.put(27, 11, "│", audio);
        map.put(47, 11, "│", video);
        map.put(7, 12, "╰", words);
        map.put(8, 12, &"─".repeat(19), words);
        map.put(27, 12, "▼", audio);
        map.put(28, 12, &"─".repeat(19), video);
        map.put(47, 12, "╯", video);
        map.put(27, 14, "│", faint);
        map.put(29, 14, "Del", faint);
        for (stop, name, (x, y), _) in STOPS {
            let from = x - name.chars().count() / 2;
            match stop == self.at {
                true => map.put(from - 1, y, &format!(" {name} "), label_style()),
                false => {
                    let bold = look::text().add_modifier(Modifier::BOLD);
                    map.put(from, y, name, bold);
                }
            }
        }
        map.put(0, 19, &self.at.about(), Style::new().fg(green()));
        map.lines((width - WIDTH) / 2)
    }

    /// The same, where there isn't room for the map.
    fn as_list(&self, width: usize, room: usize) -> Vec<Line<'static>> {
        let muted = Style::new().fg(MUTED);
        let mut lines = Vec::new();
        let mut chosen = 0;
        for (stop, name, ..) in STOPS {
            let on = stop == self.at;
            if on {
                chosen = lines.len();
            }
            let style = match on {
                true => Style::new().fg(green()).add_modifier(Modifier::BOLD),
                false => look::text(),
            };
            lines.push(Line::from(vec![
                marker(on),
                Span::raw(" "),
                Span::styled(look::cut(name, width.saturating_sub(2)), style),
            ]));
        }
        let about = textwrap::wrap(&self.at.about(), width.saturating_sub(2).max(1))
            .into_iter()
            .map(|l| Line::styled(format!("  {l}"), muted))
            .collect::<Vec<_>>();
        // What's said of it, if there's room for that and some of the list.
        let about = if room > about.len() + 4 {
            about
        } else {
            Vec::new()
        };
        let view = room.saturating_sub(about.len() + 2).max(1);
        let from = (chosen + 1).saturating_sub(view);
        let mut all = vec![Line::default()];
        all.extend(lines.into_iter().skip(from).take(view));
        all.extend(about);
        all.push(Line::default());
        all
    }
}

/// Room to draw on, a letter at a time.
struct Map(Vec<Vec<(char, Style)>>);

impl Map {
    fn new() -> Map {
        Map(vec![vec![(' ', Style::new()); WIDTH]; HEIGHT])
    }

    fn put(&mut self, x: usize, y: usize, words: &str, style: Style) {
        for (cell, c) in self.0[y][x..].iter_mut().zip(words.chars()) {
            *cell = (c, style);
        }
    }

    /// As lines, so far in from the left.
    fn lines(self, by: usize) -> Vec<Line<'static>> {
        let line = |row: Vec<(char, Style)>| {
            let mut spans = vec![Span::raw(" ".repeat(by))];
            for some in row.chunk_by(|a, b| a.1 == b.1) {
                let words: String = some.iter().map(|(c, _)| c).collect();
                spans.push(Span::styled(words, some[0].1));
            }
            Line::from(spans)
        };
        self.0.into_iter().map(line).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn screen(page: &Page, w: u16, h: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        terminal.draw(|f| page.draw(f)).unwrap();
        let buf = terminal.backend().buffer();
        let row = |y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>();
        (0..h).map(row).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn the_arrows_go_along_its_lines_to_every_stop() {
        // Each is where it says it is, and going one way can be gone back.
        for (i, (stop, ..)) in STOPS.iter().enumerate() {
            assert_eq!(*stop as usize, i);
        }
        let mut seen = vec![Link];
        let mut next = 0;
        while let Some(at) = seen.get(next).copied() {
            next += 1;
            for code in [KeyCode::Left, KeyCode::Right, KeyCode::Up, KeyCode::Down] {
                let mut page = Page::new(at);
                assert_eq!(page.key(&code.into(), true), None);
                if !seen.contains(&page.at) {
                    seen.push(page.at);
                }
            }
        }
        assert_eq!(seen.len(), STOPS.len(), "{seen:?}");
        let mut page = Page::new(Videos);
        assert_eq!(
            page.key(&KeyCode::Enter.into(), true),
            Some(Asked::Go(Videos))
        );
        for back in [KeyCode::Char('?'), KeyCode::Esc] {
            assert_eq!(page.key(&back.into(), true), Some(Asked::Back));
        }
    }

    #[test]
    fn every_stop_is_on_it_with_what_it_is() {
        for (stop, ..) in STOPS {
            let page = Page::new(stop);
            let shown = screen(&page, 59, 24);
            for (_, name, ..) in STOPS {
                assert!(shown.contains(name), "{name}\n{shown}");
            }
            assert!(shown.contains(&stop.about()), "{shown}");
            // It's the same map, however wide the window.
            assert!(screen(&page, 120, 40).contains("History  ┄┄┄┄┄┄┄┄┄  "));
        }
    }

    #[test]
    fn it_is_a_list_where_there_is_no_room_for_a_map() {
        let mut page = Page::new(Link);
        for (w, h) in [(59, 16), (40, 24), (30, 8), (12, 5), (4, 2)] {
            page.at = Link;
            for (stop, name, ..) in STOPS {
                let shown = screen(&page, w, h);
                assert_eq!(page.at, stop);
                assert!(w < 30 || shown.contains(name), "{w}x{h}\n{shown}");
                assert!(!shown.contains("┄┄"));
                page.key(&KeyCode::Down.into(), true);
            }
            // The last stays where it is.
            assert_eq!(page.at, Podcasts);
        }
    }
}
