//! Asking the internet about a podcast, from its page: each step as it goes,
//! and then how it all went. Esc stops it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::{DefaultTerminal, Frame};

use crate::look::{
    self, AMBER, ENTER, MUTED, boxed, capped, cut, fitted, green, keys_on_edge, label_style,
};
use crate::progress::{CROSS, TICK};
use crate::web::Ask;
use crate::{cleanup, text, typing, viewer};

/// All of it may take this long.
const TIME: Duration = Duration::from_secs(30);

/// Something to do, as it's said while it's done and once it has been.
pub type Step = (&'static str, &'static str);

/// How a step went, with a few words for its right.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Went {
    Well(String),
    /// Something to look at, or not to be had.
    Badly(String),
    /// Not as it should be.
    Wrongly(String),
}

/// What it all came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Good(String),
    Look(String),
    Bad(String),
}

/// How its page ends.
pub struct Ending {
    pub verdict: Verdict,
    /// More about it, if there's any.
    pub more: &'static str,
    /// What can be done about it, by its key.
    pub keys: &'static [(KeyCode, &'static str)],
    /// And what Esc does.
    pub esc: &'static str,
    /// A page of its own, in place of all of that but the keys.
    pub page: Option<Box<dyn Fn(usize) -> Vec<Line<'static>>>>,
}

impl From<Verdict> for Ending {
    fn from(verdict: Verdict) -> Ending {
        Ending {
            verdict,
            more: "",
            keys: &[],
            esc: "Back",
            page: None,
        }
    }
}

/// How the page was left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Closed {
    Back,
    Quit,
    /// By one of its keys.
    With(KeyCode),
}

/// What's above the steps, on a page this wide.
pub type Above<'a> = &'a dyn Fn(usize) -> Vec<Line<'static>>;

/// The podcast's name, and where it is.
pub fn titled(name: String, site: String) -> impl Fn(usize) -> Vec<Line<'static>> {
    move |width| {
        vec![
            Line::styled(cut(&name, width), look::text().bold()),
            Line::styled(cut(&site, width), Style::new().fg(MUTED)),
        ]
    }
}

/// What's being asked about, and how it's being done.
pub struct Checking<'a> {
    /// The page's name: "Test".
    pub label: &'static str,
    pub above: Above<'a>,
    /// "TESTING", and "TEST FINISHED", if it has them.
    pub headings: Option<(&'static str, &'static str)>,
    pub steps: &'static [Step],
    /// Said while it goes on.
    pub note: &'static str,
}

/// Tells how the step under way went, and goes on to the next.
pub type Say<'a> = &'a (dyn Fn(Went) + Sync);

/// How it ended: with what the work found, or stopped before it did.
pub enum Ended<T> {
    Done(T),
    Stopped,
    Quit,
}

/// How long an ending must have been there, with no key heard, before one of
/// its keys is taken: it can come up under someone's finger.
const SETTLE: Duration = Duration::from_millis(500);

impl Checking<'_> {
    /// Do the `work`, showing each step, and then how it `ended` until that's
    /// left. What was found is given to that as soon as it's found, so that it
    /// can be kept even if the page is closed another way. None: it was
    /// stopped first.
    pub fn run<T: Send>(
        &self,
        terminal: &mut DefaultTerminal,
        work: impl FnOnce(Say, &Ask) -> T + Send,
        ended: impl FnOnce(&T) -> Ending,
    ) -> Result<(Option<T>, Closed)> {
        let went: Mutex<Vec<Went>> = Mutex::default();
        let found = match self.work(terminal, &went, work)? {
            Ended::Done(found) => found,
            Ended::Stopped => return Ok((None, Closed::Back)),
            Ended::Quit => return Ok((None, Closed::Quit)),
        };
        let ending = ended(&found);
        let went = went.into_inner().unwrap_or_else(PoisonError::into_inner);
        let mut heard = Instant::now();
        loop {
            cleanup::draw(terminal, |f| self.draw(f, &went, Some(&ending), 0))?;
            if !event::poll(Duration::from_millis(500))? {
                continue;
            }
            let first = typing::read()?;
            for (event, alone) in typing::arrived_alone(first, &mut typing::right_behind) {
                let Event::Key(k) = event else {
                    continue;
                };
                // Text that's pasted isn't an answer, whatever is in it.
                let settled = heard.elapsed() >= SETTLE && alone;
                heard = Instant::now();
                if let Some(closed) = ending.key(&k, settled) {
                    return Ok((Some(found), closed));
                }
            }
        }
    }

    fn work<T: Send>(
        &self,
        terminal: &mut DefaultTerminal,
        went: &Mutex<Vec<Went>>,
        work: impl FnOnce(Say, &Ask) -> T + Send,
    ) -> Result<Ended<T>> {
        let stopped = AtomicBool::new(false);
        let mut quit = false;
        let started = Instant::now();
        let done = std::thread::scope(|s| {
            let worker = std::thread::Builder::new()
                .spawn_scoped(s, || {
                    let stop = || stopped.load(Ordering::Relaxed);
                    let ask = Ask {
                        until: started + TIME,
                        stop: &stop,
                    };
                    let say = |how| {
                        went.lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .push(how)
                    };
                    work(&say, &ask)
                })
                .map_err(|e| anyhow!("couldn't start checking: {e}"))?;
            while !worker.is_finished() {
                let so_far = went.lock().unwrap_or_else(PoisonError::into_inner).clone();
                let tick = (started.elapsed().as_millis() / 100) as usize;
                let _ = cleanup::draw(terminal, |f| self.draw(f, &so_far, None, tick));
                if !event::poll(Duration::from_millis(100)).unwrap_or(false) {
                    continue;
                }
                if let Ok(Event::Key(k)) = typing::read()
                    && k.kind == KeyEventKind::Press
                    && (k.code == KeyCode::Esc || viewer::is_ctrl_c(&k))
                {
                    quit |= viewer::is_ctrl_c(&k);
                    stopped.store(true, Ordering::Relaxed);
                }
            }
            worker
                .join()
                .map_err(|_| anyhow!("Transclip stopped unexpectedly"))
        })?;
        Ok(match (quit, stopped.into_inner()) {
            (true, _) => Ended::Quit,
            (_, true) => Ended::Stopped,
            _ => Ended::Done(done),
        })
    }

    fn draw(&self, f: &mut Frame, went: &[Went], ending: Option<&Ending>, tick: usize) {
        let area = look::above_keys(capped(f.area()));
        let width = area.width.saturating_sub(4).max(10) as usize;
        let room = (area.height as usize).saturating_sub(2);
        if let Some(page) = ending.and_then(|ending| ending.page.as_ref()) {
            let mut lines = page(width);
            lines.drain(..lines.len().saturating_sub(room));
            return self.framed(f, area, ending, lines);
        }
        let above = (self.above)(width);
        let mut lines = self.steps(width, went, ending, tick);
        // What's found out comes before what it's about, if there isn't room
        // for both.
        let left = room.saturating_sub(lines.len());
        let from = above.len().saturating_sub(left);
        lines.splice(..0, above.into_iter().skip(from));
        // And then what it came to, over how: a key there mustn't be all
        // there is to see.
        if ending.is_some() {
            lines.drain(..lines.len().saturating_sub(room));
        }
        self.framed(f, area, ending, lines);
    }

    /// `lines` in its frame, with the keys that go with how it ended.
    fn framed(
        &self,
        f: &mut Frame,
        area: ratatui::layout::Rect,
        ending: Option<&Ending>,
        lines: Vec<Line<'static>>,
    ) {
        let frame = boxed(self.label, None);
        let page = look::fitting(area, lines.len());
        let esc = ending.map_or("Stop", |ending| ending.esc);
        let keys = ending.map_or(&[][..], |ending| ending.keys);
        let named = keys.iter().map(|(key, does)| match key {
            KeyCode::Char('e') => ("e", *does),
            KeyCode::Char('u') => ("u", *does),
            _ => (ENTER, *does),
        });
        let left: Vec<_> = named.collect();
        let frame = if left.is_empty() && !look::in_word() {
            frame.title_bottom(keys_on_edge(&[("Esc", esc)]))
        } else {
            look::edges(f, page, frame, &left, ("Esc", esc))
        };
        fitted(f, area, frame, lines);
    }

    fn steps(
        &self,
        width: usize,
        went: &[Went],
        ending: Option<&Ending>,
        tick: usize,
    ) -> Vec<Line<'static>> {
        let faint = Style::new().fg(look::faint());
        let mut lines = vec![Line::default()];
        if let Some((doing, done)) = self.headings {
            let heading = if ending.is_some() { done } else { doing };
            lines.push(Line::from(Span::styled(
                format!(" {heading} "),
                label_style(),
            )));
        }
        for (i, (doing, done)) in self.steps.iter().enumerate() {
            // One that wasn't come to is left out once it's over.
            if ending.is_some() && i >= went.len() {
                break;
            }
            let name = if ending.is_some() { done } else { doing };
            let (mark, colour, style, right) = match went.get(i) {
                Some(Went::Well(right)) => (TICK, green(), look::text(), right.as_str()),
                Some(Went::Badly(right)) => ("!", AMBER, look::text(), right.as_str()),
                Some(Went::Wrongly(right)) => (CROSS, AMBER, look::text(), right.as_str()),
                None if i == went.len() => {
                    let turning = ["▸", "▹"][tick / 4 % 2];
                    (turning, green(), look::text().bold(), "")
                }
                None => ("○", look::faint(), faint, ""),
            };
            lines.extend(row((mark, colour), name, style, right, width));
        }
        lines.push(Line::default());
        let wrap = |words: &str, style: Style| {
            let lines = textwrap::wrap(words, width).into_iter();
            let lines = lines.map(|l| Line::styled(l.into_owned(), style));
            lines.collect::<Vec<_>>()
        };
        let Some(ending) = ending else {
            lines.extend(wrap(self.note, Style::new().fg(MUTED)));
            return lines;
        };
        let (mark, said, style) = match &ending.verdict {
            Verdict::Good(said) => (TICK, said, Style::new().fg(green())),
            Verdict::Look(said) => ("!", said, Style::new().fg(AMBER)),
            Verdict::Bad(said) => (CROSS, said, Style::new().fg(AMBER)),
        };
        if ending.more.is_empty() {
            lines.extend(wrap(&format!("{mark} {said}"), style));
        } else {
            lines.extend(wrap(said, style.bold()));
            lines.extend(wrap(ending.more, look::text()));
        }
        lines
    }
}

impl Ending {
    /// `settled`: whether it can have been meant for this.
    fn key(&self, k: &KeyEvent, settled: bool) -> Option<Closed> {
        if viewer::is_ctrl_c(k) {
            return Some(Closed::Quit);
        }
        if k.kind != KeyEventKind::Press {
            return None;
        }
        let code = match k.code {
            KeyCode::Char(c) => KeyCode::Char(c.to_ascii_lowercase()),
            code => code,
        };
        match code {
            KeyCode::Esc | KeyCode::Backspace => Some(Closed::Back),
            // Esc and a key right behind it can arrive as Alt and that key.
            code if self.keys.iter().any(|(key, _)| *key == code) => {
                (settled && !typing::held(k)).then_some(Closed::With(code))
            }
            KeyCode::Enter if self.keys.is_empty() => Some(Closed::Back),
            _ => None,
        }
    }
}

/// A step, with what's said of it on the right, or under it if there's no room.
fn row(
    (mark, colour): (&'static str, ratatui::style::Color),
    name: &str,
    style: Style,
    right: &str,
    width: usize,
) -> Vec<Line<'static>> {
    let wide = textwrap::core::display_width;
    let right = text::strip_controls(right);
    let used = 4 + wide(mark) + 1 + wide(name);
    // As its mark is, if there's something to look at.
    let muted = Style::new().fg(if colour == AMBER { AMBER } else { MUTED });
    let mut spans = vec![
        Span::raw("    "),
        Span::styled(mark, Style::new().fg(colour)),
        Span::raw(" "),
        Span::styled(name.to_string(), style),
    ];
    if used + 2 + wide(&right) <= width {
        spans.push(Span::raw(" ".repeat(width - used - wide(&right))));
        spans.push(Span::styled(right, muted));
        return vec![Line::from(spans)];
    }
    let under = cut(&right, width.saturating_sub(6));
    vec![
        Line::from(spans),
        Line::from(vec![Span::raw("      "), Span::styled(under, muted)]),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    const STEPS: &[Step] = &[
        ("Ask Apple for the address", "Address"),
        ("Read the feed", "Feed"),
        ("Open the newest one, and check it", "Newest one"),
    ];

    /// What's on a page this big, row by row.
    fn shown((w, h): (u16, u16), went: &[Went], ending: Option<&Ending>) -> Vec<String> {
        let above = titled(
            "Darknet Diaries".into(),
            "podcast.darknetdiaries.com".into(),
        );
        let checking = Checking {
            label: "Test",
            above: &above,
            headings: Some(("TESTING", "TEST FINISHED")),
            steps: STEPS,
            note: "No address is changed by a test.",
        };
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| checking.draw(f, went, ending, 0)).unwrap();
        let buf = term.backend().buffer();
        let row = |y| -> String { (0..w).map(|x| buf[(x, y)].symbol()).collect() };
        (0..h).map(row).collect()
    }

    /// The words of each row in the frame.
    fn inside(rows: &[String]) -> Vec<&str> {
        let ends = rows.iter().position(|r| r.starts_with('╰')).unwrap();
        let rows = rows[1..ends].iter();
        rows.map(|r| r.trim_matches(['│', ' '])).collect()
    }

    #[test]
    fn each_step_is_shown_as_it_goes_and_once_it_has_gone() {
        let went = [Went::Well("the same as before".into())];
        let rows = shown((59, 24), &went, None);
        assert_eq!(
            inside(&rows),
            [
                "Darknet Diaries",
                "podcast.darknetdiaries.com",
                "",
                "TESTING",
                "✓ Ask Apple for the address      the same as before",
                "▸ Read the feed",
                "○ Open the newest one, and check it",
                "",
                "No address is changed by a test.",
            ]
            .map(|l| l.replace('✓', TICK))
        );
        assert!(rows.iter().any(|r| r.contains("Esc  Stop")));
        let went = [
            Went::Well("a new one".into()),
            Went::Badly("can't be read".into()),
        ];
        let ending = Verdict::Bad("The feed can't be read just now.".into()).into();
        let rows = shown((59, 24), &went, Some(&ending));
        let inside = inside(&rows);
        assert_eq!(inside[3], "TEST FINISHED");
        assert!(inside[4].ends_with("a new one") && inside[4].contains("Address"));
        assert!(inside[5].starts_with("! Feed"), "{inside:?}");
        // It never got to the newest one.
        assert_eq!(inside.len(), 8);
        assert!(inside[7].ends_with(" The feed can't be read just now."));
        assert!(rows.iter().any(|r| r.contains("Esc  Back")));
    }

    #[test]
    fn what_has_no_room_on_the_right_goes_under() {
        let went = [Went::Well("passed its checks · 5,043 words".into())];
        for width in [40, 59, 100] {
            let rows = shown((width, 24), &went, None);
            // As much of it as there's room for, and then "…".
            let words = match width {
                40 => "passed its checks · 5,043 wor…",
                _ => "passed its checks · 5,043 words",
            };
            assert!(rows.iter().any(|l| l.contains(words)), "{rows:#?}");
        }
    }

    const ASKS: Ending = Ending {
        verdict: Verdict::Bad(String::new()),
        more: "Check the address.",
        keys: &[
            (KeyCode::Char('e'), "Edit it"),
            (KeyCode::Char('u'), "Use anyway"),
        ],
        esc: "Keep old",
        page: None,
    };

    #[test]
    fn what_can_be_done_is_on_its_edge_and_is_what_its_keys_do() {
        let ending = Ending {
            verdict: Verdict::Bad("This looks like a different podcast.".into()),
            ..ASKS
        };
        let went = [Went::Wrongly("Harbour News".into())];
        let rows = shown((59, 24), &went, Some(&ending)).join("\n");
        for words in [
            "e  Edit it   u  Use anyway",
            "Esc  Keep old",
            "This looks like a different podcast.",
            "Check the address.",
        ] {
            assert!(rows.contains(words), "{words}: {rows}");
        }
        let key = |code: KeyCode, settled| ending.key(&code.into(), settled);
        let use_it = KeyCode::Char('u');
        assert_eq!(key(use_it, true), Some(Closed::With(use_it)));
        assert_eq!(key(KeyCode::Char('U'), true), Some(Closed::With(use_it)));
        // Not one on its way as it came up, or the one that means yes elsewhere.
        assert_eq!(key(use_it, false), None);
        assert_eq!(key(KeyCode::Enter, true), None);
        assert_eq!(key(KeyCode::Char('x'), true), None);
        assert_eq!(key(KeyCode::Esc, false), Some(Closed::Back));
        let alt = KeyEvent::new(use_it, ratatui::crossterm::event::KeyModifiers::ALT);
        assert_eq!(ending.key(&alt, true), None);
        // With nothing to be done, Enter is as good as Esc.
        let plain: Ending = Verdict::Good("Working.".into()).into();
        let enter = plain.key(&KeyCode::Enter.into(), false);
        assert_eq!(enter, Some(Closed::Back));
    }

    /// The warning is what matters on a short screen.
    #[test]
    fn any_size_of_screen_will_do() {
        let went = [
            Went::Well("88 episodes".into()),
            Went::Wrongly("no".into()),
            Went::Wrongly("no".into()),
        ];
        let ending = Ending {
            verdict: Verdict::Bad("This looks like a different podcast.".into()),
            ..ASKS
        };
        for h in 4..12 {
            let rows = shown((59, h), &went, Some(&ending)).join("\n");
            for words in ["This looks like a different podcast.", "Check the address."] {
                assert!(rows.contains(words), "{h}: {rows}");
            }
        }
        for w in [1, 5, 20, 59, 200] {
            for h in [1, 2, 3, 8, 60] {
                shown((w, h), &went, Some(&ending));
                shown((w, h), &went, None);
            }
        }
    }
}
