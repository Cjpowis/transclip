//! How long the bin keeps what's deleted, from Options: days, months and years
//! together, or until a date, which is typed or picked from a calendar.

use std::collections::VecDeque;

use anyhow::Result;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::{DefaultTerminal, Frame};

use crate::dates::Day;
use crate::history::Keeping;
use crate::look::{self, AMBER, ENTER, Hint, MUTED, capped, green, label_style, marker};
use crate::settings::Settings;
use crate::{cleanup, field, typing, viewer};

/// The most of each that can be chosen.
const MOST: [u32; 3] = [30, 11, 10];
/// The row under those.
const DATE: usize = 3;

/// The calendar, open on a day.
struct Calendar {
    at: Day,
    /// A date being typed in its place.
    typed: Option<String>,
    /// What's typed isn't one that can be used.
    wrong: bool,
}

pub struct Page<'a> {
    settings: &'a mut Settings,
    today: Day,
    at: usize,
    calendar: Option<Calendar>,
}

/// How the page was left.
#[derive(Debug, PartialEq, Eq)]
pub enum Left {
    Done,
    Quit,
}

impl<'a> Page<'a> {
    pub fn new(settings: &'a mut Settings, today: Day) -> Page<'a> {
        Page {
            at: if settings.keeping.until.is_some() {
                DATE
            } else {
                0
            },
            settings,
            today,
            calendar: None,
        }
    }

    pub fn ask(&mut self, terminal: &mut DefaultTerminal) -> Result<Left> {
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
            if let Some(left) = self.take(event, alone) {
                return Ok(left);
            }
        }
    }

    /// `alone`: whether it came on its own, as a key that's pressed does.
    fn take(&mut self, event: Event, alone: bool) -> Option<Left> {
        match event {
            Event::Paste(words) if self.at == DATE => {
                self.open();
                for c in words.trim().chars().filter(|c| !c.is_control()) {
                    self.type_in(c);
                }
                None
            }
            Event::Key(k) if k.kind == KeyEventKind::Press => {
                if viewer::is_ctrl_c(&k) {
                    return Some(Left::Quit);
                }
                if self.calendar.is_some() {
                    self.calendar_key(&k);
                    return None;
                }
                if alone || typing::typed(&k).is_none_or(|c| c.is_ascii_digit()) {
                    return self.key(&k);
                }
                None
            }
            _ => None,
        }
    }

    fn open(&mut self) {
        if self.calendar.is_none() {
            let tomorrow = self.today.moved(1);
            // Else the end of next month.
            let next = self.today.month().0.plus(0, 1, 0);
            let end = Day {
                day: next.month().1,
                ..next
            };
            self.calendar = Some(Calendar {
                at: self.settings.keeping.until.unwrap_or(end).max(tomorrow),
                typed: None,
                wrong: false,
            });
        }
    }

    fn key(&mut self, k: &KeyEvent) -> Option<Left> {
        let held = typing::held(k);
        match k.code {
            KeyCode::Esc | KeyCode::Backspace => return Some(Left::Done),
            KeyCode::Up => self.at = self.at.saturating_sub(1),
            KeyCode::Down => self.at = (self.at + 1).min(DATE),
            KeyCode::Home => self.at = 0,
            KeyCode::End => self.at = DATE,
            KeyCode::Enter if self.at == DATE => self.open(),
            KeyCode::Char(c) if self.at == DATE && c.is_ascii_digit() => {
                self.open();
                self.type_in(c);
            }
            KeyCode::Left => self.step(false),
            KeyCode::Right => self.step(true),
            KeyCode::Char('r' | 'R') if !held => self.settings.keeping = Keeping::default(),
            _ => {}
        }
        None
    }

    fn step(&mut self, forward: bool) {
        let keeping = &mut self.settings.keeping;
        if self.at == DATE {
            keeping.until = None;
            return;
        }
        // Counting from now on, not until a date.
        keeping.until = None;
        let most = MOST[self.at] + 1;
        let n = [&mut keeping.days, &mut keeping.months, &mut keeping.years]
            .into_iter()
            .nth(self.at);
        if let Some(n) = n {
            *n = (*n + if forward { 1 } else { most - 1 }) % most;
        }
    }

    fn type_in(&mut self, c: char) {
        let tomorrow = self.today.moved(1);
        let Some(calendar) = &mut self.calendar else {
            return;
        };
        let typed = calendar.typed.get_or_insert_default();
        if typed.chars().count() < 20 {
            typed.push(c);
        }
        calendar.wrong = false;
        // It follows what's typed, once that's a date.
        if let Some(day) = Day::typed(typed).filter(|d| *d >= tomorrow) {
            calendar.at = day;
        }
    }

    fn calendar_key(&mut self, k: &KeyEvent) {
        let tomorrow = self.today.moved(1);
        let Some(calendar) = &mut self.calendar else {
            return;
        };
        let at = calendar.at;
        let moved = match (k.code, typing::typed(k)) {
            (KeyCode::Esc, _) => {
                match calendar.typed.take() {
                    Some(_) => calendar.wrong = false,
                    None => self.calendar = None,
                }
                return;
            }
            (KeyCode::Enter, _) => {
                let day = match &calendar.typed {
                    Some(typed) => Day::typed(typed).filter(|d| *d >= tomorrow),
                    None => Some(at),
                };
                match day {
                    Some(day) => {
                        self.settings.keeping.until = Some(day);
                        self.calendar = None;
                    }
                    None => calendar.wrong = true,
                }
                return;
            }
            (KeyCode::Backspace, _) => {
                calendar.wrong = false;
                if let Some(typed) = &mut calendar.typed {
                    typed.pop();
                    if typed.is_empty() {
                        calendar.typed = None;
                    }
                }
                return;
            }
            (KeyCode::Left, _) => at.moved(-1),
            (KeyCode::Right, _) => at.moved(1),
            (KeyCode::Up, _) => at.moved(-7),
            (KeyCode::Down, _) => at.moved(7),
            (KeyCode::PageUp, _) | (_, Some('[')) => month_before(at),
            (KeyCode::PageDown, _) | (_, Some(']')) => at.plus(0, 1, 0),
            (_, Some(c)) => {
                self.type_in(c);
                return;
            }
            _ => return,
        };
        (calendar.typed, calendar.wrong) = (None, false);
        // As far as a date can be typed.
        if moved.year < 10_000 {
            calendar.at = moved.max(tomorrow);
        }
    }

    fn draw(&self, f: &mut Frame) {
        let area = look::above_keys(capped(f.area()));
        let width = area.width.saturating_sub(4) as usize;
        let keeping = self.settings.keeping;
        let mut lines = vec![Line::default()];
        let numbers = [keeping.days, keeping.months, keeping.years];
        for (i, name) in ["Days", "Months", "Years"].into_iter().enumerate() {
            let value = match keeping.until {
                Some(_) => "–".to_string(),
                None => numbers[i].to_string(),
            };
            lines.push(self.row(i, name, value, width));
        }
        let until = keeping.until.map_or("Off".into(), Day::full);
        lines.push(self.row(DATE, "Or until a date", until, width));
        lines.push(Line::default());
        let (says, then) = match (keeping.until, keeping.goes(self.today)) {
            (Some(day), _) => (
                format!("All of it goes on {}.", day.full()),
                "After that, it's back to 30 days.",
            ),
            (None, Some(day)) => (
                format!("Something deleted today goes on {}.", day.full()),
                "It's cleared when Transclip is next opened.",
            ),
            (None, None) => (
                "Nothing goes until you empty the bin yourself.".into(),
                "It takes up room until then.",
            ),
        };
        let indented = |words: &str, style: Style| {
            textwrap::wrap(words, width.saturating_sub(2).max(1))
                .into_iter()
                .map(|l| Line::styled(format!("  {l}"), style))
                .collect::<Vec<_>>()
        };
        lines.extend(indented(&says, look::text()));
        lines.extend(indented(then, Style::new().fg(MUTED)));
        lines.push(Line::default());
        let mut frame = look::boxed("Empty the bin after", None);
        let keys: &[Hint] = match (&self.calendar, self.at) {
            (Some(_), _) => &[
                ("←→↑↓", "Move"),
                ("[ ]", "Month"),
                ("0-9", "Type it"),
                (ENTER, "Choose"),
            ],
            (None, DATE) => &[("↑↓", "Choose"), (ENTER, "Calendar"), ("r", "Reset")],
            _ => &[("↑↓", "Choose"), ("←→", "Change"), ("r", "Reset")],
        };
        // Tall enough for the calendar over it.
        let tall = if self.calendar.is_some() {
            lines.len().max(15)
        } else {
            lines.len()
        };
        let page = look::fitting(area, tall);
        frame = look::edges(f, page, frame, keys, ("Esc", "Back"));
        f.render_widget(Paragraph::new(lines).block(frame), page);
        if let Some(calendar) = &self.calendar {
            for cell in &mut f.buffer_mut().content {
                if cell.bg == ratatui::style::Color::Reset {
                    cell.fg = look::quiet();
                }
            }
            self.draw_calendar(f, page, calendar);
            // The keys aren't behind it.
            if look::in_word() {
                look::keys_under(f, page, &[(keys, &[("Esc", "Back")])]);
            }
        }
    }

    fn row(&self, at: usize, name: &str, value: String, width: usize) -> Line<'static> {
        let on = at == self.at;
        let style = if on {
            Style::new().fg(green()).add_modifier(Modifier::BOLD)
        } else {
            look::text()
        };
        let value = match (on, at) {
            (true, DATE) => format!("{value}  ›"),
            (true, _) => format!("‹  {value}  ›"),
            _ => format!("{value}   "),
        };
        let name = format!("  {name}");
        let room = width.saturating_sub(4);
        let used = name.chars().count() + value.chars().count();
        Line::from(vec![
            marker(on),
            Span::raw(" "),
            Span::styled(name, style),
            Span::raw(" ".repeat(room.saturating_sub(used).max(1))),
            Span::styled(value, if on { style } else { Style::new().fg(MUTED) }),
        ])
    }

    fn draw_calendar(&self, f: &mut Frame, page: ratatui::layout::Rect, calendar: &Calendar) {
        let inside = look::over(f, page, 29, 14, "Empty the bin on");
        let at = calendar.at;
        let (first, days) = at.month();
        let middle = |words: String, style: Style| Line::styled(words, style).centered();
        let key = look::key_style();
        let bold = look::text().add_modifier(Modifier::BOLD);
        let mut lines = vec![
            Line::default(),
            Line::from(vec![
                Span::styled("‹", key),
                Span::styled(format!("{:^18}", at.month_and_year()), bold),
                Span::styled("›", key),
            ])
            .centered(),
            middle("Mo Tu We Th Fr Sa Su".into(), Style::new().fg(MUTED)),
        ];
        let start = first.of_week();
        for week in 0..6 {
            let mut spans = Vec::new();
            for column in 0..7 {
                let n = (week * 7 + column + 1) as i64 - i64::from(start);
                if column > 0 {
                    spans.push(Span::raw(" "));
                }
                if n < 1 || n > i64::from(days) {
                    spans.push(Span::raw("  "));
                    continue;
                }
                let day = first.moved(n - 1);
                let style = if day == at {
                    label_style()
                } else if day == self.today {
                    key
                } else if day < self.today {
                    Style::new().fg(look::quiet())
                } else {
                    look::text()
                };
                spans.push(Span::styled(format!("{n:>2}"), style));
            }
            lines.push(Line::from(spans).centered());
        }
        lines.push(Line::default());
        let left = -at.before(self.today);
        lines.extend(match (&calendar.typed, calendar.wrong) {
            (Some(typed), true) => [
                middle(format!("{typed}▏"), bold),
                middle("Like 31/01/2027, to come".into(), Style::new().fg(AMBER)),
            ],
            (Some(typed), false) => [
                middle(format!("{typed}▏"), key),
                middle("Day, month, year".into(), Style::new().fg(MUTED)),
            ],
            (None, _) => [
                middle(at.with_weekday(), bold),
                middle(
                    match left {
                        1 => "tomorrow".into(),
                        n => format!("{n} days from today"),
                    },
                    Style::new().fg(MUTED),
                ),
            ],
        });
        f.render_widget(Paragraph::new(lines), inside);
    }
}

fn month_before(day: Day) -> Day {
    let last = day.month().0.moved(-1);
    Day {
        day: day.day.min(last.day),
        ..last
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::KeyModifiers;

    const TODAY: Day = Day {
        year: 2026,
        month: 12,
        day: 29,
    };

    fn on(year: i64, month: u32, day: u32) -> Day {
        Day { year, month, day }
    }

    fn press(page: &mut Page, code: KeyCode) -> Option<Left> {
        page.take(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)), true)
    }

    fn type_in(page: &mut Page, words: &str) {
        for c in words.chars() {
            press(page, KeyCode::Char(c));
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
    fn days_months_and_years_go_together() {
        let mut settings = Settings::default();
        let mut page = Page::new(&mut settings, TODAY);
        assert!(screen(&page, 59, 24).contains("goes on 28 Jan 2027."));
        press(&mut page, KeyCode::Right);
        assert_eq!(page.settings.keeping.days, 0);
        assert!(screen(&page, 59, 24).contains("Nothing goes until"));
        press(&mut page, KeyCode::Down);
        for _ in 0..6 {
            press(&mut page, KeyCode::Right);
        }
        press(&mut page, KeyCode::Down);
        press(&mut page, KeyCode::Right);
        assert!(screen(&page, 59, 24).contains("goes on 29 Jun 2028."));
        press(&mut page, KeyCode::Char('r'));
        assert_eq!(press(&mut page, KeyCode::Esc), Some(Left::Done));
        assert_eq!(settings.keeping, Keeping::default());
    }

    #[test]
    fn a_day_is_picked_from_the_calendar() {
        let mut settings = Settings::default();
        let mut page = Page::new(&mut settings, TODAY);
        press(&mut page, KeyCode::End);
        press(&mut page, KeyCode::Enter);
        let shown = screen(&page, 59, 24);
        for line in [
            "January 2027",
            "Mo Tu We Th Fr Sa Su",
            "             1  2  3",
            " 4  5  6  7  8  9 10",
            "Sunday 31 Jan",
            "33 days from today",
        ] {
            assert!(shown.contains(line), "{line}\n{shown}");
        }
        press(&mut page, KeyCode::Char(']'));
        assert_eq!(page.calendar.as_ref().unwrap().at, on(2027, 2, 28));
        press(&mut page, KeyCode::Char('['));
        press(&mut page, KeyCode::Up);
        press(&mut page, KeyCode::Right);
        press(&mut page, KeyCode::Enter);
        assert_eq!(page.settings.keeping.until, Some(on(2027, 1, 22)));
        assert!(screen(&page, 59, 24).contains("All of it goes on 22 Jan 2027."));
        // Never today or before.
        press(&mut page, KeyCode::Enter);
        for _ in 0..9 {
            press(&mut page, KeyCode::PageUp);
        }
        assert_eq!(page.calendar.as_ref().unwrap().at, on(2026, 12, 30));
        assert!(screen(&page, 59, 24).contains("tomorrow"));
        // Esc closes it with nothing changed, and ← on the row turns it off.
        press(&mut page, KeyCode::Esc);
        assert_eq!(page.settings.keeping.until, Some(on(2027, 1, 22)));
        press(&mut page, KeyCode::Left);
        assert_eq!(settings.keeping, Keeping::default());
    }

    #[test]
    fn a_date_can_be_typed_or_pasted_instead() {
        let mut settings = Settings::default();
        let mut page = Page::new(&mut settings, TODAY);
        press(&mut page, KeyCode::End);
        type_in(&mut page, "14/02/2");
        press(&mut page, KeyCode::Enter);
        assert!(screen(&page, 59, 24).contains("Like 31/01/2027"));
        type_in(&mut page, "7");
        let shown = screen(&page, 59, 24);
        assert!(
            shown.contains("February 2027") && shown.contains("14/02/27"),
            "{shown}"
        );
        press(&mut page, KeyCode::Enter);
        assert_eq!(page.settings.keeping.until, Some(on(2027, 2, 14)));
        // One that's gone can't be.
        type_in(&mut page, "1/1/26");
        press(&mut page, KeyCode::Enter);
        assert!(page.calendar.as_ref().unwrap().wrong);
        // Esc goes back to the calendar, and again closes it.
        press(&mut page, KeyCode::Esc);
        assert!(page.calendar.is_some());
        press(&mut page, KeyCode::Esc);
        page.take(Event::Paste(" 3 March 2027\n".into()), true);
        press(&mut page, KeyCode::Enter);
        assert_eq!(settings.keeping.until, Some(on(2027, 3, 3)));
    }

    #[test]
    fn the_page_fits_any_screen() {
        for in_word in [false, true] {
            look::set_words(look::Words {
                in_word,
                ..look::words()
            });
            for (w, h) in [(59, 40), (59, 12), (30, 9), (12, 5), (5, 3), (150, 60)] {
                let mut settings = Settings::default();
                let mut page = Page::new(&mut settings, TODAY);
                press(&mut page, KeyCode::End);
                screen(&page, w, h);
                press(&mut page, KeyCode::Enter);
                let shown = screen(&page, w, h);
                assert!(h < 20 || shown.contains("January 2027"), "{shown}");
            }
        }
    }
}
