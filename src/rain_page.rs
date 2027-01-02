//! Rain on exit, from Options: whether it rains, each thing about it that can
//! be changed, and profiles of them with names. It can be played from here.

use std::collections::VecDeque;

use anyhow::Result;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::{DefaultTerminal, Frame};

use crate::field::{self, Edit, Field, Look};
use crate::look::{self, AMBER, ENTER, MUTED, boxed, capped, cut, green};
use crate::options::{banded, heading, picked};
use crate::rain::{Dial, Dials, Rain};
use crate::typing::{self, typed};
use crate::{cleanup, leaving, viewer};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    On,
    Profile,
    Save,
    Rename,
    Delete,
    Dial(Dial),
}

/// Something asked before it's done.
enum Step {
    /// The name to save it as, or to give the profile in use instead.
    Name {
        field: Field,
        renaming: bool,
        wrong: Option<&'static str>,
    },
    Delete,
}

#[derive(Debug, PartialEq, Eq)]
enum Act {
    Play,
    Done,
    Quit,
}

pub struct Page<'a> {
    rain: &'a mut Rain,
    chosen: Row,
    step: Option<Step>,
    /// Something done, said at the bottom.
    said: Option<String>,
    /// The last profile of theirs that was used: what a change to it is
    /// saved as, unless they say otherwise.
    from: String,
    /// Whether what's under the app can be told, so letters land on it.
    lands: bool,
}

/// How many rows say what's chosen, under the list.
const ABOUT: u16 = 5;

impl Page<'_> {
    pub fn new(rain: &mut Rain, lands: bool) -> Page<'_> {
        let mut page = Page {
            rain,
            chosen: Row::On,
            step: None,
            said: None,
            from: String::new(),
            lands,
        };
        page.note_profile();
        page
    }

    /// Show it until it's left. Whether that was to quit altogether.
    pub fn ask(&mut self, terminal: &mut DefaultTerminal) -> Result<bool> {
        let mut waiting: VecDeque<(Event, bool)> = VecDeque::new();
        loop {
            cleanup::draw(terminal, |f| self.draw(f))?;
            let Some((event, alone)) = waiting.pop_front() else {
                let typing = match &self.step {
                    Some(Step::Name { field, .. }) => Some(field),
                    _ => None,
                };
                if event::poll(field::stays_for(typing))? {
                    let first = typing::read()?;
                    waiting.extend(typing::arrived_alone(first, &mut typing::right_behind));
                }
                continue;
            };
            match self.take(event, alone) {
                Some(Act::Play) => {
                    waiting.clear();
                    leaving::preview(terminal, self.rain.dials())?;
                }
                Some(Act::Done) => return Ok(false),
                Some(Act::Quit) => return Ok(true),
                None => {}
            }
        }
    }

    fn rows(&self) -> Vec<Row> {
        let mut rows = vec![Row::On, Row::Profile, Row::Save];
        if self.rain.can_be_renamed() {
            rows.extend([Row::Rename, Row::Delete]);
        }
        rows.extend(self.rain.dials().used().map(|about| Row::Dial(about.dial)));
        rows
    }

    fn note_profile(&mut self) {
        if self.rain.can_be_renamed() {
            self.from = self.rain.name().unwrap_or_default().to_string();
        }
    }

    /// `alone`: whether it came on its own, as a key that's pressed does.
    fn take(&mut self, event: Event, alone: bool) -> Option<Act> {
        match event {
            Event::Paste(text) => {
                self.paste(&text);
                None
            }
            Event::Key(k) if k.kind != KeyEventKind::Press => None,
            Event::Key(k) if viewer::is_ctrl_c(&k) => Some(Act::Quit),
            Event::Key(k) if self.step.is_some() => {
                self.step_key(&k);
                self.note_profile();
                None
            }
            Event::Key(k) if alone || typed(&k).is_none() => {
                let act = self.key(&k);
                self.note_profile();
                act
            }
            _ => None,
        }
    }

    fn paste(&mut self, text: &str) {
        match &mut self.step {
            Some(Step::Name { field, wrong, .. }) => {
                field.insert(text);
                *wrong = None;
            }
            Some(Step::Delete) => {}
            // As the demo of it gives them.
            None => {
                if let Some(dials) = Dials::read(text) {
                    let were = self.rain.count();
                    self.rain.paste(dials);
                    // Not every row is there for both ways it rains.
                    self.chosen = Row::Profile;
                    let kept = self.rain.says_kept(were).unwrap_or_default();
                    self.said = Some(format!("Those are the settings you pasted. {kept}"));
                }
            }
        }
    }

    fn key(&mut self, k: &KeyEvent) -> Option<Act> {
        self.said = None;
        let were = self.rain.count();
        let rows = self.rows();
        let at = rows.iter().position(|row| *row == self.chosen).unwrap_or(0);
        let last = rows.len() - 1;
        match (k.code, typed(k)) {
            (KeyCode::Esc, _) => return Some(Act::Done),
            (KeyCode::Up, _) => self.chosen = rows[at.saturating_sub(1)],
            (KeyCode::Down, _) => self.chosen = rows[(at + 1).min(last)],
            (KeyCode::PageUp, _) => self.chosen = rows[at.saturating_sub(8)],
            (KeyCode::PageDown, _) => self.chosen = rows[(at + 8).min(last)],
            (KeyCode::Home, _) => self.chosen = rows[0],
            (KeyCode::End, _) => self.chosen = rows[last],
            (KeyCode::Left | KeyCode::Right, _) => {
                let forward = k.code == KeyCode::Right;
                match self.chosen {
                    Row::On => self.rain.on = !self.rain.on,
                    Row::Profile => self.rain.along(forward),
                    Row::Dial(dial) => self.rain.turn(dial, forward),
                    Row::Save | Row::Rename | Row::Delete => {}
                }
            }
            (KeyCode::Enter, _) => match self.chosen {
                Row::Save | Row::Rename => {
                    let mut field = Field::new();
                    field.insert(&self.from);
                    self.step = Some(Step::Name {
                        field,
                        renaming: self.chosen == Row::Rename,
                        wrong: None,
                    });
                }
                Row::Delete => self.step = Some(Step::Delete),
                _ => {}
            },
            (_, Some('p' | 'P')) if !typing::held(k) => return Some(Act::Play),
            (_, Some('r' | 'R')) if !typing::held(k) => {
                if let Row::Dial(dial) = self.chosen {
                    self.rain.reset(dial);
                }
            }
            _ => {}
        }
        self.said = self.rain.says_kept(were);
        None
    }

    fn step_key(&mut self, k: &KeyEvent) {
        match (&mut self.step, k.code) {
            (_, KeyCode::Esc) => self.step = None,
            (Some(Step::Delete), KeyCode::Enter) => {
                self.said = self.rain.name().map(|name| format!("Deleted {name}."));
                self.rain.delete();
                self.from.clear();
                self.chosen = Row::Profile;
                self.step = None;
            }
            (
                Some(Step::Name {
                    field,
                    renaming,
                    wrong,
                }),
                code,
            ) => {
                if code == KeyCode::Enter {
                    let done = if *renaming {
                        self.rain.rename(field.text())
                    } else {
                        self.rain.save(field.text())
                    };
                    match done {
                        Ok(()) => {
                            self.said = self.rain.name().map(|name| format!("Saved as {name}."));
                            self.chosen = Row::Profile;
                            self.step = None;
                        }
                        Err(why) => *wrong = Some(why),
                    }
                } else if field.key(k) == Edit::Nothing
                    && let Some(c) = typed(k).filter(|_| !typing::held(k))
                {
                    field.insert(&c.to_string());
                    *wrong = None;
                }
            }
            _ => {}
        }
    }

    fn draw(&self, f: &mut Frame) {
        let area = look::above_keys(capped(f.area()));
        let choose = ("↑↓", "Choose");
        let (left, right): (Vec<_>, _) = match (&self.step, self.chosen) {
            (Some(Step::Name { .. }), _) => (vec![(ENTER, "Save")], ("Esc", "Cancel")),
            (Some(Step::Delete), _) => (vec![(ENTER, "Delete")], ("Esc", "Keep it")),
            (None, row) => {
                let does = match row {
                    Row::Save => vec![(ENTER, "Save")],
                    Row::Rename => vec![(ENTER, "Rename")],
                    Row::Delete => vec![(ENTER, "Delete")],
                    Row::Dial(_) if area.width >= 62 => vec![("←→", "Change"), ("r", "Reset")],
                    _ => vec![("←→", "Change")],
                };
                let mut keys = vec![("p", "Play")];
                keys.splice(0..0, does);
                if area.width >= 50 {
                    keys.insert(0, choose);
                }
                (keys, ("Esc", "Done"))
            }
        };
        let frame = look::edges(f, area, boxed("Rain on exit", None), &left, right);
        let inner = frame.inner(area);
        f.render_widget(frame, area);
        let width = inner.width as usize;
        // What's asked is always shown, if nothing else can be.
        let room = inner.height > ABOUT + 4;
        let about = match self.step.is_some() || room {
            true => ABOUT.min(inner.height),
            false => 0,
        };
        let list = Rect {
            y: inner.y + u16::from(room),
            height: inner.height - about - u16::from(room),
            ..inner
        };
        self.draw_list(f, list, area);
        let about = Rect {
            y: inner.y + inner.height - about,
            height: about,
            ..inner
        };
        f.render_widget(Paragraph::new(self.about(width)), about);
    }

    /// The rows, scrolled to keep the one chosen in sight.
    fn draw_list(&self, f: &mut Frame, list: Rect, area: Rect) {
        let width = list.width as usize;
        let mut lines: Vec<Line<'static>> = Vec::new();
        let mut at = 0;
        let mut section = None;
        for row in self.rows() {
            if let Row::Dial(dial) = row
                && section != Some(dial.section())
            {
                section = Some(dial.section());
                lines.push(Line::default());
                lines.push(heading(dial.section(), width));
            }
            if row == self.chosen {
                at = lines.len();
            }
            lines.push(self.row(row, width));
        }
        let view = list.height as usize;
        let start = at.saturating_sub(view / 2);
        let start = start.min(lines.len().saturating_sub(view));
        let all = lines.len();
        let shown: Vec<_> = lines.into_iter().skip(start).take(view).collect();
        f.render_widget(Paragraph::new(shown), list);
        look::scroll_bar(f, area, list.y, view, start, all);
    }

    fn row(&self, row: Row, width: usize) -> Line<'static> {
        let chosen = row == self.chosen;
        let (name, value) = match row {
            Row::On => (
                "Rain on exit",
                if self.rain.on { "On" } else { "Off" }.into(),
            ),
            Row::Profile => ("Profile", self.rain.name().unwrap_or("Not saved").into()),
            Row::Save => ("› Save as a profile…", String::new()),
            Row::Rename => ("› Rename this profile…", String::new()),
            Row::Delete => ("› Delete this profile…", String::new()),
            Row::Dial(dial) => (dial.about().name, self.rain.dials().says(dial)),
        };
        let used = textwrap::core::display_width(name) + 3;
        // The arrows beside it, and a space at least.
        let value = cut(&value, width.saturating_sub(used + 7));
        let muted = Style::new().fg(MUTED);
        let right = match chosen {
            _ if value.is_empty() => Vec::new(),
            true => vec![
                Span::styled("‹ ", muted),
                Span::styled(value, picked()),
                Span::styled(" ›", muted),
            ],
            false => vec![Span::styled(value, muted)],
        };
        let shown = right.iter().map(Span::width).sum::<usize>();
        let mark = if chosen { "▌" } else { " " };
        let mut spans = vec![
            Span::styled(mark, Style::new().fg(green())),
            Span::raw("  "),
            Span::styled(name, if chosen { picked() } else { look::text() }),
            Span::raw(" ".repeat(width.saturating_sub(used + shown + 1))),
        ];
        spans.extend(right);
        banded(spans, chosen, width)
    }

    /// What the row does and how far along it is, or what's being asked.
    fn about(&self, width: usize) -> Vec<Line<'static>> {
        let faint = Style::new().fg(look::faint());
        let amber = Style::new().fg(AMBER);
        let wrap = |words: &str, style: Style| -> Vec<Line<'static>> {
            let lines = textwrap::wrap(words, width.saturating_sub(4).max(8));
            let line = |l| Line::styled(format!("  {l}"), style);
            lines.into_iter().map(line).collect()
        };
        let mut lines = Vec::new();
        match (&self.step, self.chosen) {
            (
                Some(Step::Name {
                    field,
                    renaming,
                    wrong,
                }),
                _,
            ) => {
                lines.extend(wrap("Name of the profile", look::text().bold()));
                let look = Look {
                    label: "",
                    placeholder: "Type a name…",
                    key: None,
                    focus: Some(field.blink()),
                    glow: crate::field::Glow::default(),
                    ..Look::default()
                };
                lines.extend(field.lines(width, &look));
                let replaces = !renaming && self.rain.has(field.text());
                let note = wrong.or(replaces.then_some("Replaces the one with that name."));
                lines.extend(wrap(note.unwrap_or_default(), amber));
                return lines;
            }
            (Some(Step::Delete), _) => {
                let name = self.rain.name().unwrap_or_default();
                lines.push(Line::default());
                lines.extend(wrap(&format!("Delete {name}?"), amber.bold()));
                lines.extend(wrap("Default will be used instead.", look::text()));
                return lines;
            }
            (None, Row::Dial(dial)) => {
                let bar = width.saturating_sub(4);
                let full = (self.rain.dials().along(dial) * bar as f32).round() as usize;
                lines.push(Line::default());
                lines.push(Line::from(vec![
                    Span::raw("  "),
                    Span::styled("━".repeat(full), Style::new().fg(green())),
                    Span::styled("─".repeat(bar - full), Style::new().fg(look::quiet())),
                ]));
                lines.extend(wrap(dial.about().help, faint));
                if self.rain.dials().needs_letters(dial) && !self.lands {
                    lines.extend(wrap("Only shows inside tmux.", amber));
                }
            }
            (None, row) => {
                let words = match row {
                    Row::On if self.lands => {
                        "Plays as you leave Transclip. Press any key to skip it."
                    }
                    Row::On => {
                        "Plays as you leave Transclip. Letters only land inside tmux: elsewhere it's the rain, then the prompt's line."
                    }
                    Row::Profile if self.rain.name().is_none() => {
                        "These aren't saved as a profile yet, but they're used all the same."
                    }
                    Row::Profile if self.rain.dials().is_film() => {
                        "Like the film: the rain passes, then a stream down each column lights its letters."
                    }
                    Row::Profile => "The settings below, by name. Default always stays as it is.",
                    Row::Save => "Keeps the settings below under a name of your own.",
                    Row::Rename => "Gives this profile another name.",
                    _ => "The settings below go back to Default.",
                };
                lines.push(Line::default());
                lines.extend(wrap(words, faint));
            }
        }
        if let Some(said) = &self.said {
            let said = wrap(said, amber);
            lines.truncate((ABOUT as usize).saturating_sub(said.len()));
            lines.extend(said);
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rain::DIALS;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::KeyModifiers;

    fn press(page: &mut Page, code: KeyCode) -> Option<Act> {
        page.take(Event::Key(code.into()), true)
    }

    fn type_in(page: &mut Page, words: &str) {
        for c in words.chars() {
            assert_eq!(press(page, KeyCode::Char(c)), None);
        }
    }

    fn screen(page: &Page, w: u16, h: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| page.draw(f)).unwrap();
        let buf = term.backend().buffer();
        let row = |y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>();
        (0..h).map(row).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn it_is_turned_off_and_on() {
        let mut rain = Rain::default();
        let mut page = Page::new(&mut rain, true);
        assert!(screen(&page, 80, 30).contains("‹ On ›"));
        press(&mut page, KeyCode::Right);
        assert!(screen(&page, 80, 30).contains("‹ Off ›"));
        assert_eq!(press(&mut page, KeyCode::Esc), Some(Act::Done));
        assert!(!rain.on);
    }

    #[test]
    fn every_dial_is_there_and_can_be_changed_and_put_back() {
        let mut rain = Rain::default();
        let mut page = Page::new(&mut rain, true);
        for about in &DIALS {
            page.chosen = Row::Dial(about.dial);
            for (w, h) in [(80, 30), (43, 20)] {
                let shown = screen(&page, w, h);
                let says = format!("‹ {} ›", page.rain.dials().says(about.dial));
                let row = shown.lines().find(|line| line.contains(about.name));
                assert!(row.is_some_and(|row| row.contains(&says)), "{shown}");
                let first = about.help.split(' ').next().unwrap();
                assert!(shown.contains(first), "{shown}");
            }
            let was = page.rain.dials();
            press(&mut page, KeyCode::Left);
            if page.rain.dials() == was {
                // It starts at its least.
                press(&mut page, KeyCode::Right);
            }
            assert_ne!(page.rain.dials(), was, "{}", about.name);
            assert!(screen(&page, 80, 30).contains(about.name));
            press(&mut page, KeyCode::Char('r'));
            assert_eq!(page.rain.name(), Some("Default"));
        }
    }

    #[test]
    fn a_profile_is_saved_by_name_and_used_again() {
        let mut rain = Rain::default();
        let mut page = Page::new(&mut rain, true);
        // Nothing to rename or delete yet.
        assert!(!screen(&page, 80, 40).contains("Delete this"));
        page.chosen = Row::Dial(Dial::Fall);
        press(&mut page, KeyCode::Right);
        page.chosen = Row::Save;
        press(&mut page, KeyCode::Enter);
        // Letters are the name, not keys, and it needs one.
        press(&mut page, KeyCode::Enter);
        assert!(screen(&page, 43, 20).contains("Type a name for it."));
        type_in(&mut page, "Drip");
        press(&mut page, KeyCode::Enter);
        let shown = screen(&page, 80, 40);
        assert!(shown.contains("‹ Drip ›"), "{shown}");
        assert!(shown.contains("Saved as Drip."), "{shown}");
        press(&mut page, KeyCode::Right);
        assert!(screen(&page, 80, 40).contains("‹ Default ›"));
        assert_eq!(page.rain.dials(), Dials::default());
        // Film has fewer things to change.
        press(&mut page, KeyCode::Right);
        let shown = screen(&page, 80, 40);
        assert!(shown.contains("‹ Film ›") && shown.contains("Like the film:"));
        assert!(
            shown.contains("Whole animation") && !shown.contains("waiting"),
            "{shown}"
        );
        // One of theirs that rains that way says so too.
        let mut own = Rain::default();
        own.change(Dials::read("film=1 speed=80").unwrap());
        own.save("Slow").unwrap();
        let mut slow = Page::new(&mut own, true);
        press(&mut slow, KeyCode::Down);
        assert!(screen(&slow, 80, 40).contains("Like the film:"));
        press(&mut page, KeyCode::Right);

        // A change to it goes back in it with two presses of Enter.
        page.chosen = Row::Dial(Dial::Fall);
        press(&mut page, KeyCode::Right);
        assert!(screen(&page, 80, 60).contains("Not saved"));
        page.chosen = Row::Save;
        press(&mut page, KeyCode::Enter);
        assert!(screen(&page, 43, 20).contains("Replaces the one with that name."));
        press(&mut page, KeyCode::Enter);
        assert_eq!(page.rain.name(), Some("Drip"));
        assert_eq!(page.rain.dials().at(Dial::Fall), 1750.0);

        // One that's too long goes by what's kept of it.
        page.rain.save("My very long storm of it").unwrap();
        press(&mut page, KeyCode::Down);
        page.chosen = Row::Save;
        press(&mut page, KeyCode::Enter);
        type_in(&mut page, " 2");
        assert!(screen(&page, 43, 20).contains("Replaces the one with that name."));
    }

    #[test]
    fn a_profile_is_renamed_and_deleting_it_asks_first() {
        let mut rain = Rain::default();
        rain.turn(Dial::Up, true);
        rain.save("One").unwrap();
        let mut page = Page::new(&mut rain, true);
        page.chosen = Row::Rename;
        press(&mut page, KeyCode::Enter);
        type_in(&mut page, "!");
        press(&mut page, KeyCode::Enter);
        assert_eq!(page.rain.name(), Some("One!"));
        page.chosen = Row::Delete;
        press(&mut page, KeyCode::Enter);
        assert!(screen(&page, 43, 9).contains("Delete One!?"));
        press(&mut page, KeyCode::Esc);
        assert!(page.rain.has("One!"));
        press(&mut page, KeyCode::Enter);
        press(&mut page, KeyCode::Enter);
        assert!(!page.rain.has("One!"));
        assert!(screen(&page, 80, 40).contains("‹ Default ›"));
    }

    #[test]
    fn p_plays_it_and_ctrl_c_quits_from_anywhere() {
        let mut rain = Rain::default();
        let mut page = Page::new(&mut rain, true);
        assert_eq!(press(&mut page, KeyCode::Char('p')), Some(Act::Play));
        // Not as part of something pasted a letter at a time.
        let p = Event::Key(KeyCode::Char('p').into());
        assert_eq!(page.take(p, false), None);
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        page.chosen = Row::Save;
        press(&mut page, KeyCode::Enter);
        type_in(&mut page, "p");
        assert_eq!(page.take(Event::Key(ctrl_c), true), Some(Act::Quit));
    }

    /// Changing another profile says where what wasn't saved has gone.
    #[test]
    fn it_says_what_was_not_saved_is_kept() {
        let mut rain = Rain::default();
        rain.turn(Dial::Speed, false);
        let own = rain.dials();
        let mut page = Page::new(&mut rain, true);
        press(&mut page, KeyCode::Down);
        press(&mut page, KeyCode::Right);
        assert!(!screen(&page, 59, 36).contains("What you had"));
        assert!(screen(&page, 59, 36).contains("‹ Default ›"));
        press(&mut page, KeyCode::End);
        press(&mut page, KeyCode::Right);
        let shown = screen(&page, 59, 36);
        assert!(
            shown.contains("What you had is saved as Earlier 1."),
            "{shown}"
        );
        // Once is enough.
        press(&mut page, KeyCode::Right);
        assert!(!screen(&page, 59, 36).contains("What you had"));
        page.take(Event::Paste("fall=900".into()), true);
        for w in [40, 59, 80] {
            let shown = screen(&page, w, 36);
            assert!(shown.contains("Earlier 2."), "{shown}");
        }
        assert_eq!(page.rain.count(), 2);
        page.rain.along(true);
        while page.rain.name() != Some("Earlier 1") {
            page.rain.along(true);
        }
        assert_eq!(page.rain.dials(), own);
    }

    #[test]
    fn settings_from_the_demo_can_be_pasted() {
        let mut rain = Rain::default();
        let mut page = Page::new(&mut rain, true);
        page.take(Event::Paste("hello".into()), true);
        assert_eq!(page.rain.name(), Some("Default"));
        page.take(Event::Paste("version 12: up=50 reach=4".into()), true);
        assert_eq!(page.rain.dials().at(Dial::Up), 50.0);
        assert!(screen(&page, 80, 40).contains("Those are the settings you pasted."));
    }

    #[test]
    fn it_says_what_only_shows_in_tmux() {
        let mut rain = Rain::default();
        for lands in [true, false] {
            let mut page = Page::new(&mut rain, lands);
            assert_eq!(screen(&page, 43, 20).contains("inside tmux"), !lands);
            page.chosen = Row::Dial(Dial::Trail);
            assert_eq!(screen(&page, 43, 20).contains("inside tmux"), !lands);
            page.chosen = Row::Dial(Dial::Tail);
            assert!(!screen(&page, 43, 20).contains("inside tmux"));
        }
    }

    #[test]
    fn it_can_be_drawn_at_any_size() {
        let mut rain = Rain::default();
        let mut page = Page::new(&mut rain, false);
        for step in [false, true] {
            page.chosen = Row::Save;
            if step {
                press(&mut page, KeyCode::Enter);
            }
            for w in [1, 2, 5, 12, 43, 200] {
                for h in [1, 2, 3, 7, 11, 60] {
                    screen(&page, w, h);
                }
            }
        }
    }
}
