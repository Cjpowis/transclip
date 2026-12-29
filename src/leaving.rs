//! Leaving: green code rains down the full screen. The app turns into green
//! symbols just behind it, from the top, and is washed away.
//!
//! In tmux, which can say what's under the full screen, that's written out
//! down the screen as it rains, and the shell's prompt is the last line of it.
//! A white focus goes along each line from the left, and what it passes is a
//! few more symbols before it comes to rest on the letter.
//! Other terminals keep what's under it to themselves, so there the rain
//! leaves nothing, and it's back all at once when the full screen closes, with
//! a moment of code where the prompt is about to be.
//!
//! It goes by the clock, so a slow connection gets fewer frames, not a longer
//! wait. Only what changes is written, and nothing is ever cleared to be drawn
//! again. Typing ends it at once, and what's typed is left for the shell.

use std::ffi::OsStr;
use std::io::{Write, stdout};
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

/// In milliseconds: the last column of code starts, the code reaches the
/// bottom, the last line under it is written, and it closes. With nothing to
/// write, it closes sooner.
const LATEST: f32 = 400.0;
const FALL: f32 = 950.0;
const WRITTEN: f32 = 1380.0;
const RAIN: f32 = 1540.0;
const BARE: f32 = 1120.0;
/// The app is symbols for this long, once the rain gets to it.
const FADE: f32 = 380.0;
/// A white focus goes along a line in this long, and the next begins no later
/// than this after it did. The last waits for the one before.
const LINE: f32 = 210.0;
const APART: f32 = 60.0;
/// The focus is on a letter for this long. Then it's a few more symbols for
/// this long, and comes to rest.
const FOCUS: f32 = 26.0;
const REST: f32 = 120.0;
/// Code where the prompt is about to be, if it couldn't be written.
const CODE: f32 = 300.0;

/// Between frames.
const FRAME: Duration = Duration::from_millis(16);

/// What it rains, with the half-width katakana from ｱ to ﾝ.
const MARKS: &[u8] = b"0123456789:=*+<>";
const KATAKANA: std::ops::RangeInclusive<u32> = 0xFF71..=0xFF9D;

/// How many columns of code stand for the prompt, where it isn't known.
const UNKNOWN: usize = 12;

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
    let under = Under::now(width, height, after);
    let told = under.is_some();
    let rain = Rain {
        seed: std::process::id(),
        height,
        ends: if under.is_some() { RAIN } else { BARE },
        app: cleanup::last_drawn(),
        under,
        ink: Ink::now(),
    };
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
        let columns = UNKNOWN.min(usize::from(started.0).saturating_sub(1));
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

/// The focus going along a row that it isn't known what to write on, so what
/// it passes comes to rest on code.
fn code_row(seed: u32, ink: &Ink, columns: usize, ms: f32) -> Vec<Cell> {
    let along = CODE - FOCUS - REST;
    let since = |x| ms - along * x as f32 / columns as f32;
    let cell = |x| {
        let symbol = |step| letter(seed, x, 0, 20 + step);
        passed(since(x), ink, symbol).unwrap_or_else(|| {
            let mut cell = Cell::default();
            cell.set_char(symbol(1 + STEPS)).set_fg(ink.lit(0.0));
            cell
        })
    };
    (0..columns)
        .take_while(|&x| since(x) >= 0.0)
        .map(cell)
        .collect()
}

/// How many symbols it is after the focus has passed.
const STEPS: u32 = 3;

/// What's there this long after the focus got to it: a white symbol, then a
/// few more as it goes, each fainter. None once it has come to rest.
fn passed(since: f32, ink: &Ink, symbol: impl Fn(u32) -> char) -> Option<Cell> {
    if since >= FOCUS + REST {
        return None;
    }
    let mut cell = Cell::default();
    if since < FOCUS {
        cell.set_char(symbol(0)).set_fg(ink.lit(1.0)).modifier = Modifier::BOLD;
    } else {
        let step = ((since - FOCUS) / REST * STEPS as f32) as u32;
        cell.set_char(symbol(1 + step))
            .set_fg(ink.lit(0.6 - 0.3 * step as f32));
    }
    Some(cell)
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

/// Its colours: the accent, the brightest it gets, and what it fades into.
struct Ink {
    accent: Rgb,
    bright: Rgb,
    ground: Rgb,
}

impl Ink {
    fn now() -> Ink {
        let accent = rgb(look::green()).unwrap_or([80.0, 200.0, 120.0]);
        let (bright, ground) = if look::light() {
            ([21.0, 24.0, 36.0], [255.0; 3])
        } else {
            ([242.0, 255.0, 246.0], [15.0, 18.0, 27.0])
        };
        Ink {
            accent,
            bright,
            ground,
        }
    }

    fn lit(&self, t: f32) -> Color {
        colour(mix(self.accent, self.bright, t))
    }

    fn faded(&self, t: f32) -> Color {
        colour(mix(self.accent, self.ground, t))
    }
}

struct Rain {
    seed: u32,
    height: usize,
    /// How long it lasts.
    ends: f32,
    /// What's on the screen as it starts.
    app: Option<Buffer>,
    /// What it turns into, if that's known.
    under: Option<Under>,
    ink: Ink,
}

impl Rain {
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

    /// What's here `ms` into it. None until the code gets here, while the app
    /// still shows.
    fn cell(&self, x: usize, y: usize, ms: f32) -> Option<Cell> {
        let chance = |x, y, what| chance(self.seed, x, y, what);
        // Each column starts when it likes and falls at a speed of its own.
        let from = chance(x, 0, 1) * LATEST;
        let by = FALL * (1.0 - 0.25 * chance(x, 0, 2));
        let row = (by - from) / self.height as f32;
        let got_here = from + y as f32 * row;
        let age = ms - got_here;
        if age < 0.0 {
            return None;
        }
        // How long its first letter's the brightest: until the next row's is,
        // but not for long where there are few of them.
        let first = row.min(40.0);
        // Two columns in three are a stream of code. In the rest the app
        // turns into symbols, which fade.
        let stream = chance(x, 0, 4) < 0.66;
        let letter_at = |what| letter(self.seed, x, y, what);
        // A letter changes only as its colour does: less to send.
        let letter = |step: u32, fg| {
            let mut cell = Cell::default();
            cell.set_char(letter_at(10 + step)).set_fg(fg);
            if step < 2 {
                cell.modifier = Modifier::BOLD;
            }
            cell
        };
        // What's washing over it, until `gone`, with its last step this faint.
        let washing = |gone: f32, faintest: f32| {
            if !stream {
                self.app_fading(x, y, age / FADE.min(gone), letter)
            } else if age < first {
                letter(0, self.ink.lit(1.0))
            } else if age < first * 2.2 {
                letter(1, self.ink.lit(0.5))
            } else {
                let step = (age / gone * 3.0).min(2.0) as u32;
                letter(2 + step, self.ink.faded(faintest * step as f32 / 2.0))
            }
        };

        let under = self.under.as_ref();
        let Some((cell, written)) = under.and_then(|under| under.cell(x, y)) else {
            let trail = 170.0 + 240.0 * chance(x, 0, 3);
            let gone = if stream { trail } else { FADE };
            let gone = gone.min(self.ends - 40.0 - got_here);
            return Some(if age < gone {
                washing(gone, 0.75)
            } else {
                Cell::default()
            });
        };
        // Not before the code gets here.
        let settles = (written - got_here).max(first * 2.2);
        Some(if age < settles {
            if !stream && age > settles - 90.0 {
                letter(3, self.ink.faded(0.0))
            } else {
                washing(settles, 0.5)
            }
        } else {
            passed(age - settles, &self.ink, |step| letter_at(20 + step))
                .unwrap_or_else(|| cell.clone())
        })
    }

    /// The app's own letter, `t` of the way gone: green, then a symbol, then a
    /// fainter one. Nothing where it had none.
    fn app_fading(&self, x: usize, y: usize, t: f32, symbol: impl Fn(u32, Color) -> Cell) -> Cell {
        let own = self.app.as_ref().and_then(|app| {
            let area = app.area;
            let inside = x < area.width.into() && y < area.height.into();
            inside.then(|| &app[(x as u16, y as u16)])
        });
        let step = (t * 4.0) as u32;
        let Some(own) = own.filter(|_| step < 4) else {
            return Cell::default();
        };
        let mut cell = match (own.symbol(), step) {
            (" ", _) => Cell::default(),
            // Half of a wide letter can't be drawn without the other.
            (letter, 0) if Span::raw(letter).width() == 1 => {
                let mut cell = own.clone();
                cell.set_fg(self.ink.lit(0.3));
                cell
            }
            _ => symbol(
                1 + step,
                self.ink.faded([0.0, 0.0, 0.3, 0.65][step as usize]),
            ),
        };
        if let Some(bg) = rgb(own.bg) {
            let t = (step + 1) as f32 / 4.0;
            cell.set_bg(colour(mix(bg, self.ink.ground, t)));
            if step == 0 {
                cell.set_fg(self.ink.lit(1.0));
            }
        }
        cell
    }
}

/// What's under the full screen once it closes.
struct Under {
    /// Down to the prompt's, if it's known.
    rows: Vec<Vec<Cell>>,
    /// The prompt that this was typed at, if it can be told, which is what the
    /// shell will put there again.
    prompt: Vec<Cell>,
}

impl Under {
    /// The letter here, if there is one, and when the focus gets to it: along
    /// each line from the left, one line after another down the screen, so
    /// that it's at the end of the last at `WRITTEN`.
    fn cell(&self, x: usize, y: usize) -> Option<(&Cell, f32)> {
        let row = self.rows.get(y)?;
        let cell = row.get(x).filter(|cell| cell.symbol() != " ")?;
        let below = (self.rows.len() - 1 - y) as f32;
        let before = WRITTEN - LINE;
        // The first line begins once the rain's below it.
        let apart = ((before - LINE - LATEST) / self.rows.len() as f32).min(APART);
        let done = match below {
            0.0 => WRITTEN,
            _ => before - (below - 1.0) * apart,
        };
        let left = 1.0 - (x + 1) as f32 / row.len() as f32;
        Some((cell, done - LINE * left))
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
        Under { rows, prompt }
    }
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
        Rain {
            seed,
            height,
            ends: if under.is_some() { RAIN } else { BARE },
            app: Some(Buffer::filled(all, Cell::new("a"))),
            under,
            ink: ink(),
        }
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
    fn a_white_focus_goes_along_each_line_and_what_it_passes_comes_to_rest() {
        let white = ink().lit(1.0);
        let line = "me@mac:~%ls-l/Users/ME";
        let rows = [&[line; 28][..], &["me@mac:~% transclip"]]
            .concat()
            .join("\n");
        let rain = raining(3, (40, 30), Some(under(&rows, 29, "", (40, 30))));
        let there = rain.under.as_ref().unwrap();
        assert_eq!(said(&there.rows[29]), "me@mac:~%");
        for (y, row) in there.rows.iter().enumerate() {
            let is = said(row);
            let mut last = 0.0;
            for (x, is) in is.chars().enumerate().filter(|(_, is)| *is != ' ') {
                let (_, when) = there.cell(x, y).unwrap();
                assert!(when > last, "not from the left at {x},{y}");
                last = when;
                let at = |ms: f32| rain.cell(x, y, when + ms).unwrap();
                // White as it gets there, and not just before or after.
                assert_ne!(at(-1.0).fg, white, "{x},{y}");
                assert_eq!(at(1.0).fg, white, "{x},{y}");
                assert_ne!(at(FOCUS + 1.0).fg, white, "{x},{y}");
                // A few more symbols, then itself for good.
                let symbols: std::collections::HashSet<_> = (0..(FOCUS + REST) as u16)
                    .map(|ms| at(ms.into()).symbol().to_string())
                    .filter(|symbol| *symbol != is.to_string())
                    .collect();
                assert!(symbols.len() >= 2, "{symbols:?} at {x},{y}");
                assert_eq!(at(FOCUS + REST + 1.0), row[x], "{x},{y}");
            }
        }
        // The prompt's is the last, once the line before it is passed.
        let when = |x, y| there.cell(x, y).unwrap().1;
        assert!(when(0, 29) >= when(18, 28));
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
        let written = |y, x| there.cell(x, y).unwrap().1;
        assert_eq!(written(3, 0), WRITTEN - LINE / 2.0);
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
