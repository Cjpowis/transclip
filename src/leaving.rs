//! Leaving: green code rains down the full screen. The app turns green, then
//! to green blocks just ahead of it, which fade as it comes down.
//!
//! What's under the full screen comes up behind it. A line of that starts as
//! code, and is more and more like itself until it is, so the further down the
//! rain has got, the more of what's above can be read. The prompt is the last
//! line of it.
//!
//! tmux can say what's there. Other terminals say no more than which row the
//! prompt is on, and that only before the full screen opens. So there it's
//! code down to that row, which never does turn into anything, and what's
//! under it is back all at once when the full screen closes, with a moment of
//! code where the prompt is about to be.
//!
//! It goes by the clock, so a slow connection gets fewer frames, not a longer
//! wait. Only what changes is written, and nothing is ever cleared to be drawn
//! again. Typing ends it at once, and what's typed is left for the shell.

use std::ffi::OsStr;
use std::io::{Write, stdout};
use std::ops::{Range, RangeInclusive};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use ratatui::DefaultTerminal;
use ratatui::backend::{Backend, IntoCrossterm};
use ratatui::buffer::{Buffer, Cell};
use ratatui::crossterm::cursor::{MoveTo, MoveToColumn};
use ratatui::crossterm::queue;
use ratatui::crossterm::style::{ContentStyle, PrintStyledContent};
use ratatui::crossterm::terminal::{Clear, ClearType, size};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;

use crate::{cleanup, look};

/// In milliseconds: the last column of code starts, and the code reaches the
/// bottom.
const LATEST: f32 = 400.0;
const FALL: f32 = 950.0;
/// The last line under it is itself, or sooner if the lines are guesses, which
/// never are. This long after that it closes. With nothing to write, it closes
/// at `BARE`.
const WRITTEN: f32 = 1400.0;
const GUESSED: f32 = 1200.0;
const HOLD: f32 = 100.0;
const BARE: f32 = 1120.0;
/// The app is all green in this long. It turns into blocks no sooner than
/// this before the code gets to it, and they've faded this long after.
const GREEN: f32 = 80.0;
const BLOCKS: f32 = 300.0;
const FADE: f32 = 280.0;
/// A line under it goes from code to itself in this long, and the next no
/// later than this after it. Meanwhile its code changes this often, is more
/// like it for the last of that, and each letter's lit up as it settles.
const SETTLE: f32 = 450.0;
const APART: f32 = 40.0;
const CHANGES: f32 = 70.0;
const LIKE: f32 = 180.0;
const LIT: f32 = 80.0;
/// Code where the prompt is about to be, if it couldn't be written.
const CODE: f32 = 160.0;

/// Between frames.
const FRAME: Duration = Duration::from_millis(16);

/// What it rains, with the half-width katakana from ｱ to ﾝ.
const MARKS: &[u8] = b"0123456789:=*+<>";
const KATAKANA: RangeInclusive<u32> = 0xFF71..=0xFF9D;

/// How many columns of code stand for the prompt, where it isn't known.
const PROMPT: usize = 12;

/// Set once the rain has run its course: the prompt, if it was written.
static FELL: Mutex<Option<Vec<Cell>>> = Mutex::new(None);

/// Close the full screen, raining it away. `after`: what's about to be
/// printed under it.
pub fn close_screen(terminal: &mut DefaultTerminal, after: &str) {
    // Not tried on Windows' consoles.
    if !cfg!(windows)
        && let Some(prompt) = rain(terminal, after)
    {
        *FELL.lock().unwrap_or_else(PoisonError::into_inner) = Some(prompt);
    }
    cleanup::close_screen();
}

/// The prompt that was typed at (empty if it isn't known), once it's all
/// fallen. None if it was cut short.
fn rain(terminal: &mut DefaultTerminal, after: &str) -> Option<Vec<Cell>> {
    let size = terminal.size().ok()?;
    // Before anything else: a scroll during it would be typed at the shell.
    cleanup::on_screen(cleanup::stop_listening);
    let (width, height) = (size.width.into(), size.height.into());
    let seed = std::process::id();
    let under = Under::now(width, height, after);
    let told = under.is_some();
    let under = under.or_else(|| {
        // Unless the terminal has changed size, which moves what's in it.
        let row = cleanup::opened_from().filter(|row| row.of == size.into())?;
        Some(Under::guessed(seed, row.y.into(), after, (width, height)))
    });
    let ink = Ink::now();
    let app = cleanup::last_drawn();
    let rain = Rain::new(seed, height, app, under, ink);
    let mut shown = vec![None; width * height];
    let whole = each_frame(rain.ends, |ms| {
        let screen = terminal.backend_mut();
        screen.draw(rain.changes(&mut shown, width, ms).into_iter())?;
        Backend::flush(screen)?;
        Ok(screen.size()? == size)
    });
    if !told {
        let _ = cleanup::on_screen(wipe);
    }
    whole.then(|| rain.under.map_or(Vec::new(), |under| under.prompt))
}

/// Empty the full screen, as not every terminal has another to go back to:
/// mosh doesn't, and code would be left on it. A row at a time, as all of it at
/// once can go in the scrollback. It's sent with the closing, so that it isn't
/// seen empty. In tmux it could be, so not there if it said what it goes back
/// to, which is on the screen by then.
fn wipe() -> std::io::Result<()> {
    // Not what it was as this began: changing it ends the rain.
    let (_, rows) = size()?;
    let mut out = stdout().lock();
    for y in 0..rows {
        queue!(out, MoveTo(0, y), Clear(ClearType::UntilNewLine))?;
    }
    queue!(out, MoveTo(0, 0))
}

/// Put the prompt that was written on the row the cursor's on, or else code
/// for a moment, if the rain fell. The last thing before the program ends: the
/// shell's own goes on this row.
pub fn leave_prompt() {
    let fell = FELL.lock().unwrap_or_else(PoisonError::into_inner).take();
    let (Some(prompt), Ok(started)) = (fell, size()) else {
        return;
    };
    // These write over the whole row as they put their prompt there, so it
    // doesn't blink. Others might leave the end of a longer one showing.
    let shell = std::env::var_os("SHELL").unwrap_or_default();
    let shell = Path::new(&shell).file_name().and_then(OsStr::to_str);
    let stays = matches!(shell, Some("zsh" | "fish"));
    if typed() || !(prompt.is_empty() || stays) || !cleanup::take_row() {
        return;
    }
    if prompt.is_empty() {
        // The last column is left alone, or the terminal may start a new row.
        let columns = PROMPT.min(usize::from(started.0).saturating_sub(1));
        let (seed, ink) = (std::process::id(), Ink::now());
        each_frame(CODE, |ms| {
            write_row(&code_row(seed, &ink, columns, ms))?;
            Ok(size()? == started)
        });
        cleanup::give_row_back(false);
    } else {
        let written = cleanup::on_screen(|| write_row(&prompt));
        cleanup::give_row_back(written.is_ok());
    }
}

/// Letters that go on changing, some of them lit up.
fn code_row(seed: u32, ink: &Ink, columns: usize, ms: f32) -> Vec<Cell> {
    let cell = |x| {
        let step = (ms / CHANGES * 2.0) as u32;
        let mut cell = Cell::default();
        cell.set_char(like(Some("a"), chance(seed, x, 0, 20 + step)).unwrap_or('a'));
        if chance(seed, x, 1, 20 + step) < 0.3 {
            cell.set_fg(ink.lit(1.0)).modifier = Modifier::BOLD;
        }
        cell
    };
    (0..columns).map(cell).collect()
}

/// From the start of the row the cursor's on.
fn write_row(cells: &[Cell]) -> std::io::Result<()> {
    let mut out = stdout().lock();
    queue!(out, MoveToColumn(0))?;
    for cell in cells {
        let mut style = cell.style();
        style.underline_color = None;
        let style: ContentStyle = style.into_crossterm();
        queue!(out, PrintStyledContent(style.apply(cell.symbol())))?;
    }
    out.flush()
}

/// Draw each frame, given how far into it this is, until `end`. Whether it got
/// there: not if something's typed, or it can't be drawn or says to stop.
fn each_frame(end: f32, mut draw: impl FnMut(f32) -> std::io::Result<bool>) -> bool {
    let began = Instant::now();
    loop {
        let frame = Instant::now();
        let ms = began.elapsed().as_secs_f32() * 1000.0;
        if ms >= end {
            return true;
        }
        // Taking turns with stopping, which puts the terminal back.
        if typed() || !cleanup::on_screen(|| draw(ms)).unwrap_or(false) {
            return false;
        }
        std::thread::sleep(FRAME.saturating_sub(frame.elapsed()));
    }
}

/// Whether something typed is waiting. It isn't read, so the shell gets it.
fn typed() -> bool {
    #[cfg(unix)]
    {
        let mut waiting: libc::c_int = 0;
        // SAFETY: it's given room for the number it writes.
        let asked = unsafe { libc::ioctl(libc::STDIN_FILENO, libc::FIONREAD, &raw mut waiting) };
        asked == 0 && waiting > 0
    }
    #[cfg(not(unix))]
    false
}

/// A number from 0 up to 1 that looks random, and is the same each time for
/// the same place and use.
fn chance(seed: u32, x: usize, y: usize, what: u32) -> f32 {
    let mut n = seed
        ^ (x as u32).wrapping_mul(0x9E37_79B1)
        ^ (y as u32).wrapping_mul(0x85EB_CA77)
        ^ what.wrapping_mul(0xC2B2_AE3D);
    for by in [0x2C1B_3C6D, 0x297A_2D39] {
        n = (n ^ (n >> 15)).wrapping_mul(by);
    }
    ((n ^ (n >> 15)) >> 8) as f32 / (1 << 24) as f32
}

fn letter(seed: u32, x: usize, y: usize, what: u32) -> char {
    let katakana = KATAKANA.end() - KATAKANA.start() + 1;
    let all = katakana + MARKS.len() as u32;
    let n = (chance(seed, x, y, what) * all as f32) as u32;
    match n.checked_sub(katakana) {
        Some(mark) => char::from(MARKS[mark as usize]),
        None => char::from_u32(KATAKANA.start() + n).unwrap_or('0'),
    }
}

type Rgb = [f32; 3];

/// `t` of the way from `a` to `b`.
fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t.clamp(0.0, 1.0))
}

fn colour([r, g, b]: Rgb) -> Color {
    Color::Rgb(r.round() as u8, g.round() as u8, b.round() as u8)
}

fn rgb(colour: Color) -> Option<Rgb> {
    match colour {
        Color::Rgb(r, g, b) => Some([r, g, b].map(f32::from)),
        _ => None,
    }
}

/// The green the app turns: softer than the accent, as the text of a green
/// terminal is.
const SOFT: Rgb = [143.0, 214.0, 189.0];

/// Its colours: the accent, a softer one, the brightest it gets, and what it
/// fades into.
struct Ink {
    accent: Rgb,
    soft: Rgb,
    bright: Rgb,
    ground: Rgb,
}

impl Ink {
    fn now() -> Ink {
        const GREEN: Rgb = [80.0, 200.0, 120.0];
        let accent = rgb(look::green()).unwrap_or(GREEN);
        if look::light() {
            return Ink {
                accent,
                soft: accent,
                bright: [21.0, 24.0, 36.0],
                ground: [255.0; 3],
            };
        }
        let bright = [242.0, 255.0, 246.0];
        Ink {
            accent,
            soft: match accent {
                GREEN => SOFT,
                // Options says another colour.
                _ => mix(accent, bright, 0.36),
            },
            bright,
            ground: [15.0, 18.0, 27.0],
        }
    }

    fn lit(&self, t: f32) -> Color {
        colour(mix(self.accent, self.bright, t))
    }

    fn faded(&self, t: f32) -> Color {
        colour(mix(self.accent, self.ground, t))
    }

    /// The app once it has turned green: what's nothing but a dark band is
    /// left out, and a label is green behind.
    fn turn(&self, mut app: Buffer) -> Buffer {
        for cell in &mut app.content {
            // A link is its letter, with the address round it.
            let letter = cells(cell.symbol(), usize::MAX).pop().and_then(|mut row| {
                row.truncate(1);
                row.pop()
            });
            let label = rgb(cell.bg).is_some_and(|bg| {
                let apart = |i: usize| (bg[i] - self.ground[i]).abs();
                (0..3).any(|i| apart(i) > 90.0)
            });
            let (fg, bg) = match label {
                true => (colour(self.ground), colour(self.soft)),
                false => (colour(self.soft), Color::Reset),
            };
            let modifier = cell.modifier;
            *cell = letter.unwrap_or_default();
            if label || cell.symbol() != " " {
                cell.set_fg(fg).set_bg(bg).modifier = modifier;
            }
        }
        app
    }
}

struct Rain {
    seed: u32,
    height: usize,
    /// How long it lasts.
    ends: f32,
    /// What's on the screen as it starts, once it has turned green.
    app: Option<Buffer>,
    /// What it turns into, if that's known.
    under: Option<Under>,
    ink: Ink,
}

impl Rain {
    fn new(seed: u32, height: usize, app: Option<Buffer>, under: Option<Under>, ink: Ink) -> Rain {
        Rain {
            seed,
            height,
            ends: under.as_ref().map_or(BARE, |under| under.written + HOLD),
            app: app.map(|app| ink.turn(app)),
            under,
            ink,
        }
    }

    /// What's changed `ms` into it since it looked like `shown`, `width`
    /// columns wide, which is brought up to date.
    fn changes<'a>(
        &self,
        shown: &'a mut [Option<Cell>],
        width: usize,
        ms: f32,
    ) -> Vec<(u16, u16, &'a Cell)> {
        let mut changed = Vec::new();
        for (i, was) in shown.iter_mut().enumerate() {
            let (x, y) = (i % width, i / width);
            let cell = self.cell(x, y, ms);
            if cell.is_some() && cell != *was {
                *was = cell;
                changed.extend(was.as_ref().map(|cell| (x as u16, y as u16, cell)));
            }
        }
        // All of one colour together: it's only sent when it changes, and
        // it's most of what is.
        let mut styles = Vec::new();
        changed.sort_by_cached_key(|(.., cell)| {
            let style = cell.style();
            let known = styles.iter().position(|known| *known == style);
            known.unwrap_or_else(|| {
                styles.push(style);
                styles.len() - 1
            })
        });
        changed
    }

    fn chance(&self, x: usize, y: usize, what: u32) -> f32 {
        chance(self.seed, x, y, what)
    }

    /// When the code gets here, and how long it takes over a row. Each column
    /// starts when it likes and falls at a speed of its own.
    fn arrives(&self, x: usize, y: usize) -> (f32, f32) {
        let from = self.chance(x, 0, 1) * LATEST;
        let by = FALL * (1.0 - 0.25 * self.chance(x, 0, 2));
        let row = (by - from) / self.height as f32;
        (from + y as f32 * row, row)
    }

    /// What's here `ms` into it. None while the app still shows as it was.
    fn cell(&self, x: usize, y: usize, ms: f32) -> Option<Cell> {
        let (arrives, row) = self.arrives(x, y);
        let age = ms - arrives;
        let app = self.app.as_ref().and_then(|app| {
            let cell = app.cell((x as u16, y as u16));
            cell.filter(|cell| **cell != Cell::default())
        });
        if age < 0.0 {
            let turned = ms >= GREEN * y as f32 / self.height as f32;
            let app = app.filter(|_| turned)?;
            // How far off the code is, from 1 as this turns into a block.
            let off = -age / (BLOCKS * (0.3 + 0.7 * self.chance(x, y, 5)));
            return Some(match off {
                1.0.. => app.clone(),
                0.4.. => block(app, 0, colour(mix(self.ink.soft, self.ink.accent, 0.5))),
                _ => block(app, 1, self.ink.faded(0.0)),
            });
        }

        // Two columns in three are a stream of code. In the rest the blocks
        // fade away.
        let stream = self.chance(x, 0, 4) < 0.66;
        // How long its first letter's the brightest: until the next row's is,
        // but not for long where there are few of them.
        let first = row.min(40.0);
        if stream && age < first * 2.2 {
            let (step, lit) = if age < first { (0, 1.0) } else { (1, 0.5) };
            let mut cell = self.code(x, y, step, None, self.ink.lit(lit));
            cell.modifier = Modifier::BOLD;
            return Some(cell);
        }
        let under = self.under.as_ref().and_then(|under| under.cell(x, y));
        // It's all gone before the end.
        let left = self.ends - 40.0 - arrives;
        let fade = match under {
            Some(_) => FADE * (0.2 + 0.3 * self.chance(x, y, 6)),
            None => FADE.min(left),
        };
        if !stream && let Some(app) = app.filter(|_| age < fade) {
            let faint = if age < fade / 2.0 { 0.25 } else { 0.6 };
            return Some(block(app, 2, self.ink.faded(faint)));
        }
        if let Some(is) = under {
            return Some(self.settling(is, arrives, (x, y), ms));
        }
        // A letter changes only as its colour does: less to send.
        let trail = (170.0 + 240.0 * self.chance(x, 0, 3)).min(left);
        Some(if stream && age < trail {
            let step = (age / trail * 3.0) as u32;
            self.code(x, y, 2 + step, None, self.ink.faded(0.375 * step as f32))
        } else {
            Cell::default()
        })
    }

    /// Code that's turning into what's under it: the nearer that is, the more
    /// like it the code is. A guess gets no nearer than that, and has some
    /// other code in it to the end, so as not to look finished.
    fn settling(&self, is: Is, arrives: f32, (x, y): (usize, usize), ms: f32) -> Cell {
        let from = (is.by - SETTLE).max(arrives + FADE / 2.0 + CHANGES);
        let settles = from + (is.by - from) * self.chance(x, y, 7);
        // A whole row changes at once: less to send.
        let step = 10 + ((ms + y as f32 * 29.0) / CHANGES) as u32;
        let like = |fg| self.code(x, y, step, Some(is.cell.symbol()), fg);
        if ms >= settles {
            let mut cell = match is.known {
                true => is.cell.clone(),
                false if self.chance(x, y, 1000 + step) < 0.2 => {
                    self.code(x, y, step, None, Color::Reset)
                }
                false => like(Color::Reset),
            };
            // Lit up as it settles.
            if ms < settles + LIT {
                cell.set_fg(self.ink.lit(1.0));
                cell.modifier |= Modifier::BOLD;
            }
            cell
        } else if ms >= settles - LIKE {
            like(colour(mix(self.ink.soft, self.ink.ground, 0.2)))
        } else {
            self.code(x, y, step, None, self.ink.faded(0.3))
        }
    }

    /// A letter of code: any, or of the same kind as `is`.
    fn code(&self, x: usize, y: usize, step: u32, is: Option<&str>, fg: Color) -> Cell {
        let any = || letter(self.seed, x, y, step);
        let mut cell = Cell::default();
        cell.set_char(like(is, self.chance(x, y, step)).unwrap_or_else(any))
            .set_fg(fg);
        cell
    }
}

/// The one `n` of the way through those of the same kind as `is`, if it's of a
/// kind that has any.
fn like(is: Option<&str>, n: f32) -> Option<char> {
    let kind: &[u8] = match is?.chars().next()? {
        'a'..='z' => b"abcdefghijklmnopqrstuvwxyz",
        'A'..='Z' => b"ABCDEFGHIJKLMNOPQRSTUVWXYZ",
        '0'..='9' => b"0123456789",
        '!'..='~' => b"#$%&*+-/:;<=>?@~",
        _ => return None,
    };
    let letter = kind.get((n * kind.len() as f32) as usize)?;
    Some(char::from(*letter))
}

/// What `app` has turned into, the later the lighter: the thin lines it draws
/// are lighter to begin with.
fn block(app: &Cell, step: usize, fg: Color) -> Cell {
    let line = app.symbol().starts_with(|c| ('─'..='╿').contains(&c));
    let shades = if line { "▒░░" } else { "▓▒░" };
    let mut cell = Cell::default();
    cell.set_char(shades.chars().nth(step).unwrap_or(' '))
        .set_fg(fg);
    cell
}

/// What's under the full screen once it closes.
struct Under {
    /// Down to the prompt's, if it's known.
    rows: Vec<Vec<Cell>>,
    /// Which of them are. The rest are guesses: somewhere to put code.
    known: Range<usize>,
    /// The prompt that this was typed at, if it can be told, which is what the
    /// shell will put there again.
    prompt: Vec<Cell>,
    /// When the last of them is itself.
    written: f32,
}

/// A letter under it, or a guess at one, and when its line is to be itself.
struct Is<'a> {
    cell: &'a Cell,
    known: bool,
    by: f32,
}

impl Under {
    /// The letter here, if there is one. Lines are themselves one after
    /// another down the screen.
    fn cell(&self, x: usize, y: usize) -> Option<Is<'_>> {
        let cell = self.rows.get(y)?.get(x)?;
        let below = (self.rows.len() - 1 - y) as f32;
        let apart = (self.written - SETTLE - LATEST) / self.rows.len() as f32;
        (cell.symbol() != " ").then_some(Is {
            cell,
            known: self.known.contains(&y),
            by: self.written - below * apart.min(APART),
        })
    }

    /// What tmux says. None outside it.
    fn now(width: usize, height: usize, after: &str) -> Option<Under> {
        std::env::var_os("TMUX")?;
        let pane = std::env::var_os("TMUX_PANE")?;
        let asked = Command::new("tmux")
            .args(["display-message", "-p", "-t"])
            .arg(&pane)
            .args(["#{alternate_saved_y}", ";", "capture-pane", "-aep", "-t"])
            .arg(&pane)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        let said = String::from_utf8_lossy(&asked.stdout);
        let (cursor, rows) = said.split_once('\n')?;
        let cursor = cursor.parse().ok()?;
        asked.status.success().then(|| {
            let typed: Vec<_> = std::env::args().collect();
            Under::of(rows, cursor, after, (width, height), &typed)
        })
    }

    /// Where all that's known is the row this was opened from: words down to
    /// it, then `after`, then a prompt.
    fn guessed(seed: u32, row: usize, after: &str, (width, height): (usize, usize)) -> Under {
        let mut rows: Vec<_> = (0..row).map(|y| words(seed, y, width)).collect();
        rows.extend(cells(after, width));
        let up = (rows.len() + 1).saturating_sub(height);
        rows.drain(..up);
        let known = row.saturating_sub(up)..rows.len();
        rows.push(vec![Cell::new("a"); PROMPT.min(width)]);
        Under {
            rows,
            known,
            prompt: Vec::new(),
            written: GUESSED,
        }
    }

    /// `rows` as tmux gives them, down to the cursor's, then `after`, moved up
    /// if there isn't room, as the terminal does when it's printed.
    fn of(
        rows: &str,
        cursor: usize,
        after: &str,
        (width, height): (usize, usize),
        typed: &[String],
    ) -> Under {
        let mut rows = cells(rows, usize::MAX);
        rows.resize(cursor, Vec::new());
        // What was typed can go on over a few rows: a link on a phone.
        let prompt = (0..cursor).rev().take(5).find_map(|from| {
            let (last, wrapped) = rows[from..].split_last()?;
            let all = [wrapped, std::slice::from_ref(last)].concat().concat();
            let one = wrapped.iter().all(|row| row.len() == width);
            one.then(|| prompt(&all, typed)).flatten()
        });
        // One that fills the row has nowhere to be typed at.
        let prompt = prompt.filter(|p| p.len() < width).unwrap_or_default();
        rows.extend(cells(after, width));
        rows.drain(..(rows.len() + 1).saturating_sub(height));
        if !prompt.is_empty() {
            rows.push(prompt.clone());
        }
        // Half of a wide letter can't be drawn before the other.
        for cell in rows.iter_mut().flatten() {
            if Span::raw(cell.symbol()).width() != 1 {
                *cell = Cell::default();
            }
        }
        Under {
            known: 0..rows.len(),
            rows,
            prompt,
            written: WRITTEN,
        }
    }
}

/// Something as long as a line in a terminal might be: words, and a number
/// here and there.
fn words(seed: u32, y: usize, width: usize) -> Vec<Cell> {
    let long = (width as f32 * (0.2 + 0.7 * chance(seed, 0, y, 8))) as usize;
    let mut row = Vec::new();
    while row.len() < long {
        let x = row.len();
        let letter = if chance(seed, x, y, 9) < 0.15 {
            "0"
        } else {
            "a"
        };
        let word = 2 + (chance(seed, x, y, 8) * 8.0) as usize;
        row.extend(vec![Cell::new(letter); word]);
        row.push(Cell::default());
    }
    row.truncate(long);
    row
}

/// The prompt at the start of this row, which ends with `typed`: the program,
/// by any path to it, and what it was given.
fn prompt(row: &[Cell], typed: &[String]) -> Option<Vec<Cell>> {
    const QUOTES: [char; 2] = ['"', '\''];
    let (program, given) = typed.split_first()?;
    let text: String = row.iter().map(Cell::symbol).collect();
    let mut rest = text.trim_end();
    for word in given.iter().rev() {
        // In quotes, as a link with a ? in it has to be.
        rest = rest.trim_end_matches(QUOTES).strip_suffix(word.as_str())?;
        rest = rest.trim_end_matches(QUOTES).trim_end_matches(' ');
    }
    let before = rest.rfind(' ')? + 1;
    let name = |path: &str| Path::new(path).file_name().map(OsStr::to_owned);
    if name(&rest[before..]) != name(program) || rest[..before].trim().is_empty() {
        return None;
    }
    // From bytes back to columns.
    let mut bytes = 0;
    let columns = row.iter().take_while(|cell| {
        bytes += cell.symbol().len();
        bytes <= before
    });
    Some(columns.cloned().collect())
}

/// Text with colour codes, as rows of cells, with a new one after `width`.
/// Other codes are left out.
fn cells(text: &str, width: usize) -> Vec<Vec<Cell>> {
    let mut style = Style::new();
    let mut rows = Vec::new();
    for line in text.lines() {
        let mut row = Vec::new();
        let mut rest = line;
        while !rest.is_empty() {
            let code = rest.find('\x1b').unwrap_or(rest.len());
            for letter in Span::raw(&rest[..code]).styled_graphemes(style) {
                let wide = Span::raw(letter.symbol).width();
                if row.len() + wide > width {
                    rows.push(std::mem::take(&mut row));
                }
                let mut cell = Cell::default();
                cell.set_symbol(letter.symbol).set_style(style);
                row.push(cell);
                // The rest of a wide one has nothing of its own to draw.
                for _ in 1..wide {
                    let mut cell = Cell::default();
                    cell.set_symbol("");
                    row.push(cell);
                }
            }
            rest = after_code(&rest[code..], &mut style);
        }
        rows.push(row);
    }
    rows
}

/// What follows the code that `text` starts with, if it does. One for colours
/// or how letters look changes `style`.
fn after_code<'a>(text: &'a str, style: &mut Style) -> &'a str {
    if let Some(code) = text.strip_prefix("\x1b[") {
        let Some(end) = code.find(|c: char| ('@'..='~').contains(&c)) else {
            return "";
        };
        if code[end..].starts_with('m') {
            restyle(style, &code[..end]);
        }
        &code[end + 1..]
    } else if let Some(link) = text.strip_prefix("\x1b]") {
        link.split_once("\x1b\\").map_or("", |(_, rest)| rest)
    } else {
        let mut chars = text.chars();
        chars.next();
        chars.as_str()
    }
}

fn restyle(style: &mut Style, codes: &str) {
    // "4:3" is a kind of underline.
    let number = |code: &str| code.split(':').next().unwrap_or_default().parse::<u8>();
    let mut codes = codes.split(';').map(|code| number(code).unwrap_or(0));
    while let Some(code) = codes.next() {
        let now = *style;
        *style = match code {
            0 => Style::new(),
            1 => now.add_modifier(Modifier::BOLD),
            2 => now.add_modifier(Modifier::DIM),
            3 => now.add_modifier(Modifier::ITALIC),
            4 => now.add_modifier(Modifier::UNDERLINED),
            7 => now.add_modifier(Modifier::REVERSED),
            22 => now.remove_modifier(Modifier::BOLD | Modifier::DIM),
            23 => now.remove_modifier(Modifier::ITALIC),
            24 => now.remove_modifier(Modifier::UNDERLINED),
            27 => now.remove_modifier(Modifier::REVERSED),
            30..=37 => now.fg(Color::Indexed(code - 30)),
            90..=97 => now.fg(Color::Indexed(code - 82)),
            39 => now.fg(Color::Reset),
            40..=47 => now.bg(Color::Indexed(code - 40)),
            100..=107 => now.bg(Color::Indexed(code - 92)),
            49 => now.bg(Color::Reset),
            38 | 48 => {
                let mut next = || codes.next().unwrap_or(0);
                let colour = match next() {
                    2 => Color::Rgb(next(), next(), next()),
                    _ => Color::Indexed(next()),
                };
                if code == 38 {
                    now.fg(colour)
                } else {
                    now.bg(colour)
                }
            }
            _ => now,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ink() -> Ink {
        Ink {
            accent: [80.0, 200.0, 120.0],
            soft: SOFT,
            bright: [242.0, 255.0, 246.0],
            ground: [15.0, 18.0, 27.0],
        }
    }

    fn said(row: &[Cell]) -> String {
        let row: String = row.iter().map(Cell::symbol).collect();
        row.trim_end().to_string()
    }

    fn typed(words: &str) -> Vec<String> {
        words.split(' ').map(String::from).collect()
    }

    fn under(rows: &str, cursor: usize, after: &str, size: (usize, usize)) -> Under {
        Under::of(rows, cursor, after, size, &typed("transclip"))
    }

    /// On an app that says "a" all over, this many columns and rows of it.
    fn raining(seed: u32, (width, height): (usize, usize), under: Option<Under>) -> Rain {
        let all = ratatui::layout::Rect::new(0, 0, width as u16, height as u16);
        let app = Buffer::filled(all, Cell::new("a"));
        Rain::new(seed, height, Some(app), under, ink())
    }

    /// Each frame of the rain, for one of these many columns and rows.
    fn rains(seed: u32, (width, height): (usize, usize), under: Option<Under>) {
        let rain = raining(seed, (width, height), under);
        for y in 0..height {
            for x in 0..width {
                let mut here = false;
                for ms in (0..rain.ends as u16).step_by(16) {
                    let cell = rain.cell(x, y, ms.into());
                    assert!(cell.is_some() || !here, "the app came back at {x},{y}");
                    here = cell.is_some();
                }
                let left = rain.cell(x, y, rain.ends - 1.0).expect("it never got here");
                let under = rain.under.as_ref();
                let is = under.and_then(|under| under.rows.get(y)?.get(x));
                let is = is.map_or(" ", Cell::symbol);
                assert_eq!(left.symbol(), is, "left at {x},{y}");
            }
        }
    }

    #[test]
    fn the_app_turns_green_and_then_to_blocks_ahead_of_the_rain() {
        let soft = Color::Rgb(0x8F, 0xD6, 0xBD);
        let mut rain = raining(5, (60, 30), None);
        for y in 0..30 {
            for x in 0..60 {
                let gets_here = rain.arrives(x, y).0;
                let before = |ms: f32| rain.cell(x, y, ms).filter(|_| ms < gets_here);
                // All of it's green at once, before it's anything else.
                if gets_here > 600.0 {
                    let cell = before(100.0).expect("not green yet");
                    assert_eq!((cell.symbol(), cell.fg), ("a", soft), "{x},{y}");
                }
                if gets_here > 100.0 {
                    let last = before(gets_here - 1.0).expect("the app still");
                    assert!("▓▒".contains(last.symbol()), "{last:?} at {x},{y}");
                }
                // And never goes back to letters.
                let said = (0..gets_here as u16).filter_map(|ms| before(ms.into()));
                let blocks: Vec<bool> = said.map(|cell| cell.symbol() != "a").collect();
                assert!(blocks.is_sorted(), "a letter again at {x},{y}");
            }
        }
        // Where it had nothing, nothing's drawn until the rain gets there.
        rain.app = Some(Buffer::empty(rain.app.unwrap().area));
        let gets_here = rain.arrives(9, 20).0;
        assert_eq!(rain.cell(9, 20, gets_here - 1.0), None);
        assert!(rain.cell(9, 20, gets_here + 1.0).is_some());
    }

    #[test]
    fn the_rain_leaves_what_is_under_the_app_and_none_of_the_app() {
        for seed in 0..20 {
            for size in [(1, 1), (3, 40), (50, 30), (120, 4)] {
                rains(seed, size, None);
                let rows = "me@mac ~ % ls\nMusic\nme@mac ~ % transclip\n";
                rains(seed, size, Some(under(rows, 3, "✓ A video\n", size)));
            }
        }
    }

    #[test]
    fn a_line_is_code_until_it_turns_into_itself_a_letter_at_a_time() {
        let kind = |letter: &str| {
            let letter = letter.chars().next().unwrap();
            [
                letter.is_ascii_lowercase(),
                letter.is_ascii_uppercase(),
                letter.is_ascii_digit(),
                letter.is_ascii_punctuation(),
            ]
        };
        let line = "me@mac ~ % LS -l /Users/ME 2024 ü";
        let rows = [&[line; 28][..], &["$ transclip"]].concat().join("\n");
        let rain = raining(3, (40, 30), Some(under(&rows, 29, "", (40, 30))));
        let rows = &rain.under.as_ref().unwrap().rows;
        assert_eq!((rows.len(), said(&rows[29]).as_str()), (30, "$"));
        let mut settled = Vec::new();
        for (y, row) in rows.iter().enumerate() {
            let mut when = Vec::new();
            for (x, is) in row.iter().enumerate().filter(|(_, is)| is.symbol() != " ") {
                let since = (rain.arrives(x, y).0 + FADE / 2.0) as u16;
                let seen = (since..rain.ends as u16).filter_map(|ms| rain.cell(x, y, ms.into()));
                let seen: Vec<String> = seen.map(|cell| cell.symbol().into()).collect();
                assert!(!seen.iter().any(|s| s == " "), "blank at {x},{y}");
                let wrong = seen.iter().rposition(|s| s != is.symbol());
                let wrong = wrong.expect("never code");
                assert!(wrong + 1 < seen.len(), "never itself at {x},{y}");
                if is.symbol().is_ascii() {
                    assert_eq!(kind(&seen[wrong]), kind(is.symbol()), "at {x},{y}");
                }
                when.push(since as f32 + wrong as f32);
            }
            when.sort_by(f32::total_cmp);
            settled.push(when);
        }
        // From the top down, each at the same speed, and the prompt last.
        let right = |rows: std::ops::Range<usize>, ms: f32| {
            let rows = settled[rows].concat();
            rows.iter().filter(|when| **when < ms).count() as f32 / rows.len() as f32
        };
        for ms in [700.0, 800.0, 900.0, 1000.0, 1100.0] {
            let (top, middle, foot) = (right(0..8, ms), right(10..18, ms), right(20..28, ms));
            assert!(top > middle || top == 1.0, "{ms}: {top} {middle}");
            assert!(middle > foot || middle == 0.0, "{ms}: {middle} {foot}");
        }
        assert!(right(0..1, FALL) > 0.9 && right(29..30, FALL) == 0.0);
        assert!(right(0..29, WRITTEN - 20.0) == 1.0 && right(29..30, WRITTEN) == 1.0);
        for row in &settled[..29] {
            let took = row[row.len() - 1] - row[0];
            // Code can happen to be right a moment early.
            assert!((250.0..=SETTLE + CHANGES).contains(&took), "took {took}");
        }
    }

    #[test]
    fn where_it_is_not_known_there_is_code_down_to_the_prompt_until_it_closes() {
        let size = (40, 20);
        let rain = raining(7, size, Some(Under::guessed(7, 4, "✓ A video\n", size)));
        let shows = |ms: f32| -> Vec<String> {
            let row = |y| {
                (0..40)
                    .filter_map(|x| rain.cell(x, y, ms))
                    .collect::<Vec<_>>()
            };
            (0..20).map(|y| said(&row(y))).collect()
        };
        let last = shows(rain.ends - 1.0);
        assert!(last[..4].iter().all(|row| row.len() > 5), "{last:?}");
        // What's about to be printed is known, but not the prompt.
        assert_eq!(last[4], "✓ A video");
        assert_eq!(last[5].chars().count(), PROMPT);
        assert!(last[6..].iter().all(String::is_empty), "{last:?}");
        assert_eq!(rain.under.as_ref().unwrap().prompt, []);
        // By then it's mostly letters, but it never looks finished: it goes on
        // changing, with some code in it.
        let before = shows(rain.ends - 1.0 - CHANGES);
        for y in [0, 1, 2, 3, 5] {
            assert_ne!(last[y], before[y]);
        }
        let all = last[..4].concat() + &last[5];
        let code = all.chars().filter(|c| !c.is_ascii()).count() as f32;
        let part = code / all.chars().count() as f32;
        assert!((0.05..0.3).contains(&part), "{part}: {last:?}");
        // Opened from the last row, what's printed moves it all up.
        let under = Under::guessed(7, 19, "a\nb\n", size);
        assert_eq!(under.rows.len(), 20);
        assert_eq!(
            (said(&under.rows[17]), said(&under.rows[18])),
            ("a".into(), "b".into())
        );
    }

    #[test]
    fn a_frame_changes_colour_as_seldom_as_it_can() {
        let (width, height) = (60, 30);
        let rows = ["me@mac ~ % ls -l /Users"; 29].join("\n");
        let under = under(&rows, 29, "", (width, height));
        let rain = raining(9, (width, height), Some(under));
        let mut shown = vec![None; width * height];
        let mut screen = Buffer::empty(ratatui::layout::Rect::new(0, 0, 60, 30));
        for ms in (0..rain.ends as u16).step_by(33) {
            let changes = rain.changes(&mut shown, width, ms.into());
            let mut styles: Vec<Style> = changes.iter().map(|(.., cell)| cell.style()).collect();
            styles.dedup();
            for (i, style) in styles.iter().enumerate() {
                assert!(!styles[..i].contains(style), "{ms}: {style:?} again");
            }
            for (x, y, cell) in changes {
                screen[(x, y)] = cell.clone();
            }
        }
        // Nothing's missed for being out of order.
        for (i, cell) in shown.iter().enumerate() {
            assert_eq!(Some(&screen.content[i]), cell.as_ref());
        }
    }

    #[test]
    fn what_is_about_to_be_printed_is_where_it_will_be() {
        let rows = "one\ntwo\n$ transclip\n\n\n";
        let there = under(rows, 3, "\x1b[32m✓\x1b[0m A long title\n✓ B\n", (8, 9));
        let said: Vec<_> = there.rows.iter().map(|row| said(row)).collect();
        let is = [
            "one",
            "two",
            "$ transclip",
            "✓ A long",
            " title",
            "✓ B",
            "$",
        ];
        assert_eq!(said, is);
        assert_eq!(there.rows[3][0].fg, Color::Indexed(2));
        assert_eq!(there.rows[3][2].fg, Color::Reset);
        // At the bottom of the screen, it's moved up to make room, for the
        // prompt too.
        let there = under("one\ntwo\n$ transclip", 3, "a\nb\n", (20, 4));
        let rows: Vec<_> = there
            .rows
            .iter()
            .map(|row| super::tests::said(row))
            .collect();
        assert_eq!(rows, ["$ transclip", "a", "b", "$"]);
        // The prompt is the last of it, written no slower than the rest.
        let written = |y, x| there.cell(x, y).unwrap().by;
        assert_eq!(written(3, 0), WRITTEN);
        assert!(written(3, 0) > written(2, 0));
    }

    #[test]
    fn a_command_that_goes_on_over_a_few_rows_is_still_one() {
        let link = "transclip https://youtu.be/jNQXAC9IVRw";
        let of = |rows| Under::of(rows, 4, "", (14, 9), &typed(link)).prompt;
        let wrapped = "ls\n$ transclip ht\ntps://youtu.be\n/jNQXAC9IVRw\n";
        assert_eq!(said(&of(wrapped)), "$");
        let apart = "ls\n$ transclip\nhttps://youtu.be\n/jNQXAC9IVRw\n";
        assert_eq!(of(apart), []);
    }

    #[test]
    fn the_prompt_is_told_from_what_was_typed_at_it() {
        for (row, given, is) in [
            ("me@mac ~ % transclip", "transclip", Some("me@mac ~ % ")),
            ("❯ ./bin/transclip  ", "./bin/transclip", Some("❯ ")),
            (
                "$ transclip --save x",
                "/bin/transclip --save x",
                Some("$ "),
            ),
            (
                "~/transclip % transclip",
                "transclip",
                Some("~/transclip % "),
            ),
            ("\x1b[1;35m目 %\x1b[m transclip", "transclip", Some("目 % ")),
            ("$ transclip 'a?v=b'", "transclip a?v=b", Some("$ ")),
            // An alias, a script, one of several, a clock on the right.
            ("$ t", "transclip", None),
            ("$ transclip; echo done", "transclip", None),
            ("$ transclip          12:30", "transclip", None),
            ("transclip", "transclip", None),
            ("", "transclip", None),
        ] {
            let row = cells(row, usize::MAX).pop().unwrap_or_default();
            let found = prompt(&row, &typed(given));
            let found = found.map(|p| p.iter().map(Cell::symbol).collect::<String>());
            assert_eq!(found.as_deref(), is, "{given}");
        }
    }

    #[test]
    fn colour_codes_are_read() {
        let row = &cells(
            "\x1b[38;5;5mme\x1b[0m \x1b[1;48;2;1;2;3m%\x1b[m \x1b]8;;x\x1b\\y",
            20,
        )[0];
        assert_eq!(said(row), "me % y");
        assert_eq!((row[0].fg, row[2].fg), (Color::Indexed(5), Color::Reset));
        assert_eq!(
            (row[3].bg, row[3].modifier),
            (Color::Rgb(1, 2, 3), Modifier::BOLD)
        );
        assert_eq!(row[5], Cell::new("y"));
    }

    #[test]
    fn code_never_takes_more_than_one_column() {
        for x in 0..500 {
            let letter = letter(7, x, 0, 0).to_string();
            assert_eq!(Span::raw(letter).width(), 1);
        }
    }
}
