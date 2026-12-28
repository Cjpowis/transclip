//! One podcast's page, from the list of them: how things are with it, and what
//! can be done about it.

use std::collections::VecDeque;
use std::time::Duration;

use anyhow::Result;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Padding, Paragraph};
use ratatui::{DefaultTerminal, Frame};

use crate::addresses::{self, For, Set, Which};
use crate::checking::{self, Checking, Closed, Ending, Verdict};
use crate::dates::{Day, When};
use crate::look::{
    self, AMBER, ENTER, LINK, MUTED, RED, banded, boxed, capped, cut, green, marker,
};
use crate::platform::capitalised;
use crate::podcasts::{self, Change, Podcast, Podcasts, Source, Whose};
use crate::progress::{CROSS, TICK};
use crate::publisher::{self, Looked};
use crate::sources::{Left, name_of};
use crate::typing::{self, typed};
use crate::ytdlp::base_lang;
use crate::{cleanup, links, text, viewer};

/// A row that can be chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    /// Where its feed is.
    Address,
    /// The others that are tried, and those that were.
    Others,
    Earlier,
    Use,
    Test,
    Again,
    Forget,
}

impl Row {
    const ALL: [Row; 7] = [
        Row::Address,
        Row::Others,
        Row::Earlier,
        Row::Use,
        Row::Test,
        Row::Again,
        Row::Forget,
    ];

    /// The heading above it, if it's the first under one.
    fn heading(self) -> Option<&'static str> {
        match self {
            Row::Address => Some("Where to look"),
            Row::Use => Some("This podcast"),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Row::Address => "Feed address",
            Row::Others => "Other addresses",
            Row::Earlier => "Earlier addresses",
            Row::Use => "Use its transcripts",
            Row::Test => "Test it now",
            Row::Again => "Look for the address again",
            Row::Forget => "Forget this podcast",
        }
    }
}

/// How a fact is marked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mark {
    Good,
    Look,
    Bad,
    Plain,
}

/// Something that's so of it: what it's about, and that, the longest first.
struct Fact {
    about: &'static str,
    mark: Mark,
    forms: Vec<String>,
}

pub struct Page {
    podcast: Podcast,
    today: Option<Day>,
    chosen: usize,
    /// Asking whether to forget it.
    forgetting: bool,
    /// What went wrong.
    problem: Option<String>,
    /// What's to be opened or done, that takes the screen.
    doing: Option<Row>,
}

impl Page {
    pub fn new(podcast: Podcast, today: Option<Day>) -> Page {
        // It's what there is to do about it.
        let row = match stopped(&podcast) {
            true => Row::Again,
            false => Row::Address,
        };
        Page {
            podcast,
            today,
            chosen: Row::ALL.iter().position(|r| *r == row).unwrap_or(0),
            forgetting: false,
            problem: None,
            doing: None,
        }
    }

    /// Show it until it's left.
    pub fn ask(&mut self, terminal: &mut DefaultTerminal, podcasts: &mut Podcasts) -> Result<Left> {
        let mut waiting: VecDeque<(Event, bool)> = VecDeque::new();
        loop {
            cleanup::on_screen(|| terminal.draw(|f| self.draw(f)))?;
            let Some((event, alone)) = waiting.pop_front() else {
                if event::poll(Duration::from_millis(250))? {
                    let first = event::read()?;
                    waiting.extend(typing::arrived_alone(first, &mut typing::right_behind));
                }
                continue;
            };
            if let Event::Key(k) = event
                && k.kind == KeyEventKind::Press
                && (alone || typed(&k).is_none())
                && let Some(left) = self.key(&k, podcasts)
            {
                return Ok(left);
            }
            if let Some(what) = self.doing.take()
                && self.go(what, terminal, podcasts)? == Left::Quit
            {
                return Ok(Left::Quit);
            }
        }
    }

    fn row(&self) -> Row {
        Row::ALL[self.chosen]
    }

    fn key(&mut self, k: &KeyEvent, podcasts: &Podcasts) -> Option<Left> {
        if viewer::is_ctrl_c(k) {
            return Some(Left::Quit);
        }
        self.problem = None;
        if self.forgetting {
            match k.code {
                KeyCode::Esc => self.forgetting = false,
                KeyCode::Enter => {
                    self.forgetting = false;
                    match cleanup::deliver(|| podcasts.forget(self.podcast.show)) {
                        Ok(()) => return Some(Left::Done),
                        Err(e) => self.problem = Some(format!("Couldn't forget it: {e}.")),
                    }
                }
                _ => {}
            }
            return None;
        }
        match (k.code, self.row()) {
            (KeyCode::Esc | KeyCode::Backspace, _) => return Some(Left::Done),
            (KeyCode::Up, _) => self.chosen = self.chosen.saturating_sub(1),
            (KeyCode::Down, _) => self.chosen = (self.chosen + 1).min(Row::ALL.len() - 1),
            (KeyCode::Home, _) => self.chosen = 0,
            (KeyCode::End, _) => self.chosen = Row::ALL.len() - 1,
            (KeyCode::Left | KeyCode::Right | KeyCode::Enter, Row::Use) => {
                let change = Change::Use(!self.podcast.on);
                self.change(podcasts, change);
            }
            (KeyCode::Enter, Row::Forget) => self.forgetting = true,
            (KeyCode::Enter, row) => self.doing = Some(row),
            _ => {}
        }
        None
    }

    /// Open the page for a row, or do what it says.
    fn go(
        &mut self,
        what: Row,
        terminal: &mut DefaultTerminal,
        podcasts: &Podcasts,
    ) -> Result<Left> {
        let podcast = &self.podcast;
        let page = |which| addresses::Page::new(podcast.clone(), self.today, which);
        let left = match what {
            Row::Address => match addresses::set(terminal, podcasts, podcast, &For::First, None)? {
                Set::Quit => Left::Quit,
                Set::Changed | Set::Kept => Left::Done,
                Set::Trouble(why) => {
                    self.problem = Some(why);
                    Left::Done
                }
            },
            Row::Others => page(Which::Now).ask(terminal, podcasts)?,
            Row::Earlier => page(Which::Earlier).ask(terminal, podcasts)?,
            Row::Test | Row::Again => {
                let test = what == Row::Test;
                let checked = check(terminal, podcasts, podcast, None, test, self.today)?;
                self.problem = checked.1;
                checked.0
            }
            Row::Use | Row::Forget => Left::Done,
        };
        if let Some(changed) = podcasts.listed(self.podcast.show) {
            self.podcast = changed;
        }
        Ok(left)
    }

    fn change(&mut self, podcasts: &Podcasts, change: Change) {
        let show = self.podcast.show;
        match cleanup::deliver(|| podcasts.change(show, change)) {
            Ok(()) => {
                if let Some(changed) = podcasts.listed(show) {
                    self.podcast = changed;
                }
            }
            Err(e) => self.problem = Some(format!("Couldn't change that: {e}.")),
        }
    }

    /// "today 09:12", "Thu 14:03" or "19 Dec 14:03"; and just the day.
    fn when(&self, when: When) -> (String, String) {
        let day = self
            .today
            .map_or_else(|| when.day.written(), |today| when.day.short(today));
        (format!("{day} {}", when.clock()), day)
    }

    /// How things are with it.
    fn facts(&self) -> Vec<Fact> {
        let podcast = &self.podcast;
        let fact = |about, mark, forms: Vec<String>| Fact { about, mark, forms };
        let transcripts = match (podcast.listed, podcast.episodes) {
            (Some(0), _) => "None listed".into(),
            (Some(n), Some(of)) => format!(
                "{} of {} episodes list one",
                text::thousands(n),
                text::thousands(of)
            ),
            _ => "Not checked".into(),
        };
        let used = match &podcast.last {
            None => fact("Last used", Mark::Plain, vec!["Not used yet".into()]),
            Some((when, how)) => {
                let (at, day) = self.when(*when);
                let (mark, how) = match how.as_str() {
                    "passed" => (Mark::Good, "Passed its checks".to_string()),
                    // Most episodes have none, which is nothing to look at.
                    "none" => (Mark::Plain, "None for that episode".into()),
                    "turned off" => (Mark::Plain, "Turned off".into()),
                    how => (Mark::Look, capitalised(how)),
                };
                fact(
                    "Last used",
                    mark,
                    vec![format!("{how}, {at}"), format!("{how} {day}")],
                )
            }
        };
        let first = podcast.now.first();
        let feed = match first {
            None => (Mark::Bad, vec!["Apple doesn't say where it is".into()]),
            Some(s) if s.failures > 0 => {
                let since = since(s, self.today);
                let said = match stopped(podcast) {
                    true => vec![
                        format!("Yours: no answer{since}. Apple's works."),
                        "Yours: no answer. Apple's works.".into(),
                    ],
                    false => vec![format!("No answer{since}")],
                };
                (Mark::Bad, said)
            }
            Some(s) => match s.tried.map(|when| self.when(when).0) {
                Some(at) => (
                    Mark::Good,
                    vec![format!("Working, checked {at}"), format!("Working, {at}")],
                ),
                None => (Mark::Plain, vec!["Not checked".into()]),
            },
        };
        let mut facts = vec![
            fact("Transcripts", Mark::Plain, vec![transcripts]),
            used,
            fact("Feed", feed.0, feed.1),
        ];
        if let Some(first) = first {
            let (mark, said) = match (first.whose, first.confirmed) {
                (Whose::Apple, _) => (Mark::Good, "Confirmed by Apple Podcasts"),
                (Whose::You, true) => (Mark::Good, "Set by you, confirmed"),
                (Whose::You, false) => (Mark::Look, "Set by you, not confirmed"),
            };
            facts.push(fact("Address", mark, vec![said.into()]));
        }
        if let Some(code) = &podcast.language {
            facts.push(fact("Language", Mark::Plain, vec![language(code)]));
        }
        facts
    }

    fn draw(&self, f: &mut Frame) {
        let area = capped(f.area());
        let (left, esc) = match (self.forgetting, self.row()) {
            (true, _) => (vec![(ENTER, "Forget it")], ("Esc", "Keep it")),
            (_, Row::Address) => (vec![("↑↓", "Choose"), (ENTER, "Change")], ("Esc", "Back")),
            (_, Row::Others | Row::Earlier) => {
                (vec![("↑↓", "Choose"), (ENTER, "Open")], ("Esc", "Back"))
            }
            (_, Row::Use) => (vec![("↑↓", "Choose"), ("←→", "Change")], ("Esc", "Back")),
            (_, Row::Test) => (vec![("↑↓", "Choose"), (ENTER, "Test")], ("Esc", "Back")),
            (_, Row::Again) => (vec![("↑↓", "Choose"), (ENTER, "Look")], ("Esc", "Back")),
            (_, Row::Forget) => (vec![("↑↓", "Choose"), (ENTER, "Forget")], ("Esc", "Back")),
        };
        let frame = look::edges(boxed("PODCAST", None), &left, esc, area.width);
        let inner = frame.inner(area);
        f.render_widget(frame, area);
        let width = inner.width as usize;
        let room = inner.height as usize;
        let (rows, lit) = self.rows(width);
        let mut above = match self.forgetting {
            true => self.asking(width.saturating_sub(4)),
            false => self.about(width.saturating_sub(4)),
        };
        // The box round it is the first to go on a short screen, then the end
        // of what's in it.
        let boxed = rows.len() + above.len() + 4 <= room;
        let gap = usize::from(boxed);
        let space = room.saturating_sub(rows.len() + if boxed { 4 } else { 0 });
        above.truncate(space.max(1));
        let height = above.len() + if boxed { 2 } else { 0 };
        let rect = ratatui::layout::Rect {
            y: inner.y + gap as u16,
            height: (height as u16).min(inner.height.saturating_sub(gap as u16)),
            ..inner
        };
        let mut said = Paragraph::new(above);
        if boxed {
            said = said.block(
                Block::bordered()
                    .border_type(BorderType::Rounded)
                    .border_style(Style::new().fg(look::quiet()))
                    .padding(Padding::horizontal(1)),
            );
        }
        f.render_widget(said, rect);
        let below = gap + height + gap;
        let rect = ratatui::layout::Rect {
            y: inner.y + (below as u16).min(inner.height),
            height: inner.height.saturating_sub(below as u16),
            ..inner
        };
        // The one that's chosen stays in sight.
        let from = (lit + 1).saturating_sub(usize::from(rect.height).max(1));
        let rows: Vec<_> = rows.into_iter().skip(from).collect();
        f.render_widget(Paragraph::new(rows), rect);
    }

    /// Its name, and how things are.
    fn about(&self, width: usize) -> Vec<Line<'static>> {
        let wide = textwrap::core::display_width;
        let mut lines = self.name(width);
        lines.push(Line::default());
        if let Some(problem) = &self.problem {
            lines.extend(wrapped(problem, width, Style::new().fg(RED)));
            lines.push(Line::default());
        }
        for fact in self.facts() {
            const ABOUT: usize = 13;
            let (mark, colour): (&str, Color) = match fact.mark {
                Mark::Good => (TICK, green()),
                Mark::Look => ("!", AMBER),
                Mark::Bad => (CROSS, AMBER),
                Mark::Plain => ("", MUTED),
            };
            let mark = match mark {
                "" => String::new(),
                mark => format!("{mark} "),
            };
            let room = width.saturating_sub(1 + ABOUT + wide(&mark));
            let fits = fact.forms.iter().find(|s| wide(s) <= room);
            let said = fits.or(fact.forms.last()).map_or("", String::as_str);
            lines.push(Line::from(vec![
                Span::raw(" "),
                Span::styled(
                    format!("{:<ABOUT$}", fact.about),
                    Style::new().fg(look::faint()),
                ),
                Span::styled(mark, Style::new().fg(colour)),
                Span::styled(cut(said, room), look::text()),
            ]));
        }
        lines
    }

    fn asking(&self, width: usize) -> Vec<Line<'static>> {
        let question = format!("Forget {}?", name_of(&self.podcast));
        let of_yours = |s: &&Source| s.whose == Whose::You;
        let all = || self.podcast.now.iter().chain(&self.podcast.earlier);
        let addresses = match all().filter(of_yours).count() {
            0 => "Its addresses go too.".to_string(),
            1 => "Its addresses go too, with the one you set.".into(),
            n => format!("Its addresses go too, with the {n} you set."),
        };
        let mut lines = wrapped(&question, width, Style::new().fg(AMBER).bold());
        lines.push(Line::default());
        lines.extend(wrapped(
            &format!("{addresses} Your transcripts stay in History."),
            width,
            look::text(),
        ));
        lines
    }

    fn name(&self, width: usize) -> Vec<Line<'static>> {
        let mut lines = wrapped(&name_of(&self.podcast), width, look::text().bold());
        // It can be as long as anyone likes.
        lines.truncate(3);
        lines
    }

    /// What a row is set to.
    fn value(&self, row: Row, room: usize) -> String {
        let wide = textwrap::core::display_width;
        let count = |n: usize| match n {
            0 => "None".to_string(),
            n => n.to_string(),
        };
        let podcast = &self.podcast;
        match row {
            Row::Address => podcast.now.first().map_or("Not known".into(), |s| {
                let shown = links::shown(&s.url, s.whose == Whose::You);
                // Its site says most, if there's no room for all of it.
                let site = shown.split('/').next().unwrap_or_default().to_string();
                let fits = if wide(&shown) <= room { shown } else { site };
                cut(&fits, room)
            }),
            Row::Others => count(podcast.now.len().saturating_sub(1)),
            Row::Earlier => count(podcast.earlier.len()),
            Row::Use => if podcast.on { "On" } else { "Off" }.into(),
            Row::Test | Row::Again | Row::Forget => String::new(),
        }
    }

    /// The rows, and which line the chosen one is.
    fn rows(&self, width: usize) -> (Vec<Line<'static>>, usize) {
        let quiet = Style::new().fg(look::quiet());
        let lit = Style::new().fg(green()).bold();
        let muted = Style::new().fg(MUTED);
        let mut lines = Vec::new();
        let mut at = 0;
        for (i, row) in Row::ALL.into_iter().enumerate() {
            let chosen = i == self.chosen;
            if let Some(name) = row.heading() {
                if !lines.is_empty() {
                    lines.push(Line::default());
                }
                lines.push(Line::from(vec![
                    Span::raw("  "),
                    Span::styled("─ ", quiet),
                    Span::styled(name, look::text()),
                    Span::raw(" "),
                    Span::styled("─".repeat(width.saturating_sub(name.len() + 6)), quiet),
                ]));
            }
            if row == Row::Forget {
                lines.push(Line::default());
            }
            if chosen {
                at = lines.len();
            }
            if row == Row::Forget {
                let style = if chosen { lit } else { Style::new().fg(LINK) };
                let name = format!("› {}", row.name());
                lines.push(whole(
                    vec![marker(chosen), Span::raw("  "), Span::styled(name, style)],
                    chosen,
                    width,
                ));
                continue;
            }
            let room = width.saturating_sub(4 + row.name().len() + 4);
            let value = self.value(row, room);
            let right: Vec<Span> = if chosen && row == Row::Use {
                vec![
                    Span::styled("‹  ", muted),
                    Span::styled(value, lit),
                    Span::styled("  › ", muted),
                ]
            } else {
                vec![Span::styled(format!("{value} "), muted)]
            };
            let used = 4 + row.name().len() + right.iter().map(Span::width).sum::<usize>();
            let style = if chosen { lit } else { look::text() };
            let mut spans = vec![
                marker(chosen),
                Span::raw("   "),
                Span::styled(row.name(), style),
                Span::raw(" ".repeat(width.saturating_sub(used + 1))),
            ];
            spans.extend(right);
            lines.push(whole(spans, chosen, width));
        }
        (lines, at)
    }
}

/// How things are with a podcast, as its page says: what about, and that.
pub fn facts(podcast: &Podcast, today: Option<Day>) -> Vec<(&'static str, String)> {
    let page = Page::new(podcast.clone(), today);
    let said = |mut fact: Fact| (fact.about, fact.forms.swap_remove(0));
    page.facts().into_iter().map(said).collect()
}

/// Whether the address someone set has stopped answering, while Apple's works:
/// twice in a row, as once may be nothing.
fn stopped(podcast: &Podcast) -> bool {
    let first = podcast.now.first();
    let works = |s: &Source| s.whose == Whose::Apple && s.failures == 0 && s.worked.is_some();
    first.is_some_and(|s| s.whose == Whose::You && s.failures >= publisher::FAILING)
        && podcast.now.iter().any(works)
}

/// " since 3 Dec": when an address that doesn't answer last did.
fn since(source: &Source, today: Option<Day>) -> String {
    let day = source.worked.or(source.since).map(|when| when.day);
    day.map_or(String::new(), |day| {
        let day = today.map_or_else(|| day.written(), |today| day.short(today));
        format!(" since {day}")
    })
}

/// Test one address of a podcast's.
pub fn test(
    terminal: &mut DefaultTerminal,
    podcasts: &Podcasts,
    podcast: &Podcast,
    which: &Source,
) -> Result<Left> {
    Ok(check(terminal, podcasts, podcast, Some(which), true, None)?.0)
}

/// Test a podcast, or look for its address again, and note what's found out.
/// With how it was left goes why something chosen there couldn't be done.
fn check(
    terminal: &mut DefaultTerminal,
    podcasts: &Podcasts,
    podcast: &Podcast,
    which: Option<&Source>,
    test: bool,
    today: Option<Day>,
) -> Result<(Left, Option<String>)> {
    let site = |s: &Source| links::shown(&s.url, s.whose == Whose::You);
    let site = which.or(podcast.now.first()).map(site);
    let above = checking::titled(name_of(podcast), site.unwrap_or_default());
    let checking = Checking {
        label: if test { "TEST" } else { "LOOK AGAIN" },
        above: &above,
        headings: Some(match test {
            true => ("TESTING", "TEST FINISHED"),
            false => ("LOOKING", "LOOKED"),
        }),
        steps: match test {
            true => publisher::TEST,
            false if podcast.now.first().is_some_and(|s| s.whose == Whose::You) => {
                publisher::LOOK_AGAIN_FROM_YOURS
            }
            false => publisher::LOOK_AGAIN,
        },
        note: match test {
            true => "No address is changed by a test.",
            false => "Nothing is changed unless Apple has a new address that works.",
        },
    };
    let (_, closed) = checking.run(
        terminal,
        |say, ask| match test {
            true => {
                let (verdict, heard) = publisher::test(podcast, which, say, ask);
                Looked {
                    verdict,
                    heard,
                    offer: None,
                }
            }
            false => publisher::look_again(podcast, say, ask),
        },
        |looked| {
            let now = podcasts::now();
            let kept = cleanup::deliver(|| podcasts.note_asked(podcast.show, &looked.heard, now));
            match (kept, looked.offer) {
                (Err(e), _) => Verdict::Look(format!("Couldn't keep what was found: {e}.")).into(),
                (Ok(()), Some(listed)) => {
                    offer(podcast, looked.heard.apple.as_deref(), listed, today)
                }
                (Ok(()), None) => looked.verdict.clone().into(),
            }
        },
    )?;
    Ok(match closed {
        Closed::Quit => (Left::Quit, None),
        Closed::Back => (Left::Done, None),
        // Only the offer has a key.
        Closed::With(_) => {
            let change = || podcasts.change(podcast.show, Change::UseApples);
            let trouble = cleanup::deliver(change).err();
            let trouble = trouble.map(|e| format!("Couldn't change that: {e}."));
            (Left::Done, trouble)
        }
    })
}

/// Yours has stopped answering and Apple's hasn't, so there's a choice.
fn offer(podcast: &Podcast, apples: Option<&str>, listed: usize, today: Option<Day>) -> Ending {
    let name = name_of(podcast);
    let mine = podcast.now.first();
    let yours = mine.map_or(String::new(), |s| links::shown(&s.url, true));
    let since = mine.map_or(String::new(), |s| since(s, today));
    let apples = links::shown(apples.unwrap_or_default(), false);
    let listed = match listed {
        0 => "works, with no transcripts listed".into(),
        1 => "works, 1 transcript listed".into(),
        n => format!("works, {} transcripts listed", text::thousands(n)),
    };
    let page = move |width: usize| {
        let row = |about: &str, words: &str, style: Style| {
            Line::from(vec![
                Span::styled(format!("  {about:<8}"), Style::new().fg(look::faint())),
                Span::styled(cut(words, width.saturating_sub(10)), style),
            ])
        };
        let plain = |words: &str, style| {
            let lines = textwrap::wrap(words, width).into_iter();
            let lines = lines.map(|l| Line::styled(l.into_owned(), style));
            lines.collect::<Vec<_>>()
        };
        let muted = Style::new().fg(MUTED);
        let label = Span::styled(" FOUND A NEW ADDRESS ", look::label_style());
        let mut lines = vec![
            Line::styled(cut(&name, width), look::text().bold()),
            Line::default(),
            Line::from(label),
            Line::default(),
        ];
        let said = "The address you set has stopped answering. Apple Podcasts lists this one:";
        lines.extend(plain(said, look::text()));
        lines.extend([
            Line::default(),
            row("Yours", &yours, muted),
            row(
                "",
                &format!("{CROSS} no answer{since}"),
                Style::new().fg(AMBER),
            ),
            row("Apple", &apples, look::text()),
            row("", &format!("{TICK} {listed}"), Style::new().fg(green())),
            Line::default(),
        ]);
        let safe = "Yours is still saved, and won't be replaced unless you say so.";
        lines.extend(plain(safe, muted));
        lines
    };
    Ending {
        verdict: Verdict::Look(String::new()),
        more: "",
        keys: &[(KeyCode::Enter, "Use the new one")],
        esc: "Keep mine",
        page: Some(Box::new(page)),
    }
}

/// A row with its band, if it's chosen, all the way across.
fn whole(mut spans: Vec<Span<'static>>, chosen: bool, width: usize) -> Line<'static> {
    let used: usize = spans.iter().map(Span::width).sum();
    spans.push(Span::raw(" ".repeat(width.saturating_sub(used + 1))));
    banded(spans, chosen)
}

fn wrapped(words: &str, width: usize, style: Style) -> Vec<Line<'static>> {
    textwrap::wrap(words, width.saturating_sub(2).max(8))
        .into_iter()
        .map(|l| Line::styled(format!(" {l}"), style))
        .collect()
}

/// A language's name, or its code if it's not one of those most podcasts are
/// in.
fn language(code: &str) -> String {
    let name = match base_lang(code).as_str() {
        "en" => "English",
        "es" => "Spanish",
        "pt" => "Portuguese",
        "de" => "German",
        "fr" => "French",
        "it" => "Italian",
        "id" => "Indonesian",
        "ja" => "Japanese",
        "sv" => "Swedish",
        "nl" => "Dutch",
        _ => code,
    };
    name.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::tests::put;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use tempfile::TempDir;

    fn shown(page: &Page, w: u16, h: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| page.draw(f)).unwrap();
        let buf = term.backend().buffer();
        let row = |y| -> String { (0..w).map(|x| buf[(x, y)].symbol()).collect() };
        (0..h).map(row).collect::<Vec<_>>().join("\n")
    }

    fn two() -> (TempDir, Podcasts, Page) {
        let dir = tempfile::tempdir().unwrap();
        let podcasts = Podcasts::fixed(Some(dir.path().join("podcasts.db")), true);
        put(&podcasts, 1, "Darknet Diaries", 0, Some(179), 0);
        put(&podcasts, 2, "Harbour Lights Radio", 0, Some(0), 0);
        let page = Page::new(podcasts.one(1).unwrap(), podcasts.today());
        (dir, podcasts, page)
    }

    fn when(day: u32, hour: u32) -> When {
        When::read(&format!("2026-12-{day:02} {hour:02}:12")).unwrap()
    }

    /// What's said of it, as "✓ Working, today 09:12".
    fn said(podcast: Podcast, about: &str) -> String {
        let page = Page::new(podcast, Some(when(28, 0).day));
        let facts = page.facts();
        let fact = facts.iter().find(|f| f.about == about);
        fact.map_or(String::new(), |fact| {
            let mark = match fact.mark {
                Mark::Good => "✓ ",
                Mark::Look => "! ",
                Mark::Bad => "× ",
                Mark::Plain => "",
            };
            format!("{mark}{}", fact.forms[0])
        })
    }

    #[test]
    fn each_fact_is_said_as_designed() {
        let (_dir, podcasts, _) = two();
        let good = Podcast {
            last: Some((when(28, 9), "passed".into())),
            ..podcasts.one(1).unwrap()
        };
        let source = Source {
            tried: Some(when(28, 9)),
            worked: Some(when(28, 9)),
            since: Some(when(1, 8)),
            ..good.now[0].clone()
        };
        let with = |source: Source| Podcast {
            now: vec![source],
            ..good.clone()
        };
        let last = |day, how: &str| Podcast {
            last: Some((when(day, 14), how.into())),
            ..good.clone()
        };
        let failing = Source {
            failures: 1,
            worked: Some(when(3, 8)),
            ..source.clone()
        };
        let never = Source {
            worked: None,
            ..failing.clone()
        };
        let yours = |confirmed| Source {
            whose: Whose::You,
            confirmed,
            ..source.clone()
        };
        let nowhere = Podcast {
            now: vec![],
            ..good.clone()
        };
        let counts = |listed, episodes| Podcast {
            listed,
            episodes,
            ..good.clone()
        };
        let spoken = |code: &str| Podcast {
            language: Some(code.into()),
            ..good.clone()
        };
        let untried = Source {
            tried: None,
            ..source.clone()
        };
        for (podcast, about, is) in [
            (good.clone(), "Transcripts", "179 of 185 episodes list one"),
            (
                counts(Some(2953), Some(3012)),
                "Transcripts",
                "2,953 of 3,012 episodes list one",
            ),
            (counts(Some(0), Some(185)), "Transcripts", "None listed"),
            (counts(None, None), "Transcripts", "Not checked"),
            (
                good.clone(),
                "Last used",
                "✓ Passed its checks, today 09:12",
            ),
            (
                last(22, "incomplete"),
                "Last used",
                "! Incomplete, Tue 14:12",
            ),
            (
                last(1, "couldn't check"),
                "Last used",
                "! Couldn't check, 1 Dec 14:12",
            ),
            (
                last(27, "none"),
                "Last used",
                "None for that episode, Sun 14:12",
            ),
            (
                Podcast {
                    last: None,
                    ..good.clone()
                },
                "Last used",
                "Not used yet",
            ),
            (
                with(source.clone()),
                "Feed",
                "✓ Working, checked today 09:12",
            ),
            (with(failing), "Feed", "× No answer since 3 Dec"),
            (with(never), "Feed", "× No answer since 1 Dec"),
            (with(untried), "Feed", "Not checked"),
            (nowhere.clone(), "Feed", "× Apple doesn't say where it is"),
            (nowhere, "Address", ""),
            (good.clone(), "Address", "✓ Confirmed by Apple Podcasts"),
            (with(yours(true)), "Address", "✓ Set by you, confirmed"),
            (with(yours(false)), "Address", "! Set by you, not confirmed"),
            (good.clone(), "Language", "English"),
            (spoken("pt-BR"), "Language", "Portuguese"),
            (spoken("cy"), "Language", "cy"),
            (
                Podcast {
                    language: None,
                    ..good.clone()
                },
                "Language",
                "",
            ),
        ] {
            assert_eq!(said(podcast, about), is);
        }
    }

    #[test]
    fn it_is_all_there_on_a_phone_and_on_a_mac() {
        let (_dir, _, page) = two();
        let wide = shown(&page, 100, 34);
        assert!(
            wide.contains("✓ Working, checked today ") || cfg!(windows),
            "{wide}"
        );
        for (w, h) in [(59, 34), (100, 34), (59, 20)] {
            let shown = shown(&page, w, h);
            for words in [
                "PODCAST",
                "Darknet Diaries",
                "179 of 185 episodes list one",
                "Passed its checks",
                "Working,",
                "Confirmed by Apple Podcasts",
                "English",
                "Feed address",
                "Use its transcripts",
                "Test it now",
                "Look for the address again",
                "› Forget this podcast",
                "Esc  Back",
            ] {
                assert!(shown.contains(words), "{words}: {shown}");
            }
        }
        for w in [1, 8, 20, 59, 120] {
            for h in [1, 3, 6, 10, 16, 40] {
                shown(&page, w, h);
            }
        }
    }

    fn choose(page: &mut Page, row: Row) {
        page.chosen = Row::ALL.iter().position(|r| *r == row).unwrap();
    }

    #[test]
    fn where_to_look_is_said_and_opened() {
        let (_dir, podcasts, mut page) = two();
        let shown_there = shown(&page, 100, 34);
        for words in [
            "Where to look",
            "feeds.good1.com/1.xml",
            "Earlier addresses",
        ] {
            assert!(shown_there.contains(words), "{words}: {shown_there}");
        }
        for (row, keys) in [
            (Row::Address, "⏎  Change"),
            (Row::Others, "⏎  Open"),
            (Row::Earlier, "⏎  Open"),
            (Row::Test, "⏎  Test"),
            (Row::Again, "⏎  Look"),
        ] {
            choose(&mut page, row);
            assert!(
                shown(&page, 59, 34).contains(keys) || cfg!(windows),
                "{row:?}"
            );
            assert_eq!(page.key(&KeyCode::Enter.into(), &podcasts), None);
            assert_eq!(page.doing.take(), Some(row));
        }
        // Only its site, if that's all there's room for; and never a code.
        page.podcast.now[0].url =
            "https://mine.com/private/8f3k2j5h6g7d/a-long-way-from-anywhere.xml?token=CODE".into();
        page.podcast.now[0].whose = Whose::You;
        for (w, says) in [
            (59, "mine.com "),
            (100, "mine.com/private/…/a-long-way-from-anywhere.xml?… "),
        ] {
            let shown = shown(&page, w, 34);
            assert!(shown.contains(says), "{shown}");
            assert!(!shown.contains("CODE") && !shown.contains("8f3k2j5h6g7d"));
        }
        page.podcast.now.clear();
        assert!(shown(&page, 59, 34).contains("Not known"));
    }

    /// However short it is, what's chosen can be seen.
    #[test]
    fn the_one_that_is_chosen_stays_in_sight() {
        let (_dir, _, mut page) = two();
        for h in 5..40 {
            for row in Row::ALL {
                choose(&mut page, row);
                let shown = shown(&page, 59, h);
                let there = shown
                    .lines()
                    .any(|l| l.contains('▌') && l.contains(row.name()));
                assert!(there, "{h} {row:?}: {shown}");
            }
        }
    }

    /// Yours first, after it's failed so many times in a row.
    fn failing(times: usize) -> (TempDir, Podcasts, Page) {
        let (dir, podcasts, _) = two();
        const MINE: &str = "https://mine.com/feed?token=CODE";
        let url = MINE.to_string();
        let mine = Change::First {
            url,
            confirmed: false,
        };
        podcasts.change(1, mine).unwrap();
        let heard = podcasts::Heard {
            country: "gb".into(),
            feeds: vec![(MINE.into(), None); times],
            ..podcasts::Heard::default()
        };
        podcasts.note_asked(1, &heard, podcasts::now()).unwrap();
        let page = Page::new(podcasts.one(1).unwrap(), podcasts.today());
        (dir, podcasts, page)
    }

    #[test]
    fn switching_is_offered_after_two_failures_and_not_one() {
        for (times, row, says) in [
            (0, Row::Address, "Not checked"),
            (1, Row::Address, "No answer since today"),
            (
                2,
                Row::Again,
                "Yours: no answer since today. Apple's works.",
            ),
        ] {
            let (_dir, _, page) = failing(times);
            assert_eq!(page.row(), row, "{times}");
            let shown = shown(&page, 100, 34);
            assert!(shown.contains(says), "{shown}");
        }
        // The rest of it goes if there isn't room.
        let (_dir, podcasts, page) = failing(2);
        assert!(shown(&page, 59, 34).contains("Yours: no answer. Apple's works."));
        // If Apple's doesn't either, there's nothing to go to.
        let heard = podcasts::Heard {
            country: "gb".into(),
            feeds: vec![("https://feeds.good1.com/1.xml".into(), None)],
            ..podcasts::Heard::default()
        };
        podcasts.note_asked(1, &heard, podcasts::now()).unwrap();
        let page = Page::new(podcasts.one(1).unwrap(), podcasts.today());
        assert_eq!(page.row(), Row::Address);
    }

    #[test]
    fn the_offer_says_what_would_change() {
        let (_dir, podcasts, page) = failing(2);
        let apples = Some("https://feeds.good.com/new.xml");
        let ending = offer(&page.podcast, apples, 96, podcasts.today());
        for width in [55, 96] {
            let lines = ending.page.as_ref().unwrap()(width);
            let said = lines.iter().map(ToString::to_string);
            let said = said.collect::<Vec<_>>().join("\n");
            for words in [
                "Darknet Diaries",
                "FOUND A NEW ADDRESS",
                "Yours   mine.com/feed?…",
                "no answer since today",
                "Apple   feeds.good.com/new.xml",
                "works, 96 transcripts listed",
                "Yours is still saved",
            ] {
                assert!(said.contains(words), "{words}: {said}");
            }
            assert!(!said.contains("CODE"));
        }
        assert_eq!((ending.keys.len(), ending.esc), (1, "Keep mine"));
    }

    #[test]
    fn turning_it_off_makes_it_yours() {
        let (_dir, podcasts, mut page) = two();
        choose(&mut page, Row::Use);
        page.key(&KeyCode::Right.into(), &podcasts);
        assert!(shown(&page, 59, 34).contains("‹  Off  ›"));
        let kept = podcasts.one(1).unwrap();
        assert!(!kept.on && kept.yours);
        // So it stays when the rest are forgotten.
        assert_eq!(podcasts.forget_used().unwrap(), 1);
        assert_eq!(podcasts.kept().unwrap().len(), 1);
        page.key(&KeyCode::Enter.into(), &podcasts);
        assert!(podcasts.one(1).unwrap().on);
        // One that's been forgotten elsewhere can't be.
        podcasts.forget(1).unwrap();
        page.key(&KeyCode::Right.into(), &podcasts);
        let shown = shown(&page, 100, 34);
        assert!(
            shown.contains("Couldn't change that: it isn't remembered any more."),
            "{shown}"
        );
    }

    #[test]
    fn forgetting_asks_first() {
        let (_dir, podcasts, mut page) = two();
        page.key(&KeyCode::End.into(), &podcasts);
        page.key(&KeyCode::Enter.into(), &podcasts);
        let asked = shown(&page, 100, 34);
        assert!(asked.contains("Forget Darknet Diaries?"), "{asked}");
        assert!(asked.contains("Its addresses go too. Your transcripts stay in History."));
        assert!(asked.contains("Esc  Keep it"));
        assert_eq!(page.key(&KeyCode::Esc.into(), &podcasts), None);
        assert!(podcasts.one(1).is_some());
        page.key(&KeyCode::Enter.into(), &podcasts);
        assert_eq!(
            page.key(&KeyCode::Enter.into(), &podcasts),
            Some(Left::Done)
        );
        assert_eq!(podcasts.one(1), None);
        assert_eq!(podcasts.kept().unwrap().len(), 1);
        // It says so when some are yours.
        let mut yours = podcasts.one(2).unwrap();
        yours.now[0].whose = Whose::You;
        let mut page = Page::new(yours.clone(), None);
        page.forgetting = true;
        assert!(shown(&page, 100, 34).contains("Its addresses go too, with the one you set."));
        yours.earlier = yours.now.clone();
        page.podcast = yours;
        assert!(shown(&page, 100, 34).contains("Its addresses go too, with the 2 you set."));
    }
}
