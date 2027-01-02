//! Leaving: green code rains down the full screen and washes the app away, as
//! chosen in Options (see `rain`, and `falling` for what's drawn).
//!
//! In tmux, which can say what's under the full screen, that's put together as
//! it rains, and the shell's prompt is the last of it.
//! Other terminals keep what's under it to themselves, so there the rain
//! leaves nothing, and it's back all at once when the full screen closes, with
//! a moment of code where the prompt is about to be.
//!
//! It goes by the clock, so a slow connection gets fewer frames, not a longer
//! wait. Only what changes is written, and nothing is ever cleared to be drawn
//! again. Typing ends it at once, and what's typed is left for the shell.

use std::ffi::OsStr;
use std::io::{Read, Write, stdout};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

use ratatui::DefaultTerminal;
use ratatui::backend::{Backend, CrosstermBackend, IntoCrossterm};
use ratatui::buffer::Cell;
use ratatui::crossterm::cursor::{MoveTo, MoveToColumn};
use ratatui::crossterm::style::{ContentStyle, PrintStyledContent};
use ratatui::crossterm::terminal::{Clear, ClearType, size};
use ratatui::crossterm::{event, queue};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;

use crate::falling::{Code, Falling, Ink, seen};
use crate::rain::{Dial, Dials};
use crate::{cleanup, look, settings};

/// Between frames.
const FRAME: Duration = Duration::from_millis(16);

/// How long tmux has to say what's under the full screen, which takes it a few
/// thousandths of a second.
const ASKING: Duration = Duration::from_secs(1);

/// How long a preview stays as it's left.
const PAUSE: f32 = 700.0;

/// How many columns of code stand for the prompt, where it isn't known.
const UNKNOWN: usize = 12;

/// Set once the rain has run its course: the prompt, if it was written.
static FELL: Mutex<Option<Vec<Cell>>> = Mutex::new(None);

/// Close the full screen, raining it away if that's on. `after`: what's about
/// to be printed under it.
pub fn close_screen(terminal: &mut DefaultTerminal, after: &str) {
    // Not tried on Windows' consoles.
    if !cfg!(windows)
        && let Some(dials) = settings::rain()
        && let Some(prompt) = rain(terminal, after, dials)
    {
        *FELL.lock().unwrap_or_else(PoisonError::into_inner) = Some(prompt);
    }
    cleanup::close_screen();
}

/// Whether what's under the full screen can be told.
pub fn sees_under() -> bool {
    std::env::var_os("TMUX").is_some() && std::env::var_os("TMUX_PANE").is_some()
}

/// Rain as it would on leaving now, and then come back, to be drawn again.
pub fn preview(terminal: &mut DefaultTerminal, dials: Dials) -> std::io::Result<()> {
    if let Some(prompt) = rain(terminal, "", dials.clone()) {
        if prompt.is_empty() && !sees_under() {
            code_for_prompt(dials);
        }
        // A moment to see how it's left.
        each_frame(PAUSE, 1.0, |_| Ok(true));
    }
    // Whatever cut it short was only for that.
    while event::poll(Duration::ZERO)? {
        crate::typing::read()?;
    }
    cleanup::on_screen(|| {
        cleanup::listen_again();
        // `Terminal::clear` would ask where the cursor is, and wait to be told.
        terminal.swap_buffers();
        terminal.backend_mut().clear()
    })
}

/// The prompt that was typed at (empty if it isn't known), once it's all
/// fallen. None if it was cut short.
fn rain(terminal: &mut DefaultTerminal, after: &str, dials: Dials) -> Option<Vec<Cell>> {
    let size = terminal.size().ok()?;
    // Before anything else: a scroll during it would be typed at the shell.
    cleanup::on_screen(cleanup::stop_listening);
    let (width, height) = (size.width.into(), size.height.into());
    let (rows, prompt) = match Under::now(width, height, after) {
        Some(under) => (Some(under.rows), under.prompt),
        None => (None, Vec::new()),
    };
    let told = rows.is_some();
    let speed = dials.at(Dial::Speed) / 100.0;
    let given = (std::process::id(), dials, Ink::now());
    let mut page = cleanup::last_drawn();
    if let Some(page) = &mut page {
        look::unpaint(page);
    }
    let falling = Falling::new(given, (width, height), page, rows);
    let mut shown = vec![None; width * height];
    let mut frame = Vec::new();
    let whole = each_frame(falling.ends(), speed, |ms| {
        // Each is sent whole: a bit at a time, it takes several writes, and
        // can be seen half drawn.
        frame.clear();
        let changes = falling.changes(&mut shown, ms);
        CrosstermBackend::new(&mut frame).draw(changes.into_iter())?;
        let mut out = stdout().lock();
        out.write_all(&frame)?;
        out.flush()?;
        Ok(terminal.size()? == size)
    });
    if !told {
        let _ = cleanup::on_screen(wipe);
    }
    whole.then_some(prompt)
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

/// Put the prompt that was written on the row the cursor's on, if the rain fell.
/// Where nothing under the full screen can be told it's code for a moment; where
/// only the prompt can't, as when a launcher started this, the row's left empty,
/// as code would come after all the rest has landed. The last thing before the
/// program ends: the shell's own goes on this row.
pub fn leave_prompt() {
    let fell = FELL.lock().unwrap_or_else(PoisonError::into_inner).take();
    let Some(prompt) = fell else {
        return;
    };
    if prompt.is_empty() && sees_under() {
        return;
    }
    // These write over the whole row as they put their prompt there, so it
    // doesn't blink. Others might leave the end of a longer one showing.
    let shell = std::env::var_os("SHELL").unwrap_or_default();
    let shell = Path::new(&shell).file_name().and_then(OsStr::to_str);
    let stays = matches!(shell, Some("zsh" | "fish"));
    if typed() || !(prompt.is_empty() || stays) || !cleanup::take_row() {
        return;
    }
    if prompt.is_empty() {
        code_for_prompt(settings::rain().unwrap_or_default());
        cleanup::give_row_back(false);
    } else {
        let written = cleanup::on_screen(|| write_row(&prompt));
        cleanup::give_row_back(written.is_ok());
    }
}

/// Code on the row the cursor's on, as if the prompt were landing there.
fn code_for_prompt(dials: Dials) {
    let Ok(started) = size() else { return };
    // The last column is left alone, or the terminal may start a new row.
    let columns = UNKNOWN.min(usize::from(started.0).saturating_sub(1));
    let speed = dials.at(Dial::Speed) / 100.0;
    let code = Code::new(std::process::id(), dials, Ink::now(), columns);
    each_frame(code.ends(), speed, |ms| {
        write_row(&code.row(ms))?;
        Ok(size()? == started)
    });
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

/// Draw each frame, given how far into it this is at this speed, until `end`
/// and that too. Whether it got there: not if something's typed, or it can't be
/// drawn or says to stop.
fn each_frame(end: f32, speed: f32, mut draw: impl FnMut(f32) -> std::io::Result<bool>) -> bool {
    let began = Instant::now();
    loop {
        let frame = Instant::now();
        let ms = (began.elapsed().as_secs_f32() * 1000.0 * speed).min(end);
        // Taking turns with stopping, which puts the terminal back.
        if typed() || !cleanup::on_screen(|| draw(ms)).unwrap_or(false) {
            return false;
        }
        if ms >= end {
            return true;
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

/// What's under the full screen once it closes.
struct Under {
    /// Down to the prompt's, if it's known.
    rows: Vec<Vec<Cell>>,
    /// The prompt that this was typed at, if it can be told, which is what the
    /// shell will put there again.
    prompt: Vec<Cell>,
}

impl Under {
    /// What tmux says. None outside it.
    fn now(width: usize, height: usize, after: &str) -> Option<Under> {
        std::env::var_os("TMUX")?;
        let pane = std::env::var_os("TMUX_PANE")?;
        let mut tmux = Command::new("tmux")
            .args(["display-message", "-p", "-t"])
            .arg(&pane)
            // With the spaces at the end of a row, as they can be coloured.
            .args(["#{alternate_saved_y}", ";", "capture-pane", "-aepN", "-t"])
            .arg(&pane)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        // Read on another thread, so that one that never says isn't waited for.
        let mut says = tmux.stdout.take()?;
        let (send, said) = mpsc::channel();
        std::thread::spawn(move || {
            let mut all = Vec::new();
            let _ = send.send(says.read_to_end(&mut all).map(|_| all));
        });
        let said = said.recv_timeout(ASKING).ok().and_then(Result::ok);
        if said.is_none() {
            let _ = tmux.kill();
        }
        let done = tmux.wait().ok()?;
        let said = said.filter(|_| done.success())?;
        let said = String::from_utf8_lossy(&said);
        let (cursor, rows) = said.split_once('\n')?;
        let cursor = cursor.parse().ok()?;
        let typed: Vec<_> = std::env::args_os()
            .map(|word| word.to_string_lossy().into_owned())
            .collect();
        Some(Under::of(rows, cursor, after, (width, height), &typed))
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
        for row in &mut rows {
            row.truncate(row.iter().rposition(seen).map_or(0, |last| last + 1));
        }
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
        let above = (rows.len() + 1).saturating_sub(height);
        rows.drain(..above.min(rows.len()));
        if !prompt.is_empty() {
            rows.push(prompt.clone());
        }
        // Half of a wide letter can't be drawn before the other, but what's
        // behind it can.
        for cell in rows.iter_mut().flatten() {
            if Span::raw(cell.symbol()).width() != 1 {
                cell.set_symbol(" ");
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
                    cell.set_symbol("").set_style(style);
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
        // No room at all, as a terminal can say it has.
        assert_eq!(under("$ transclip", 1, "a\n", (0, 0)).rows.len(), 0);
    }

    /// As tmux gives a label, a bar right across, and a wide letter in one:
    /// each row to its full width, with spaces.
    #[test]
    fn colour_behind_spaces_is_kept_and_plain_ones_at_the_end_are_not() {
        let rows = "\x1b[42m M2 \x1b[49m ok      \n\x1b[44m bar      \x1b[49m\n\
                    \x1b[42m目 \x1b[49m       \n$ transclip\n";
        let there = under(rows, 4, "", (10, 9)).rows;
        let bgs = |row: &[Cell]| row.iter().map(|cell| cell.bg).collect::<Vec<_>>();
        let label = [Color::Indexed(2); 4];
        assert_eq!(bgs(&there[0]), [&label[..], &[Color::Reset; 3]].concat());
        assert_eq!(bgs(&there[1]), [Color::Indexed(4); 10]);
        // Half of a wide letter isn't drawn, but what's behind it is.
        assert_eq!(bgs(&there[2]), [Color::Indexed(2); 3]);
        assert_eq!(said(&there[2]), "");
        // Spaces to the end don't make a row one that goes on to the next.
        let link = "transclip https://youtu.be";
        let apart = "$ transclip   \nhttps://yo    \nutu.be        \n";
        assert_eq!(Under::of(apart, 3, "", (14, 9), &typed(link)).prompt, []);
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
}
