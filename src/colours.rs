//! Your colours, from Text colour in Options: the codes that have been saved,
//! to use, add to and delete. The page takes on each one as it's come to.

use std::collections::VecDeque;

use anyhow::Result;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::{DefaultTerminal, Frame};

use crate::field::{self, Field};
use crate::look::{self, AMBER, ENTER, INK, capped, green, marker, page};
use crate::settings::{Settings, code, read_code};
use crate::{cleanup, typing, viewer};

/// The most kept: more than anyone goes through with the arrows.
const MOST: usize = 50;

pub struct Colours<'a> {
    settings: &'a mut Settings,
    /// The row that's chosen: 0 is Default, then each colour, then Add.
    at: usize,
    /// A code being typed.
    typing: Option<Field>,
    /// The last deleted, where it was, and whether it was in use.
    gone: Option<(u32, usize, bool)>,
    /// What was just done, or is wrong.
    said: Option<String>,
}

/// How the page was left.
#[derive(Debug, PartialEq, Eq)]
pub enum Left {
    Done,
    Quit,
}

impl<'a> Colours<'a> {
    /// `typing`: with a code begun already.
    pub fn new(settings: &'a mut Settings, typing: Option<&str>) -> Colours<'a> {
        let used = settings.text_colour;
        let mut page = Colours {
            at: settings
                .saved
                .iter()
                .position(|c| Some(*c) == used)
                .map_or(0, |i| i + 1),
            settings,
            typing: None,
            gone: None,
            said: None,
        };
        if let Some(begun) = typing {
            page.begin(begun);
        }
        page
    }

    pub fn ask(&mut self, terminal: &mut DefaultTerminal) -> Result<Left> {
        let mut waiting: VecDeque<(Event, bool)> = VecDeque::new();
        loop {
            self.show_it();
            cleanup::draw(terminal, |f| self.draw(f))?;
            let Some((event, alone)) = waiting.pop_front() else {
                if event::poll(field::stays_for(None))? {
                    let first = typing::read()?;
                    waiting.extend(typing::arrived_alone(first, &mut typing::right_behind));
                }
                continue;
            };
            if let Some(left) = self.take(event, alone) {
                self.settings.apply_look();
                return Ok(left);
            }
        }
    }

    /// Everything in the colour that's chosen, or being typed.
    fn show_it(&self) {
        let mut words = self.settings.words();
        words.colour = match &self.typing {
            Some(typed) => read_code(typed.text()),
            None => self.colour(),
        };
        look::set_words(words);
    }

    /// The one that's chosen: None is Default, and Add.
    fn colour(&self) -> Option<u32> {
        let i = self.at.checked_sub(1)?;
        self.settings.saved.get(i).copied()
    }

    fn add_row(&self) -> usize {
        self.settings.saved.len() + 1
    }

    fn begin(&mut self, typed: &str) {
        let mut field = Field::new();
        field.insert(typed.trim());
        self.typing = Some(field);
        self.said = None;
        self.at = self.add_row();
    }

    /// `alone`: whether it came on its own, as a key that's pressed does.
    fn take(&mut self, event: Event, alone: bool) -> Option<Left> {
        match event {
            Event::Paste(pasted) => {
                match &mut self.typing {
                    Some(field) => {
                        field.insert(pasted.trim());
                    }
                    None => self.begin(&pasted),
                }
                None
            }
            Event::Key(k) if k.kind == KeyEventKind::Press => {
                if viewer::is_ctrl_c(&k) {
                    return Some(Left::Quit);
                }
                if self.typing.is_some() {
                    self.type_in(&k);
                    return None;
                }
                // A code pasted as so many keys starts with #.
                if alone || matches!(typing::typed(&k), None | Some('#')) {
                    return self.key(&k);
                }
                None
            }
            _ => None,
        }
    }

    fn type_in(&mut self, k: &KeyEvent) {
        let Some(field) = &mut self.typing else {
            return;
        };
        self.said = None;
        match (k.code, typing::typed(k)) {
            (KeyCode::Esc, _) => self.typing = None,
            (KeyCode::Enter, _) => match read_code(field.text()) {
                Some(colour) => {
                    self.typing = None;
                    self.save(colour);
                }
                None => {
                    self.said = Some("A code has six figures, like #8FD6BD.".into());
                }
            },
            (_, Some(c)) => {
                field.insert(&c.to_string());
            }
            _ => {
                field.key(k);
            }
        }
    }

    fn save(&mut self, colour: u32) {
        let new = self.settings.save_colour(colour, MOST);
        let place = self.settings.saved.iter().position(|c| *c == colour);
        self.at = place.map_or(0, |i| i + 1);
        self.said = Some(match (place, new) {
            (None, _) => format!("There's only room for {MOST}. Delete one first."),
            (_, true) => format!("{} is saved, and in use.", code(colour)),
            (_, false) => format!("You already had {}. It's now in use.", code(colour)),
        });
    }

    fn key(&mut self, k: &KeyEvent) -> Option<Left> {
        self.said = None;
        let last = self.add_row();
        let held = typing::held(k);
        match k.code {
            KeyCode::Esc | KeyCode::Backspace => return Some(Left::Done),
            KeyCode::Up => self.at = self.at.saturating_sub(1),
            KeyCode::Down => self.at = (self.at + 1).min(last),
            KeyCode::Home => self.at = 0,
            KeyCode::End => self.at = last,
            KeyCode::Enter if self.at == last => self.begin(""),
            KeyCode::Enter => {
                self.settings.text_colour = self.colour();
                self.said = Some(match self.colour() {
                    Some(colour) => format!("{} is now in use.", code(colour)),
                    None => "Back to the colours it had.".into(),
                });
            }
            KeyCode::Char('a' | 'A') if !held => self.begin(""),
            KeyCode::Char('#') => self.begin("#"),
            KeyCode::Char('x' | 'X') if !held => self.delete(),
            KeyCode::Char('u' | 'U') if !held => self.undo(),
            _ => {}
        }
        None
    }

    fn delete(&mut self) {
        let Some(colour) = self.colour() else {
            return;
        };
        let was_used = self.settings.text_colour == Some(colour);
        self.settings.saved.remove(self.at - 1);
        self.gone = Some((colour, self.at - 1, was_used));
        self.at = self.at.min(self.settings.saved.len());
        let mut said = format!("Deleted {}. u brings it back.", code(colour));
        if was_used {
            self.settings.text_colour = None;
            said = format!(
                "Deleted {}, so it's Default. u brings it back.",
                code(colour)
            );
        }
        self.said = Some(said);
    }

    fn undo(&mut self) {
        let Some((colour, at, was_used)) = self.gone.take() else {
            return;
        };
        if !self.settings.saved.contains(&colour) {
            let at = at.min(self.settings.saved.len());
            self.settings.saved.insert(at, colour);
        }
        if was_used {
            self.settings.text_colour = Some(colour);
        }
        let place = self.settings.saved.iter().position(|c| *c == colour);
        self.at = place.map_or(0, |i| i + 1);
        self.said = Some(format!("{} is back.", code(colour)));
    }

    fn draw(&self, f: &mut Frame) {
        let area = look::above_keys(capped(f.area()));
        let width = area.width.saturating_sub(4).max(10) as usize;
        let room = (area.height as usize).saturating_sub(2);
        let faint = Style::new().fg(look::faint());
        let mut rows: Vec<Line<'static>> = vec![self.row(None, 0, width)];
        for (i, colour) in self.settings.saved.iter().enumerate() {
            rows.push(self.row(Some(*colour), i + 1, width));
        }
        rows.push(self.adding());
        // As many as there's room for, with the one chosen among them.
        let view = room.saturating_sub(4).max(1);
        let from = (self.at + 1).saturating_sub(view);
        let from = from.min(rows.len().saturating_sub(view));
        let all = rows.len();
        let mut lines = vec![Line::default()];
        lines.extend(rows.into_iter().skip(from).take(view));
        lines.push(Line::default());
        let hard = self.typing.as_ref().and_then(|t| read_code(t.text()));
        let said = match (&self.said, hard) {
            (Some(said), _) => Some(said.clone()),
            (None, Some(colour)) if hard_to_read(colour) => {
                Some("That will be hard to read here, but you can save it.".into())
            }
            _ => None,
        };
        lines.push(match said {
            Some(said) => Line::styled(format!("  {}", look::cut(&said, width - 2)), AMBER),
            None => Line::styled(
                format!(
                    "  {}",
                    look::cut("Everything shows in the one chosen.", width - 2)
                ),
                faint,
            ),
        });
        let count = self.settings.saved.len();
        let frame = page(
            "Your colours",
            Some(format!("{count} saved")),
            None,
            area.width,
        );
        let deletes = self.colour().is_some();
        let left: Vec<look::Hint> = if self.typing.is_some() {
            vec![(ENTER, "Save")]
        } else if self.at == self.add_row() {
            vec![(ENTER, "Add")]
        } else {
            let mut keys = vec![(ENTER, "Use"), ("a", "Add")];
            if deletes {
                keys.push(("x", "Delete"));
            }
            if self.gone.is_some() {
                keys.push(("u", "Undo"));
            }
            keys
        };
        let esc = if self.typing.is_some() {
            "Cancel"
        } else {
            "Done"
        };
        let at = look::fitting(area, lines.len());
        let frame = look::edges(f, at, frame, &left, ("Esc", esc));
        f.render_widget(Paragraph::new(lines).block(frame), at);
        look::scroll_bar(f, at, at.y + 2, view, from, all);
    }

    /// A colour: a block of it, its code, some words in it, and whether it's
    /// the one in use.
    fn row(&self, colour: Option<u32>, i: usize, width: usize) -> Line<'static> {
        let chosen = i == self.at && self.typing.is_none();
        // The colour it has with none chosen, whichever is showing now.
        let shown = colour.map_or(look::PLAIN_GREY, look::rgb_colour);
        let name = colour.map_or("Default".to_string(), code);
        let style = match chosen {
            true => Style::new().fg(green()).bold(),
            false => look::text(),
        };
        let used = if self.settings.text_colour == colour {
            "in use"
        } else {
            ""
        };
        let room = width.saturating_sub(17 + 7);
        let sample = look::cut("Copy   2,277 words   today", room);
        let pad = room.saturating_sub(Span::raw(sample.as_str()).width());
        Line::from(vec![
            marker(chosen),
            Span::raw(" "),
            Span::styled("██", Style::new().fg(shown)),
            Span::raw("  "),
            Span::styled(format!("{name:<11}"), style),
            Span::styled(sample + &" ".repeat(pad), Style::new().fg(shown)),
            Span::styled(format!("{used:>7}"), Style::new().fg(green())),
        ])
    }

    /// The last row: to add one, or what's being typed.
    fn adding(&self) -> Line<'static> {
        let chosen = self.at == self.add_row();
        let Some(typed) = &self.typing else {
            let style = match chosen {
                true => Style::new().fg(green()).bold(),
                false => look::text(),
            };
            return Line::from(vec![
                marker(chosen),
                Span::styled(" +   ", Style::new().fg(green()).bold()),
                Span::styled("Add a colour", style),
            ]);
        };
        let colour = read_code(typed.text());
        let shown = colour.map_or(look::quiet(), look::rgb_colour);
        let mut spans = vec![
            marker(true),
            Span::raw(" "),
            Span::styled("██", Style::new().fg(shown)),
            Span::raw("  "),
            Span::styled(look::cut(typed.text(), 12), look::text().bold()),
            Span::styled(" ", Style::new().fg(INK).bg(green())),
        ];
        if typed.text().len() < 2 {
            spans.push(Span::styled(
                "  Type or paste a code",
                Style::new().fg(look::faint()),
            ));
        }
        Line::from(spans)
    }
}

/// Whether text in it would be too dark for what's behind it.
fn hard_to_read(colour: u32) -> bool {
    let part = |shift: u32| (colour >> shift & 0xff) as f32 / 255.0;
    0.3 * part(16) + 0.59 * part(8) + 0.11 * part(0) < 0.3
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::KeyModifiers;

    const MINT: u32 = 0x8FD6BD;
    const SAND: u32 = 0xF4A261;

    fn press(page: &mut Colours, code: KeyCode) -> Option<Left> {
        page.take(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)), true)
    }

    fn type_in(page: &mut Colours, words: &str) {
        for c in words.chars() {
            press(page, KeyCode::Char(c));
        }
    }

    fn two() -> Settings {
        Settings {
            saved: vec![MINT, SAND],
            text_colour: Some(MINT),
            ..Settings::default()
        }
    }

    fn screen(page: &Colours, w: u16, h: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| page.draw(f)).unwrap();
        let buf = term.backend().buffer();
        let row = |y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>();
        (0..h).map(row).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn a_code_is_typed_or_pasted_saved_and_used() {
        let mut settings = Settings::default();
        let mut page = Colours::new(&mut settings, None);
        press(&mut page, KeyCode::Char('a'));
        type_in(&mut page, "#8fd6b");
        press(&mut page, KeyCode::Enter);
        assert!(screen(&page, 59, 20).contains("A code has six figures"));
        type_in(&mut page, "d");
        press(&mut page, KeyCode::Enter);
        assert!(screen(&page, 59, 20).contains("#8FD6BD is saved, and in use."));
        // Pasted, wherever the page is.
        page.take(Event::Paste(" F4A261\n".into()), true);
        press(&mut page, KeyCode::Enter);
        // The same one again isn't saved twice, and Esc saves nothing.
        press(&mut page, KeyCode::Char('#'));
        type_in(&mut page, "8FD6BD");
        press(&mut page, KeyCode::Enter);
        assert!(screen(&page, 59, 20).contains("You already had #8FD6BD."));
        press(&mut page, KeyCode::Char('a'));
        type_in(&mut page, "123456");
        assert_eq!(press(&mut page, KeyCode::Esc), None);
        assert_eq!(press(&mut page, KeyCode::Esc), Some(Left::Done));
        assert_eq!(settings.saved, [MINT, SAND]);
        assert_eq!(settings.text_colour, Some(MINT));
    }

    #[test]
    fn moving_shows_a_colour_and_only_enter_uses_it() {
        let mut settings = two();
        let mut page = Colours::new(&mut settings, None);
        assert_eq!(page.at, 1);
        press(&mut page, KeyCode::Down);
        page.show_it();
        assert_eq!(look::words().colour, Some(SAND));
        assert_eq!(page.settings.text_colour, Some(MINT));
        press(&mut page, KeyCode::Enter);
        assert_eq!(page.settings.text_colour, Some(SAND));
        press(&mut page, KeyCode::Home);
        press(&mut page, KeyCode::Enter);
        assert_eq!(page.settings.text_colour, None);
        // Esc from another leaves the one in use.
        press(&mut page, KeyCode::Down);
        page.show_it();
        press(&mut page, KeyCode::Esc);
        assert_eq!(settings.text_colour, None);
    }

    #[test]
    fn one_can_be_deleted_and_brought_back_where_it_was() {
        let mut settings = two();
        let mut page = Colours::new(&mut settings, None);
        press(&mut page, KeyCode::Char('x'));
        assert_eq!(page.settings.saved, [SAND]);
        assert_eq!(page.settings.text_colour, None);
        assert!(screen(&page, 59, 20).contains("so it's Default. u brings it back."));
        press(&mut page, KeyCode::Char('u'));
        assert_eq!(page.settings.saved, [MINT, SAND]);
        assert_eq!(page.settings.text_colour, Some(MINT));
        // A code pasted as so many keys is one, not the keys that are in it.
        for c in "#ab12xu".chars() {
            let k = KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
            page.take(Event::Key(k), false);
        }
        assert_eq!(page.typing.as_ref().unwrap().text(), "#ab12xu");
        press(&mut page, KeyCode::Esc);
        // Not Default, nor the row to add one, nor by a letter in a paste.
        press(&mut page, KeyCode::Home);
        press(&mut page, KeyCode::Char('x'));
        press(&mut page, KeyCode::End);
        press(&mut page, KeyCode::Char('x'));
        press(&mut page, KeyCode::Up);
        let x = Event::Key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
        page.take(x, false);
        assert_eq!(settings.saved, [MINT, SAND]);
    }

    #[test]
    fn the_page_fits_any_screen_and_shows_the_one_chosen() {
        let mut settings = Settings {
            saved: (0..MOST as u32).map(|i| i * 0x040404).collect(),
            ..Settings::default()
        };
        assert!(!settings.save_colour(0xABCDEF, MOST));
        let mut page = Colours::new(&mut settings, None);
        for _ in 0..30 {
            press(&mut page, KeyCode::Down);
        }
        for (w, h) in [(59, 40), (59, 12), (30, 9), (12, 5), (150, 60)] {
            let s = screen(&page, w, h);
            assert!(
                w < 30 || s.contains(&format!("▌ ██  {}", code(29 * 0x040404))),
                "{s}"
            );
        }
        press(&mut page, KeyCode::End);
        assert!(screen(&page, 59, 12).contains("Add a colour"));
    }
}
