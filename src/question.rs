//! A question on a page of its own, with numbered answers to choose from.

use std::cell::Cell;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

use anyhow::Result;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::{DefaultTerminal, Frame};

use crate::look::{self, ENTER, MUTED, boxed, capped, fitted, keys_on_edge_to_fit, row};
use crate::{HERE, cleanup, text, typing, viewer};

/// Something it says: a paragraph, or a gap when there are no words.
pub struct Said {
    words: String,
    style: Style,
}

pub fn plain(words: impl Into<String>) -> Said {
    Said {
        words: words.into(),
        style: Style::new(),
    }
}

pub fn bold(words: impl Into<String>) -> Said {
    Said {
        words: words.into(),
        style: Style::new().bold(),
    }
}

pub fn muted(words: impl Into<String>) -> Said {
    Said {
        words: words.into(),
        style: Style::new().fg(MUTED),
    }
}

pub fn gap() -> Said {
    plain("")
}

/// What an answer means: how it looks, and the line under it.
pub struct Means {
    pub answer: Color,
    pub words: String,
    pub colour: Color,
}

pub struct Question {
    /// The page it's on.
    pub label: &'static str,
    /// The first thing on the page. A short screen leaves it out.
    pub top: Vec<Said>,
    /// A box under that, drawn by whoever it belongs to, the width of the
    /// page. A short screen leaves that out too.
    pub field: Option<Box<dyn Fn(usize) -> Vec<Line<'static>>>>,
    /// What's asked.
    pub asks: Vec<Said>,
    /// The answers, and what's said on the right of each.
    pub answers: Vec<(String, String)>,
    /// A line under each answer, if there's room, and a colour for both.
    pub means: Vec<Means>,
    /// Under the answers.
    pub under: Vec<Said>,
    /// The answer that's highlighted, if any. With none, Enter does nothing
    /// until one is: an answer is chosen on purpose.
    pub chosen: Option<usize>,
    /// Whether there's anywhere for Esc to go back to.
    pub back: bool,
    /// The answers there was room to show, first and after the last: only
    /// those can be picked. All of them, until it's been shown.
    pub drawn: Cell<(usize, usize)>,
    /// How long it must have listened, since it was shown or since the last
    /// key, and heard none, for Enter or a number to answer it: a key pressed
    /// twice, held down, or quickly put right was for the question before. One
    /// waiting to be read when it began to listen came while it was busy.
    pub settle: Duration,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Answer {
    Picked(usize),
    Back,
    Quit,
}

impl Question {
    /// `pressed`: a key pressed before it was on the screen, meant for it.
    pub fn ask(
        &mut self,
        terminal: &mut DefaultTerminal,
        pressed: Option<Event>,
    ) -> Result<Answer> {
        let mut waiting: VecDeque<(Event, bool)> = pressed.map(|e| (e, true)).into_iter().collect();
        // How long it has listened and heard no key.
        let mut quiet = Duration::ZERO;
        loop {
            cleanup::draw(terminal, |f| self.draw(f))?;
            let (event, alone) = match waiting.pop_front() {
                Some(event) => event,
                None => {
                    let listening = Instant::now();
                    let heard = event::poll(Duration::from_millis(500))?;
                    quiet += listening.elapsed();
                    if heard {
                        let first = typing::read()?;
                        waiting.extend(typing::arrived_alone(first, &mut typing::right_behind));
                    }
                    continue;
                }
            };
            let since = quiet;
            // Text that's pasted isn't an answer, whatever is in it.
            let picks = matches!(
                k_code(&event),
                Some(KeyCode::Enter | KeyCode::Char('1'..='9'))
            );
            if matches!(event, Event::Key(_)) {
                quiet = Duration::ZERO;
            }
            if let Event::Key(k) = event
                && k.kind == KeyEventKind::Press
                && (alone || typing::typed(&k).is_none())
                && !(picks && since < self.settle && !viewer::is_ctrl_c(&k))
                && let Some(answer) = self.key(&k)
            {
                // A key that's held down repeats long after it's pressed, so the
                // first of those looks like an answer. The next shows it isn't.
                if picks
                    && !self.settle.is_zero()
                    && let Some(next) = typing::right_behind(typing::HELD)
                {
                    waiting.push_front((next, true));
                    continue;
                }
                return Ok(answer);
            }
        }
    }

    fn key(&mut self, k: &KeyEvent) -> Option<Answer> {
        if viewer::is_ctrl_c(k) {
            return Some(Answer::Quit);
        }
        let last = self.answers.len().saturating_sub(1);
        match k.code {
            KeyCode::Char('q') => return Some(Answer::Quit),
            KeyCode::Esc | KeyCode::Backspace if self.back => return Some(Answer::Back),
            KeyCode::Esc | KeyCode::Backspace => return Some(Answer::Quit),
            _ if self.drawn.get().0 >= self.drawn.get().1 => {}
            // Esc then Enter, arriving together as a slow link sends them,
            // is Alt and Enter: the Esc was meant, not the Enter.
            KeyCode::Enter if !typing::held(k) => return self.chosen.map(Answer::Picked),
            // The same for Esc then a number: Alt and that number.
            KeyCode::Char(c @ '1'..='9') if !typing::held(k) => {
                let at = c as usize - '1' as usize;
                let (first, after) = self.drawn.get();
                if at <= last && (first..after).contains(&at) {
                    return Some(Answer::Picked(at));
                }
            }
            KeyCode::Up => self.chosen = Some(self.chosen.map_or(last, |c| c.saturating_sub(1))),
            KeyCode::Down => self.chosen = Some(self.chosen.map_or(0, |c| (c + 1).min(last))),
            KeyCode::Home => self.chosen = Some(0),
            KeyCode::End => self.chosen = Some(last),
            _ => {}
        }
        None
    }

    fn draw(&self, f: &mut Frame) {
        let area = look::above_keys(capped(f.area()));
        let width = area.width.saturating_sub(4).max(10) as usize;
        let room = (area.height as usize).saturating_sub(2);
        let mut lines = self.lines(width, room);
        let mut drawn = (0, self.answers.len());
        // A screen too short for even the answers shows the highlighted one
        // (or the first), and as many after it as there's room for. Nothing
        // else is there.
        if lines.len() > room {
            let over = lines.len() - room;
            let above = lines.len() - self.answers.len() + self.chosen.unwrap_or(0);
            let cut = over.min(above);
            lines.drain(..cut);
            drawn = (cut, cut + room);
        }
        self.drawn.set(drawn);
        let pick = match self.answers.len() {
            2 => "1 2".to_string(),
            // One key picks, so there's none for a tenth.
            n => format!("1-{}", n.min(9)),
        };
        let way_back: &[(&str, &str)] = if self.back {
            &[("Esc", "Back"), ("q", "Quit")]
        } else {
            &[("q", "Quit")]
        };
        // Enter is only said once it does something.
        let (all, some) = if self.chosen.is_some() {
            (
                vec![("↑↓", "Choose"), (ENTER, "Go"), (pick.as_str(), "Pick")],
                vec![(ENTER, "Go")],
            )
        } else {
            (
                vec![("↑↓", "Choose"), (pick.as_str(), "Pick")],
                vec![(pick.as_str(), "Pick")],
            )
        };
        let all = [all.as_slice(), way_back].concat();
        let some = [some.as_slice(), way_back].concat();
        let mut frame = boxed(self.label, None);
        if look::in_word() {
            let page = look::fitting(area, lines.len());
            look::keys_under(f, page, &[(&all, &[]), (&some, &[])]);
        } else {
            let keys = keys_on_edge_to_fit(&[&all, &some, way_back], area.width);
            frame = frame.title_bottom(keys);
        }
        fitted(f, area, frame, lines);
    }

    fn with_what_they_mean(&self, width: usize) -> Vec<Line<'static>> {
        let mut lines = Vec::new();
        for (i, ((words, _), means)) in self.answers.iter().zip(&self.means).enumerate() {
            let on = self.chosen == Some(i);
            let mut style = Style::new().fg(means.answer);
            if on {
                style = style.bold();
            }
            lines.push(Line::from(vec![
                look::marker(on),
                Span::styled(format!(" {}  ", i + 1), look::key_style()),
                Span::styled(look::cut(words, width.saturating_sub(5)), style),
            ]));
            let under = look::cut(&means.words, width.saturating_sub(5));
            lines.push(Line::styled(
                format!("     {under}"),
                Style::new().fg(means.colour),
            ));
        }
        lines
    }

    /// As much as there's room for: the answers, then what's asked, what's
    /// under them, the box, and the top.
    fn lines(&self, width: usize, room: usize) -> Vec<Line<'static>> {
        let answers: Vec<Line> = self
            .answers
            .iter()
            .enumerate()
            .map(|(i, (words, right))| {
                let right = if right.is_empty() {
                    String::new()
                } else {
                    format!("  {right} ")
                };
                let words = format!("{}  {words}", i + 1);
                row("  ", &words, &right, width, self.chosen == Some(i))
            })
            .collect();
        let answers = match self.answers.len() * 2 {
            both if self.means.is_empty() || both > room => answers,
            _ => self.with_what_they_mean(width),
        };
        let asks = wrapped(&self.asks, width);
        let under = wrapped(&self.under, width);
        let field = self.field.as_ref().map_or(Vec::new(), |draw| draw(width));
        let top = wrapped(&self.top, width);
        let mut left = room.saturating_sub(answers.len());
        let mut fits = |lines: Vec<Line<'static>>| {
            if lines.len() <= left {
                left -= lines.len();
                lines
            } else {
                Vec::new()
            }
        };
        let asks = fits(asks);
        let under = fits(under);
        let field = fits(field);
        let top = fits(top);
        [top, field, asks, answers, under].concat()
    }
}

fn wrapped(said: &[Said], width: usize) -> Vec<Line<'static>> {
    said.iter()
        .flat_map(|s| {
            let lines = match s.words.as_str() {
                "" => vec![String::new()],
                words => textwrap::wrap(words, width)
                    .into_iter()
                    .map(|l| l.into_owned())
                    .collect(),
            };
            lines.into_iter().map(|l| Line::styled(l, s.style))
        })
        .collect()
}

/// How long a question about what's kept must have heard no key before an
/// answer is taken (see `settle`).
pub const SETTLE: Duration = Duration::from_millis(500);

/// Two answers, each with what it means, about one thing.
fn either(label: &'static str, about: &str, says: String, answers: [(&str, &str); 2]) -> Question {
    Question {
        label,
        top: Vec::new(),
        field: None,
        asks: vec![gap(), bold(about), muted(says), gap()],
        answers: answers.map(|(a, _)| (a.to_string(), String::new())).into(),
        means: answers
            .into_iter()
            .map(|(_, words)| Means {
                answer: look::text().fg.unwrap_or(Color::Reset),
                words: words.into(),
                colour: MUTED,
            })
            .collect(),
        under: vec![gap()],
        chosen: Some(0),
        back: true,
        drawn: Cell::new((0, usize::MAX)),
        settle: Duration::ZERO,
    }
}

/// Before one that's bigger than Options says to ask about.
pub fn big(title: &str, size: &str) -> Question {
    either(
        "THAT'S A BIG ONE",
        title,
        format!("About {size}."),
        [
            ("Get it", "Options says when to ask"),
            ("Leave it", "Nothing is downloaded"),
        ],
    )
}

/// Before anything's sent to ElevenLabs: how long it is, if that's known, and
/// the price of it. `free`: how to have the words for nothing, if there may be
/// a way.
pub fn before_sending(
    title: &str,
    long: Option<&str>,
    price: &str,
    free: Option<String>,
    settings: &[String],
    v2: bool,
) -> Question {
    let long = long.map_or(String::new(), |long| format!("{long}, "));
    let mut asks = vec![
        gap(),
        bold(title),
        plain(format!("{long}{price}. The audio is sent to ElevenLabs.")),
        gap(),
    ];
    if let Some(free) = free {
        asks.extend([bold(free), gap()]);
    }
    asks.push(muted("Your usual settings"));
    asks.extend(settings.iter().map(|s| plain(s.as_str())));
    asks.push(gap());
    Question {
        label: if v2 {
            "ELEVENLABS (SCRIBE V2)"
        } else {
            "ELEVENLABS (SCRIBE V3)"
        },
        top: Vec::new(),
        field: None,
        asks,
        // The price comes first in the answer that pays it. What's asked is left
        // out of a short screen, but the answer that's highlighted never is.
        answers: vec![
            (
                format!("{}, with these settings", crate::text::capital(price)),
                String::new(),
            ),
            ("Change them for this one".into(), String::new()),
            ("Change my usual settings".into(), String::new()),
        ],
        means: Vec::new(),
        under: vec![gap()],
        chosen: Some(0),
        back: true,
        drawn: Cell::new((0, usize::MAX)),
        // It's paid for, so not by a key that was for what came before.
        settle: SETTLE,
    }
}

/// The first time the home screen opens.
pub fn first_run() -> Question {
    Question {
        label: "TRANSCLIP",
        top: vec![plain("Welcome to Transclip"), gap()],
        field: None,
        asks: vec![
            bold("Keep a history of your transcripts?"),
            gap(),
            plain(format!(
                "Each one is saved on {HERE} only, so you can open it again straight away and search everything you have transcribed."
            )),
            gap(),
        ],
        answers: vec![
            ("Yes, keep a history".into(), String::new()),
            ("No thanks".into(), String::new()),
        ],
        means: Vec::new(),
        under: vec![
            gap(),
            // The brief's "You can change this later in Options, and ..." comes
            // back with Options (the brief's PR 3). Until then, there's nowhere
            // to change it, and Transclip mustn't point to what it doesn't have.
            muted("You can delete any transcript whenever you like."),
        ],
        // Neither: saying yes is done on purpose, not by an Enter on its way
        // as Transclip opened.
        chosen: None,
        back: false,
        drawn: Cell::new((0, usize::MAX)),
        settle: SETTLE,
    }
}

/// The first time Podcast sources is opened, and until it's answered.
pub fn remember_podcasts() -> Question {
    Question {
        label: "Podcast sources",
        top: Vec::new(),
        field: None,
        asks: vec![
            bold("Remember the podcasts you use?"),
            gap(),
            plain(
                "Transclip can keep a list of them, with where each one publishes its transcripts. Then you can see them here and change them.",
            ),
            gap(),
            muted(
                "It's a record of what you listen to, so it's your choice, and it's separate from History. Transcripts are found either way.",
            ),
            gap(),
        ],
        answers: vec![
            ("Yes, remember them".into(), String::new()),
            ("No, don't".into(), String::new()),
        ],
        means: Vec::new(),
        under: vec![gap(), muted("You can change this in Options.")],
        chosen: None,
        back: true,
        drawn: Cell::new((0, usize::MAX)),
        settle: SETTLE,
    }
}

/// After "No thanks", if `n` transcripts were kept before it was asked. Keeping
/// them is the first answer, highlighted, and is what quitting does: 1 was
/// Yes a moment ago, and a quick correction mustn't delete them.
pub fn kept_before(n: usize) -> Question {
    let (some, them, kept) = if n == 1 {
        (
            "1 transcript was".to_string(),
            "it",
            "If you keep it, it stays in History, where you can open it and delete it.",
        )
    } else {
        (
            format!("{} transcripts were", text::thousands(n)),
            "them",
            "If you keep them, they stay in History, where you can search them, open them and delete each one.",
        )
    };
    Question {
        label: "TRANSCLIP",
        top: vec![plain("Welcome to Transclip"), gap()],
        field: None,
        asks: vec![
            bold(format!("{some} kept before you were asked.")),
            gap(),
            plain("From now on, nothing new is kept."),
            gap(),
        ],
        answers: vec![
            (format!("Keep {them}"), String::new()),
            (format!("Delete {them}"), String::new()),
        ],
        means: Vec::new(),
        under: vec![gap(), muted(kept)],
        chosen: Some(0),
        back: false,
        drawn: Cell::new((0, usize::MAX)),
        settle: SETTLE,
    }
}

/// The key, if it's one.
fn k_code(event: &Event) -> Option<KeyCode> {
    match event {
        Event::Key(k) => Some(k.code),
        _ => None,
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    /// The frame, row by row, down to its bottom edge.
    pub fn frame(question: &Question, w: u16, h: u16) -> Vec<String> {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| question.draw(f)).unwrap();
        let buf = term.backend().buffer();
        let mut rows: Vec<String> = (0..h)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect())
            .collect();
        let last = rows.iter().rposition(|r| r.contains('╰')).unwrap();
        assert!(rows[last + 1..].iter().all(|r| r.trim().is_empty()));
        rows.truncate(last + 1);
        rows
    }

    fn press(question: &mut Question, code: KeyCode) -> Option<Answer> {
        question.key(&code.into())
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_first_time_it_asks_about_a_history() {
        let want = [
            "╭─ TRANSCLIP ─────────────────────────────────────────────╮",
            "│ Welcome to Transclip                                    │",
            "│                                                         │",
            "│ Keep a history of your transcripts?                     │",
            "│                                                         │",
            "│ Each one is saved on this Mac only, so you can open     │",
            "│ it again straight away and search everything you have   │",
            "│ transcribed.                                            │",
            "│                                                         │",
            "│   1  Yes, keep a history                                │",
            "│   2  No thanks                                          │",
            "│                                                         │",
            "│ You can delete any transcript whenever you like.        │",
            "╰─ ↑↓  Choose   1 2  Pick   q  Quit ──────────────────────╯",
        ];
        assert_eq!(frame(&first_run(), 59, 30), want);
    }

    /// After "No thanks", with some kept before it was asked. Keeping them is
    /// highlighted, and quitting keeps them too.
    #[cfg(target_os = "macos")]
    #[test]
    fn those_kept_before_it_asked_are_asked_about() {
        let want = [
            "╭─ TRANSCLIP ─────────────────────────────────────────────╮",
            "│ Welcome to Transclip                                    │",
            "│                                                         │",
            "│ 3 transcripts were kept before you were asked.          │",
            "│                                                         │",
            "│ From now on, nothing new is kept.                       │",
            "│                                                         │",
            "│   1  Keep them                                          │",
            "│   2  Delete them                                        │",
            "│                                                         │",
            "│ If you keep them, they stay in History, where you can   │",
            "│ search them, open them and delete each one.             │",
            "╰─ ↑↓  Choose   ⏎  Go   1 2  Pick   q  Quit ──────────────╯",
        ];
        let mut question = kept_before(3);
        assert_eq!(frame(&question, 59, 30), want);
        assert_eq!(question.chosen, Some(0));
        let one = frame(&kept_before(1), 59, 30).join("\n");
        assert!(
            one.contains("1 transcript was kept before you were asked."),
            "{one}"
        );
        assert!(
            one.contains("Keep it") && one.contains("Delete it"),
            "{one}"
        );
        assert!(frame(&kept_before(1234), 59, 30)[3].contains("1,234 transcripts were"));
        for key in [KeyCode::Esc, KeyCode::Char('q')] {
            assert_eq!(press(&mut question, key), Some(Answer::Quit));
        }
    }

    #[test]
    fn it_cannot_be_answered_where_it_cannot_be_seen() {
        let mut question = first_run();
        let mut term = Terminal::new(TestBackend::new(59, 2)).unwrap();
        term.draw(|f| question.draw(f)).unwrap();
        for key in [KeyCode::Enter, KeyCode::Char('1'), KeyCode::Char('2')] {
            assert_eq!(press(&mut question, key), None);
        }
        assert_eq!(press(&mut question, KeyCode::Char('q')), Some(Answer::Quit));
        // With room for one answer and none chosen, that's the first.
        assert!(frame(&question, 59, 3)[1].contains("1  Yes, keep a history"));
        assert_eq!(press(&mut question, KeyCode::Enter), None);
        assert_eq!(press(&mut question, KeyCode::Char('2')), None);
        assert_eq!(
            press(&mut question, KeyCode::Char('1')),
            Some(Answer::Picked(0))
        );
        // With room for one, only that one: never "Delete them" unseen.
        let mut question = kept_before(3);
        assert!(frame(&question, 59, 3)[1].contains("1  Keep them"));
        assert_eq!(press(&mut question, KeyCode::Char('2')), None);
        assert_eq!(press(&mut question, KeyCode::Down), None);
        assert!(frame(&question, 59, 3)[1].contains("2  Delete them"));
        assert_eq!(press(&mut question, KeyCode::Char('1')), None);
        assert_eq!(
            press(&mut question, KeyCode::Char('2')),
            Some(Answer::Picked(1))
        );
    }

    /// One key picks, so there's none for a tenth.
    #[test]
    fn the_numbers_said_are_the_ones_that_pick() {
        let mut question = first_run();
        for n in [3, 9, 10, 12] {
            question.answers = (0..n)
                .map(|i| (format!("answer {i}"), String::new()))
                .collect();
            let keys = frame(&question, 59, 40).pop().unwrap();
            assert!(keys.contains(&format!(" 1-{} ", n.min(9))), "{keys}");
        }
    }

    /// Nothing is chosen at first, so Enter alone, as it may be on its way as
    /// Transclip opens, says neither yes nor no. An arrow chooses one.
    #[test]
    fn the_first_question_is_answered_only_on_purpose() {
        let mut question = first_run();
        assert_eq!(question.chosen, None);
        assert!(question.settle >= Duration::from_millis(500));
        assert_eq!(press(&mut question, KeyCode::Enter), None);
        let keys = frame(&question, 59, 30).pop().unwrap();
        assert!(!keys.contains("Go") && keys.contains("1 2  Pick"), "{keys}");
        assert_eq!(press(&mut question, KeyCode::Down), None);
        assert_eq!(question.chosen, Some(0));
        let keys = frame(&question, 59, 30).pop().unwrap();
        assert!(keys.contains("Go"), "{keys}");
        assert_eq!(
            press(&mut question, KeyCode::Enter),
            Some(Answer::Picked(0))
        );
        // Up from none is the last.
        let mut question = first_run();
        assert_eq!(press(&mut question, KeyCode::Up), None);
        assert_eq!(
            press(&mut question, KeyCode::Enter),
            Some(Answer::Picked(1))
        );
        for (key, chosen) in [(KeyCode::Home, 0), (KeyCode::End, 1)] {
            let mut question = first_run();
            press(&mut question, key);
            assert_eq!(question.chosen, Some(chosen));
        }
    }

    /// Esc and then Enter, arriving together as a slow link can send them,
    /// come as Alt and Enter. The Esc was meant, so the Enter picks nothing.
    #[test]
    fn enter_right_behind_esc_picks_nothing() {
        use ratatui::crossterm::event::KeyModifiers;
        let mut question = kept_before(3);
        question.chosen = Some(1);
        for held in [KeyModifiers::ALT, KeyModifiers::CONTROL] {
            assert_eq!(question.key(&KeyEvent::new(KeyCode::Enter, held)), None);
            // Esc then a number, the same way.
            assert_eq!(question.key(&KeyEvent::new(KeyCode::Char('2'), held)), None);
        }
        assert_eq!(
            press(&mut question, KeyCode::Enter),
            Some(Answer::Picked(1))
        );
    }

    #[test]
    fn keys_choose_pick_and_leave() {
        let mut question = first_run();
        assert_eq!(press(&mut question, KeyCode::Down), None);
        assert_eq!(press(&mut question, KeyCode::Up), None);
        assert_eq!(
            press(&mut question, KeyCode::Enter),
            Some(Answer::Picked(0))
        );
        for _ in 0..3 {
            assert_eq!(press(&mut question, KeyCode::Down), None);
        }
        assert_eq!(
            press(&mut question, KeyCode::Enter),
            Some(Answer::Picked(1))
        );
        for (key, answer) in [
            ('1', Some(Answer::Picked(0))),
            ('2', Some(Answer::Picked(1))),
            ('3', None),
            ('0', None),
            ('x', None),
            ('q', Some(Answer::Quit)),
        ] {
            assert_eq!(press(&mut question, KeyCode::Char(key)), answer, "{key}");
        }
        // With nowhere to go back to, going back quits.
        for (back, answer) in [(false, Answer::Quit), (true, Answer::Back)] {
            question.back = back;
            for key in [KeyCode::Esc, KeyCode::Backspace] {
                assert_eq!(press(&mut question, key).as_ref(), Some(&answer));
            }
        }
        let ctrl_c = KeyEvent::new(
            KeyCode::Char('c'),
            ratatui::crossterm::event::KeyModifiers::CONTROL,
        );
        assert_eq!(question.key(&ctrl_c), Some(Answer::Quit));
    }

    /// Whatever there's room for, what Return would pay is there to be seen.
    #[test]
    fn a_price_is_on_the_screen_wherever_return_would_pay_it() {
        for in_word in [false, true] {
            look::set_words(look::Words {
                in_word,
                ..look::words()
            });
            for title in ["Beach day", &"A long name for it ".repeat(6)] {
                let free = Some("Its captions are free, in about 20 minutes.".to_string());
                let told = ["Language: it works it out".to_string()];
                let asked = before_sending(title, Some("14:02"), "about $0.05", free, &told, false);
                for (w, h) in [24, 30, 45, 59, 100, 200]
                    .into_iter()
                    .flat_map(|w| (4..=30).map(move |h| (w, h)))
                {
                    let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
                    terminal.draw(|f| asked.draw(f)).unwrap();
                    let shown = terminal.backend().to_string();
                    assert!(
                        shown.to_lowercase().contains("about $0.05"),
                        "{w}x{h}\n{shown}"
                    );
                }
            }
        }
    }
}
