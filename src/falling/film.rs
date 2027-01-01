//! The rain as in the film: long streams come down and pass, and the screen is
//! nearly dark when one more goes down each column, lighting its letters as it
//! goes by them. The app dims under the first of it.

use ratatui::buffer::Cell;
use ratatui::style::{Color, Modifier};
use ratatui::text::Span;

use super::{Falling, cell, code, colour, mix, rgb, stepped};
use crate::rain::Dial::*;

/// How long the app takes to dim, and then to go in a column without rain.
const DIM: f32 = 420.0;
const GONE: f32 = 900.0;
/// How much of its colour is left once it's dim, and in how many steps, as
/// each is the whole screen to send.
const DIMMED: f32 = 0.28;
const STEPS: f32 = 6.0;

/// Everything still falling fades over the last of it.
const LAST: f32 = 300.0;

/// What a stream is for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Is {
    /// The first down a column, which takes the app away.
    First,
    /// A short one, as the first of them thin out.
    Short,
    /// One that lights the letters.
    Lights,
    /// A faint one behind them.
    Behind,
}

struct Stream {
    is: Is,
    began: f32,
    /// How long it takes over a row.
    row: f32,
    /// How many rows are lit behind its tip.
    long: f32,
}

impl Stream {
    /// When its tip gets to this row.
    fn at(&self, y: usize) -> f32 {
        self.began + y as f32 * self.row
    }
}

pub struct Film {
    columns: Vec<Vec<Stream>>,
    /// When the last letter has settled.
    ends: f32,
}

impl Film {
    pub fn new(falling: &Falling) -> Film {
        let (width, height) = (falling.width, falling.height);
        let lit = |x: usize| (0..height).rev().find(|y| falling.letter(x, *y).is_some());
        let lowest = (0..width).filter_map(lit).max();
        // The end of the prompt is the last to be lit.
        let last = (0..width).rfind(|x| lowest.is_some() && lit(*x) == lowest);
        let rows = height as f32;
        // As long as they'd be on a phone, for a screen of any height.
        let long = |of: f32| (of * rows / 36.0).max(1.0);
        let tail = falling.at(Tail) / Tail.starts_at();
        let columns = (0..width).map(|x| {
            let r = |k: usize, what| falling.chance(x, k, what);
            let mut streams = Vec::new();
            if falling.rains(x) {
                streams.push(Stream {
                    is: Is::First,
                    began: 850.0 * r(1, 1).powf(0.75),
                    row: (800.0 + 460.0 * r(1, 2)) / rows,
                    long: long((9.0 + 13.0 * r(1, 3)) * tail),
                });
            }
            if r(2, 1) < 0.3 {
                streams.push(Stream {
                    is: Is::Short,
                    began: 1100.0 + 500.0 * r(2, 2),
                    row: (900.0 + 400.0 * r(2, 3)) / rows,
                    long: long((3.0 + 6.0 * r(2, 4)) * tail),
                });
            }
            let letters = lit(x).is_some();
            if letters {
                let very_last = last == Some(x);
                streams.push(Stream {
                    is: Is::Lights,
                    began: if very_last {
                        2420.0
                    } else {
                        1620.0 + 780.0 * r(3, 1)
                    },
                    row: if very_last {
                        1040.0
                    } else {
                        780.0 + 260.0 * r(3, 2)
                    } / rows,
                    long: long((5.0 + 7.0 * r(3, 3)) * tail),
                });
            }
            if lowest.is_some() && r(4, 1) < if letters { 0.35 } else { 0.55 } {
                streams.push(Stream {
                    is: Is::Behind,
                    began: 2050.0 + 700.0 * r(4, 2),
                    row: (1300.0 + 500.0 * r(4, 3)) / rows,
                    long: long((8.0 + 8.0 * r(4, 4)) * tail),
                });
            }
            streams
        });
        let mut film = Film {
            columns: columns.collect(),
            ends: 0.0,
        };
        let landed = |x: usize| Some(film.lights(x, lit(x)?)? + falling.at(Flash));
        let passed = |s: &Stream| s.at(height) + s.long * s.row;
        film.ends = match lowest {
            Some(_) => (0..width).filter_map(landed).fold(GONE, f32::max),
            // The last of it is too faint to see, and there's nothing after it.
            None => {
                film.columns
                    .iter()
                    .flatten()
                    .map(passed)
                    .fold(GONE, f32::max)
                    - LAST * 0.5
            }
        };
        film
    }

    pub fn ends(&self) -> f32 {
        self.ends
    }

    /// When the letter here is lit, if this column has any.
    pub(super) fn lights(&self, x: usize, y: usize) -> Option<f32> {
        let lights = self.columns[x].iter().find(|s| s.is == Is::Lights)?;
        Some(lights.at(y))
    }

    /// What's here `ms` into it. None while the app is as it was.
    pub fn cell(&self, falling: &Falling, x: usize, y: usize, ms: f32) -> Option<Cell> {
        if let (Some(is), Some(at)) = (falling.letter(x, y), self.lights(x, y))
            && ms >= at
        {
            return Some(self.lit(falling, is, ms - at));
        }
        if let Some(stream) = self.stream(falling, x, y, ms) {
            return Some(stream);
        }
        let first = self.columns[x].iter().find(|s| s.is == Is::First);
        if ms >= first.map_or(GONE, |first| first.at(y)) {
            return Some(Cell::default());
        }
        self.dimmed(falling, x, y, ms, first.is_some())
    }

    /// White, and then its own colour, with a glow behind it for a moment. A
    /// label's comes up behind it.
    fn lit(&self, falling: &Falling, is: &Cell, age: f32) -> Cell {
        let lasts = falling.at(Flash);
        let mut cell = is.clone();
        if age < lasts {
            let ink = falling.letters.ink;
            let t = stepped(age / lasts);
            // Lines would make a grid of it.
            let line = matches!(is.symbol().chars().next(), Some('─'..='╿'));
            let glow = if line {
                0.0
            } else {
                falling.letters.part(Glow)
            };
            let behind = match rgb(is.bg) {
                Some(own) => colour(mix(ink.ground, own, 0.35 + t)),
                None if is.bg != Color::Reset => is.bg,
                None => ink.behind(glow * (1.0 - t * 2.5).max(0.0)),
            };
            // The terminal's own colours can't be told, so one between.
            let own = rgb(is.fg).unwrap_or(ink.lit(0.35));
            cell.set_fg(colour(mix(ink.bright, own, t.powf(1.6))))
                .set_bg(behind);
            cell.modifier.remove(Modifier::REVERSED);
            cell.modifier.set(Modifier::BOLD, t < 0.55);
        }
        cell
    }

    /// The brightest of the streams over this place, if any is: its tip, and
    /// then one green that fades the further it's gone.
    fn stream(&self, falling: &Falling, x: usize, y: usize, ms: f32) -> Option<Cell> {
        let ink = falling.letters.ink;
        let left = ((self.ends - ms) / LAST).clamp(0.0, 1.0);
        let mut brightest: Option<(f32, f32, &Stream)> = None;
        for stream in &self.columns[x] {
            let behind = (ms - stream.at(y)) / stream.row;
            if behind < 0.0 || behind > stream.long {
                continue;
            }
            let hot = match stream.is {
                Is::First | Is::Lights => 1.0,
                Is::Short => 0.8,
                Is::Behind => 0.24,
            };
            let along = behind / stream.long;
            let fades = 1.0 - ((along - 0.3) / 0.7).max(0.0).powf(1.2) * 0.95;
            let tip = if behind < 1.0 { 1.35 } else { 1.0 };
            let bright = falling.letters.part(Bright) * tip * fades * hot * left;
            if brightest.is_none_or(|(most, ..)| bright > most) {
                brightest = Some((bright, behind, stream));
            }
        }
        let (bright, behind, stream) = brightest.filter(|(bright, ..)| *bright > 0.05)?;
        // Now and then one changes.
        let k = stream.is as u32;
        let changes = falling.chance(x, y, 50 + k) < 0.12;
        let step = if changes { (ms / 190.0) as u32 } else { 0 };
        let letter = code(falling.letters.seed, x, y, 300 + k * 100 + step);
        let tone = match behind {
            ..1.0 => ink.lit(0.42),
            ..3.0 => ink.lit(0.1),
            _ => ink.green,
        };
        let fg = ink.faint(tone, stepped(bright.min(1.0)));
        Some(cell(letter, fg, Color::Reset, behind < 2.0 && bright > 0.5))
    }

    /// The app's own, dimmer the longer it's there. `rains`: until a stream
    /// takes it away. If not, it goes by itself.
    fn dimmed(&self, falling: &Falling, x: usize, y: usize, ms: f32, rains: bool) -> Option<Cell> {
        let own = falling.app(x, y)?;
        let wide = |cell: &Cell| Span::raw(cell.symbol()).width() > 1;
        // Half of a wide letter can't be drawn without the other.
        let half = wide(own) || x > 0 && falling.app(x - 1, y).is_some_and(wide);
        let blank = own.symbol() == " " && own.bg == Color::Reset;
        let step = (ms / DIM * STEPS).floor().min(STEPS);
        if half || blank || step < 1.0 {
            return None;
        }
        let ink = falling.letters.ink;
        let mut left = 1.0 - (1.0 - DIMMED) * step / STEPS;
        if !rains {
            left *= 1.0 - stepped(((ms - DIM) / (GONE - DIM)).clamp(0.0, 1.0));
        }
        let mut cell = own.clone();
        let plain = mix(ink.ground, ink.bright, 0.8);
        cell.set_fg(colour(mix(ink.ground, rgb(own.fg).unwrap_or(plain), left)));
        if let Some(behind) = rgb(own.bg) {
            cell.set_bg(colour(mix(ink.ground, behind, left)));
        }
        Some(cell)
    }
}
