//! The rain as Transclip is left: a pure function of the time, so that a slow
//! connection misses frames rather than falling behind. Code rains the app
//! away and, where it's known what's under it, leaves faded blocks of
//! Japanese characters where its letters are. Shots of code then run down
//! (or up) onto them, in no order, each landing a letter, until the last of the
//! prompt's lands as the rain goes. The Film profile rains another way: see
//! `film`.

mod film;

use ratatui::buffer::{Buffer, Cell};
use ratatui::style::{Color, Modifier};
use ratatui::text::Span;

use self::film::Film;
use crate::look;
use crate::rain::Dial::*;
use crate::rain::{Dial, Dials};

/// What it rains, with the half-width katakana from ｱ to ﾝ.
const MARKS: &[u8] = b"0123456789:=*+<>";
const KATAKANA: std::ops::RangeInclusive<u32> = 0xFF71..=0xFF9D;

/// The app's own letters fade in this, in the columns it doesn't rain down.
const FADE: f32 = 380.0;

/// How long the row for the prompt is only waiting letters, where it's not
/// known what's under the app, and then how long until they've landed, before
/// what's chosen is added.
const WAIT: f32 = 90.0;
const CODE: f32 = 480.0;

/// Colours fade in this many steps: more can't be told apart, and each is
/// something to send.
const TONES: f32 = 16.0;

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

const JAPANESE: u32 = *KATAKANA.end() - *KATAKANA.start() + 1;

fn code(seed: u32, x: usize, y: usize, what: u32) -> char {
    let all = JAPANESE + MARKS.len() as u32;
    let n = (chance(seed, x, y, what) * all as f32) as u32;
    match n.checked_sub(JAPANESE) {
        Some(mark) => char::from(MARKS[mark as usize]),
        None => katakana(n),
    }
}

fn japanese(seed: u32, x: usize, y: usize, what: u32) -> char {
    katakana((chance(seed, x, y, what) * JAPANESE as f32) as u32)
}

fn katakana(n: u32) -> char {
    char::from_u32(KATAKANA.start() + n).unwrap_or('0')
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

fn stepped(t: f32) -> f32 {
    (t * TONES).round() / TONES
}

/// The rain's always this.
const GREEN: Rgb = [80.0, 200.0, 120.0];

/// Its colours: its green, the brightest it gets, and what it fades into.
#[derive(Clone, Copy)]
pub struct Ink {
    green: Rgb,
    bright: Rgb,
    ground: Rgb,
}

impl Ink {
    pub fn now() -> Ink {
        let (bright, ground) = if look::light() {
            ([21.0, 24.0, 36.0], [255.0; 3])
        } else {
            ([242.0, 255.0, 246.0], [15.0, 18.0, 27.0])
        };
        Ink {
            // Whatever the app's accent is.
            green: GREEN,
            bright,
            ground,
        }
    }

    fn lit(&self, t: f32) -> Rgb {
        mix(self.green, self.bright, t)
    }

    /// `towards` as faint as this: 0 is the ground.
    fn faint(&self, towards: Rgb, t: f32) -> Color {
        colour(mix(self.ground, towards, t))
    }

    /// Green behind a letter, or nothing if it'd be next to nothing.
    fn behind(&self, t: f32) -> Color {
        if t > 0.02 {
            self.faint(self.green, stepped(t))
        } else {
            Color::Reset
        }
    }
}

/// Whether there's anything of it to see: a letter, or a space in a label.
pub fn seen(cell: &Cell) -> bool {
    let drawn = Modifier::REVERSED | Modifier::UNDERLINED;
    cell.symbol() != " " || cell.bg != Color::Reset || cell.modifier.intersects(drawn)
}

fn cell(letter: char, fg: Color, bg: Color, bold: bool) -> Cell {
    let mut cell = Cell::default();
    cell.set_char(letter).set_fg(fg).set_bg(bg);
    if bold {
        cell.modifier = Modifier::BOLD;
    }
    cell
}

/// When a letter begins waiting, and when it lands.
struct Landing {
    from: f32,
    at: f32,
    /// It shows from the first of these, and slips back at the second.
    slips: Option<(f32, f32)>,
}

impl Landing {
    /// Whether it's showing: for good, or until it slips back.
    fn shows(&self, ms: f32) -> bool {
        ms >= self.at || self.slips.is_some_and(|(at, back)| ms >= at && ms < back)
    }
}

/// Code that runs along a column, from a row to the one it lands on.
struct Shot {
    from: usize,
    to: usize,
    began: f32,
    letter: u32,
}

impl Shot {
    fn passes(&self, y: usize, line: f32) -> Option<f32> {
        let on_way = y >= self.from.min(self.to) && y <= self.from.max(self.to);
        on_way.then(|| self.began + y.abs_diff(self.from) as f32 * line)
    }
}

/// How letters wait and land, with what it goes by.
struct Letters {
    seed: u32,
    ink: Ink,
    dials: Dials,
    /// When the last of them has landed and settled.
    last: f32,
}

impl Letters {
    fn chance(&self, x: usize, y: usize, what: u32) -> f32 {
        chance(self.seed, x, y, what)
    }

    /// Percents as a part of 1.
    fn part(&self, dial: Dial) -> f32 {
        self.dials.at(dial) / 100.0
    }

    /// Everything but the letters fades towards the end: from 1 down to 0.
    fn left(&self, ms: f32) -> f32 {
        match self.dials.at(Out) {
            0.0 => 1.0,
            out => ((self.last - ms) / out).clamp(0.0, 1.0),
        }
    }

    /// `is`, or what's there before it has landed and settled.
    fn at(&self, x: usize, y: usize, ms: f32, landing: &Landing, is: &Cell) -> Cell {
        let slipped = landing.slips.is_some_and(|(_, back)| ms >= back);
        let at = match landing.slips {
            Some((at, _)) if !slipped => at,
            _ => landing.at,
        };
        if ms >= at {
            return self.landed(ms, at, is);
        }
        // Waiting: Japanese, changing, each in a tone of its own.
        let changes = (ms / self.dials.at(Churn) + self.chance(x, y, 63)) as u32;
        let letter = japanese(self.seed, x, y, changes + if slipped { 160 } else { 120 });
        let ink = self.part(Ink);
        let tone = 1.0 - self.part(Rough) * 0.55 * self.chance(x, y, 64);
        let faint = (0.2 + 0.8 * (ink * 2.0).min(1.0)) * tone;
        let fg = self
            .ink
            .faint(self.ink.lit(ink * 2.0 - 1.0), stepped(faint));
        let mut block = 0.0;
        if self.chance(x, y, 60) < self.part(Many) {
            let through = (ms - landing.from) / (landing.at - landing.from).max(1.0);
            block = self.part(Strong)
                * (1.0 - self.part(Rough) * 0.85 * self.chance(x, y, 61))
                * (if slipped { 0.6 } else { 1.0 })
                * (1.0 - self.part(Fade) * through.clamp(0.0, 1.0))
                * self.left(ms);
        }
        cell(letter, fg, self.ink.behind(block), false)
    }

    /// White as it lands, with a glow behind it, and then its own colour. A
    /// label's comes up behind it meanwhile.
    fn landed(&self, ms: f32, at: f32, is: &Cell) -> Cell {
        let lasts = self.dials.at(Flash).min(self.last - at);
        let mut cell = is.clone();
        if ms - at < lasts {
            let t = stepped((ms - at) / lasts);
            // The terminal's own colours can't be told, so one between.
            let own = rgb(is.fg).unwrap_or(self.ink.lit(0.35));
            let glow = self.part(Glow) * (1.0 - t) * self.left(ms);
            let behind = match rgb(is.bg) {
                Some(own) => colour(mix(self.ink.ground, own, t)),
                None if is.bg != Color::Reset => is.bg,
                None => self.ink.behind(glow),
            };
            cell.set_fg(colour(mix(self.ink.bright, own, t * t)))
                .set_bg(behind);
            cell.modifier.remove(Modifier::REVERSED);
            cell.modifier.set(Modifier::BOLD, t < 0.6);
        }
        cell
    }
}

/// Letters landing on a row that it isn't known what to write on, so they're
/// more code.
pub struct Code {
    letters: Letters,
    landings: Vec<Landing>,
}

impl Code {
    pub fn new(seed: u32, dials: Dials, ink: Ink, columns: usize) -> Code {
        let last = WAIT + (CODE + dials.at(After)).max(100.0);
        let landed = last - dials.at(Flash).min(80.0);
        // In any order, but for the last.
        let mut order: Vec<usize> = (0..columns).collect();
        let before = &mut order[..columns.saturating_sub(1)];
        before.sort_by(|a, b| chance(seed, *a, 0, 71).total_cmp(&chance(seed, *b, 0, 71)));
        // Nothing behind them: it's the last there is to see.
        let dials = dials.without(Strong).without(Glow);
        let mut landings: Vec<_> = (0..columns).map(|_| None).collect();
        for (i, x) in order.into_iter().enumerate() {
            landings[x] = Some(Landing {
                from: 0.0,
                at: WAIT + (landed - WAIT) * (i + 1) as f32 / columns as f32,
                slips: None,
            });
        }
        Code {
            letters: Letters {
                seed,
                ink,
                dials,
                last,
            },
            landings: landings.into_iter().flatten().collect(),
        }
    }

    pub fn ends(&self) -> f32 {
        self.letters.last
    }

    pub fn row(&self, ms: f32) -> Vec<Cell> {
        let letters = &self.letters;
        let cell = |(x, landing)| {
            let green = colour(letters.ink.green);
            let is = cell(code(letters.seed, x, 0, 40), green, Color::Reset, false);
            letters.at(x, 0, ms, landing, &is)
        };
        self.landings.iter().enumerate().map(cell).collect()
    }
}

/// The rain, over the whole screen.
pub struct Falling {
    letters: Letters,
    width: usize,
    height: usize,
    /// What's on the screen as it starts.
    app: Option<Buffer>,
    /// What it turns into, down to the prompt, if that's known.
    under: Option<Vec<Vec<Cell>>>,
    /// Of each letter in `under`, a row after another.
    landings: Vec<Option<Landing>>,
    /// Down or up each column.
    shots: Vec<Vec<Shot>>,
    /// If it's to be like the film, all there is to it.
    film: Option<Film>,
    ends: f32,
}

impl Falling {
    pub fn new(
        (seed, dials, ink): (u32, Dials, Ink),
        (width, height): (usize, usize),
        app: Option<Buffer>,
        under: Option<Vec<Vec<Cell>>>,
    ) -> Falling {
        let mut falling = Falling {
            letters: Letters {
                seed,
                ink,
                dials,
                last: 0.0,
            },
            width,
            height,
            app,
            under,
            landings: (0..width * height).map(|_| None).collect(),
            shots: (0..width).map(|_| Vec::new()).collect(),
            film: None,
            ends: 0.0,
        };
        if falling.letters.dials.is_film() {
            let film = Film::new(&falling);
            falling.ends = film.ends();
            falling.film = Some(film);
            return falling;
        }
        let gone = falling.gone();
        falling.ends = gone;
        if let Some(rows) = &falling.under {
            let lowest = rows.iter().rposition(|row| row.iter().any(seen));
            let lowest = lowest.unwrap_or(0);
            falling.land(lowest, gone);
        } else {
            // The last of it is too faint to see, so the terminal is back while
            // it's still leaving, not after a moment with nothing there.
            falling.ends = gone - falling.at(Tail) * 0.4;
        }
        falling
    }

    /// How long it lasts.
    pub fn ends(&self) -> f32 {
        self.ends
    }

    fn at(&self, dial: Dial) -> f32 {
        self.letters.dials.at(dial)
    }

    fn chance(&self, x: usize, y: usize, what: u32) -> f32 {
        self.letters.chance(x, y, what)
    }

    /// Whether code rains down this column. In the others the app fades.
    fn rains(&self, x: usize) -> bool {
        self.chance(x, 0, 4) < self.letters.part(Dense)
    }

    /// When the rain gets here, and how long it's the brightest: until the
    /// next row's is, but not for long where there are few of them. Each
    /// column starts when it likes and falls at a speed of its own.
    fn gets(&self, x: usize, y: usize) -> (f32, f32) {
        let from = self.chance(x, 0, 1) * self.at(Fall) * 0.3;
        let by = self.at(Fall) * (1.0 - 0.25 * self.chance(x, 0, 2));
        let row = (by - from) / self.height as f32;
        (from + y as f32 * row, row.min(40.0))
    }

    /// How long it's here for, where there's no letter to leave.
    fn stays(&self, x: usize, y: usize) -> f32 {
        let tail = self.at(Tail);
        if !self.rains(x) {
            return FADE.min(tail);
        }
        // Its tail leaves the rows one by one, all the way down.
        let leaves = tail + self.at(Fall) / self.height as f32 * (y + 1) as f32;
        leaves - tail * 0.35 * self.chance(x, 0, 3) - self.gets(x, y).0
    }

    /// When a letter here can be waiting, or a shot be seen.
    fn waits(&self, x: usize, y: usize) -> f32 {
        let (here, first) = self.gets(x, y);
        here + first * 2.2
    }

    /// When it can land.
    fn ready(&self, x: usize, y: usize) -> f32 {
        self.waits(x, y) + self.at(Delay)
    }

    fn app(&self, x: usize, y: usize) -> Option<&Cell> {
        let app = self.app.as_ref()?;
        let inside = x < app.area.width.into() && y < app.area.height.into();
        inside.then(|| &app[(x as u16, y as u16)])
    }

    fn letter(&self, x: usize, y: usize) -> Option<&Cell> {
        let is = self.under.as_ref()?.get(y)?.get(x)?;
        seen(is).then_some(is)
    }

    /// When the last of the rain has gone from where it leaves nothing.
    fn gone(&self) -> f32 {
        let mut gone = 0f32;
        for y in 0..self.height {
            for x in (0..self.width).filter(|x| self.letter(*x, y).is_none()) {
                let rains = self.rains(x);
                let faded = |app: &Cell| app.symbol() != " " || app.bg != Color::Reset;
                if rains || self.app(x, y).is_some_and(faded) {
                    let (here, first) = self.gets(x, y);
                    let first = if rains { first * 2.2 } else { 0.0 };
                    gone = gone.max(here + first.max(self.stays(x, y)));
                }
            }
        }
        gone
    }

    /// Work out when each letter lands, down to the `lowest` row's.
    fn land(&mut self, lowest: usize, gone: f32) {
        // Not before the rain can have got there.
        let (late, fall) = (self.at(Fall) * 0.3, self.at(Fall));
        let there = late + (fall - late) * lowest as f32 / self.height as f32;
        let last = (gone + self.at(After)).max(there + self.at(Delay) + 140.0);
        self.letters.last = last;
        self.ends = gone.max(last);
        // The end of the prompt is the last to, with just time for a flash.
        let end = last - self.at(Flash).min(80.0);
        let final_x = (0..self.width).rfind(|x| self.letter(*x, lowest).is_some());
        for x in 0..self.width {
            let rows: Vec<usize> = (0..=lowest)
                .filter(|y| self.letter(x, *y).is_some())
                .collect();
            self.land_column(x, &rows, end, (final_x == Some(x)).then_some(lowest));
            // And some that land nothing.
            for k in 0..(self.height as f32 * self.at(Extra) / 300.0).ceil() as usize {
                let y = (self.chance(x, k, 95) * self.height as f32) as usize;
                let from = self.ready(x, y);
                if from < end {
                    let at = self.between(from, end, self.chance(x, k, 96));
                    self.shoot(x, y, 300 + k as u32, at);
                }
            }
        }
    }

    /// `t` of the way through, but sooner the more that's to thin out.
    fn between(&self, from: f32, end: f32, t: f32) -> f32 {
        from + (end - from).max(0.0) * (1.0 - (1.0 - t).powf(self.at(Thin)))
    }

    /// Send code along a column to be at `y` by `at`. The rows it passes.
    fn shoot(&mut self, x: usize, y: usize, k: u32, at: f32) {
        let far = self.at(Reach) * (0.5 + self.chance(x, k as usize, 93));
        let far = far.round().max(1.0) as usize;
        let from = if self.chance(x, k as usize, 94) < self.letters.part(Up) {
            (y + far).min(self.height - 1)
        } else {
            y.saturating_sub(far)
        };
        let began = at - y.abs_diff(from) as f32 * self.at(Shoot);
        self.shots[x].push(Shot {
            from,
            to: y,
            began,
            letter: k,
        });
    }

    /// Land the letters of a column on these rows, in any order, but for the
    /// `very_last`.
    fn land_column(&mut self, x: usize, rows: &[usize], end: f32, very_last: Option<usize>) {
        let mut landed = vec![None; self.height];
        let mut k = 0;
        if let Some(y) = very_last {
            landed[y] = Some(end);
            self.shoot(x, y, k, end);
            k += 1;
        }
        let mut order = rows.to_vec();
        order.sort_by(|a, b| self.chance(x, *a, 71).total_cmp(&self.chance(x, *b, 71)));
        for y in order {
            if landed[y].is_some() {
                continue;
            }
            let at = self.between(self.ready(x, y).min(end), end, self.chance(x, y, 72));
            landed[y] = Some(at);
            self.shoot(x, y, k, at);
            k += 1;
            // Others can land as it goes by.
            let line = self.at(Shoot);
            for z in rows
                .iter()
                .copied()
                .filter(|z| landed[*z].is_none())
                .collect::<Vec<_>>()
            {
                let passes = self.shots[x].last().and_then(|shot| shot.passes(z, line));
                let lucky = self.chance(x, z * 50 + k as usize, 73) < self.letters.part(Carry);
                landed[z] = passes.filter(|at| lucky && *at >= self.ready(x, z));
            }
        }
        for &y in rows {
            let Some(mut at) = landed[y] else { continue };
            let back = at + self.at(Peek) * (0.7 + 0.6 * self.chance(x, y, 82));
            let mut slips = None;
            let slippery = self.chance(x, y, 81) < self.letters.part(Slip);
            if very_last != Some(y) && slippery && end - back > 80.0 {
                slips = Some((at, back));
                at = back + 60.0 + (end - back - 60.0) * self.chance(x, y, 83);
                self.shoot(x, y, k, at);
                k += 1;
            }
            self.landings[y * self.width + x] = Some(Landing {
                from: self.waits(x, y),
                at,
                slips,
            });
        }
    }

    /// What's here `ms` into it. None until the rain gets here, while the app
    /// still shows.
    fn cell(&self, x: usize, y: usize, ms: f32) -> Option<Cell> {
        if ms >= self.ends {
            return Some(self.letter(x, y).cloned().unwrap_or_default());
        }
        if let Some(film) = &self.film {
            return film.cell(self, x, y, ms);
        }
        let (here, first) = self.gets(x, y);
        let age = ms - here;
        if age < 0.0 {
            return None;
        }
        let under = self.fallen(x, y, ms, (age, first));
        let shoots = self.under.is_some() && ms >= self.waits(x, y);
        Some(
            match shoots.then(|| self.shot(x, y, ms, under.bg)).flatten() {
                Some(shot) => shot,
                None => under,
            },
        )
    }

    /// The newest shot over this place, on what's behind it: white, and then
    /// what trails after it. Letters that show stay in front.
    fn shot(&self, x: usize, y: usize, ms: f32, bg: Color) -> Option<Cell> {
        let landing = self.landings[y * self.width + x].as_ref();
        if landing.is_some_and(|landing| landing.shows(ms)) {
            return None;
        }
        let head = self.at(Shoot).max(16.0);
        let seen = self.waits(x, y)..=ms;
        let (when, shot) = self.shots[x]
            .iter()
            .filter_map(|shot| Some((shot.passes(y, self.at(Shoot))?, shot)))
            .filter(|(when, _)| seen.contains(when) && ms - when < head.max(self.at(Trail)))
            .max_by(|(a, _), (b, _)| a.total_cmp(b))?;
        let letter = code(self.letters.seed, x, y, 200 + shot.letter);
        let (age, left, ink) = (ms - when, self.letters.left(ms), self.letters.ink);
        if age < head {
            let fg = ink.faint(ink.bright, stepped(0.25 + 0.75 * left));
            return Some(cell(letter, fg, bg, true));
        }
        let t = age / self.at(Trail).min(self.letters.last - when).max(1.0);
        let faint = (0.35 + 0.65 * self.letters.part(Bright)) * (1.0 - 0.75 * t * t) * left;
        let fg = ink.faint(ink.lit(stepped(0.6 - t * 1.5)), stepped(faint));
        (t < 1.0).then(|| cell(letter, fg, bg, t < 0.3))
    }

    /// What's here once the rain is, but for any shot: how long it has been,
    /// and how long it's the brightest.
    fn fallen(&self, x: usize, y: usize, ms: f32, (age, first): (f32, f32)) -> Cell {
        let ink = self.letters.ink;
        let green = |t: f32| ink.faint(ink.green, t);
        let rain = |step: u32, fg| {
            let letter = code(self.letters.seed, x, y, 10 + step);
            cell(letter, fg, Color::Reset, step < 2)
        };
        let rains = self.rains(x);
        if rains && age < first {
            return rain(0, colour(ink.lit(1.0)));
        }
        if rains && age < first * 2.2 {
            return rain(1, colour(ink.lit(0.5)));
        }
        let landing = self.landings[y * self.width + x].as_ref();
        if let (Some(is), Some(landing), true) = (self.letter(x, y), landing, age >= first) {
            return self.letters.at(x, y, ms, landing, is);
        }
        let stays = self.stays(x, y);
        if !rains {
            return self.app_fading(x, y, age / stays, rain);
        }
        if age >= stays {
            return Cell::default();
        }
        let step = (age / stays * 4.0).min(3.0) as u32;
        let dusk = self.letters.part(Dusk);
        let bright = if step == 0 { 0.5 + dusk / 2.0 } else { dusk };
        rain(2 + step, green((1.0 - 0.2 * step as f32) * bright))
    }

    /// The app's own letter, `t` of the way gone: green, then a symbol, then a
    /// fainter one. Nothing where it had none.
    fn app_fading(&self, x: usize, y: usize, t: f32, rain: impl Fn(u32, Color) -> Cell) -> Cell {
        let ink = self.letters.ink;
        let step = (t * 4.0) as u32;
        let Some(own) = self.app(x, y).filter(|_| step < 4) else {
            return Cell::default();
        };
        let behind = rgb(own.bg);
        let mut cell = match (own.symbol(), step) {
            (" ", _) => Cell::default(),
            // Half of a wide letter can't be drawn without the other.
            (letter, 0) if Span::raw(letter).width() == 1 => {
                let mut cell = own.clone();
                let lit = if behind.is_some() { 1.0 } else { 0.3 };
                cell.set_fg(colour(ink.lit(lit)));
                cell
            }
            // A label goes as an empty box.
            _ if behind.is_some() => Cell::default(),
            _ => {
                let bright = [1.0, 1.0, 0.7, 0.35][step as usize];
                rain(1 + step, ink.faint(ink.green, bright))
            }
        };
        if let Some(behind) = behind {
            cell.set_bg(colour(mix(behind, ink.ground, (step + 1) as f32 / 4.0)));
        }
        cell
    }

    /// What's changed `ms` into it since it looked like `shown`, which is
    /// brought up to date.
    pub fn changes<'a>(&self, shown: &'a mut [Option<Cell>], ms: f32) -> Vec<(u16, u16, &'a Cell)> {
        let mut changed = Vec::new();
        for (i, was) in shown.iter_mut().enumerate() {
            let (x, y) = (i % self.width, i / self.width);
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::layout::Rect;
    use ratatui::style::Style;

    const INK: Ink = Ink {
        green: GREEN,
        bright: [242.0, 255.0, 246.0],
        ground: [15.0, 18.0, 27.0],
    };

    fn rows(text: &str) -> Vec<Vec<Cell>> {
        let cell = |c| cell(c, Color::Reset, Color::Reset, false);
        let cells = |line: &str| line.chars().map(cell).collect();
        text.lines().map(cells).collect()
    }

    /// On an app that says "a" all over, with this under it.
    fn falling(
        seed: u32,
        dials: &str,
        (width, height): (usize, usize),
        under: Option<&str>,
    ) -> Falling {
        let all = Rect::new(0, 0, width as u16, height as u16);
        Falling::new(
            (seed, Dials::read(dials).unwrap_or_default(), INK),
            (width, height),
            Some(Buffer::filled(all, Cell::new("a"))),
            under.map(rows),
        )
    }

    const UNDER: &str = "me@mac ~ % ls\nMusic Films\n\nme@mac ~ % transclip\n✓ A video\nme@mac ~ %";

    fn is_japanese(cell: &Cell) -> bool {
        let letter = cell.symbol().chars().next().unwrap();
        KATAKANA.contains(&letter.into())
    }

    fn frames(falling: &Falling) -> impl Iterator<Item = f32> + use<> {
        (0..=falling.ends() as u16 / 16).map(|frame| f32::from(frame) * 16.0)
    }

    /// It never goes back to the app, and ends as what's under it.
    fn ends_well(falling: &Falling, said: &str) {
        for y in 0..falling.height {
            for x in 0..falling.width {
                let mut here = false;
                for ms in frames(falling) {
                    let cell = falling.cell(x, y, ms);
                    assert!(cell.is_some() || !here, "{said}: the app's back at {x},{y}");
                    here = cell.is_some();
                }
                let is = falling.letter(x, y).cloned().unwrap_or_default();
                assert_eq!(falling.cell(x, y, falling.ends()), Some(is), "{said}");
            }
        }
    }

    #[test]
    fn it_leaves_what_is_under_the_app_and_none_of_the_app() {
        for seed in 0..6 {
            for size in [(1, 1), (3, 40), (50, 30), (90, 6)] {
                let under = if size.1 < 6 { "$" } else { UNDER };
                for dials in ["", "film=1"] {
                    ends_well(&falling(seed, dials, size, None), "bare");
                    ends_well(&falling(seed, dials, size, Some(under)), "tmux");
                    ends_well(&falling(seed, dials, size, Some("")), "nothing");
                }
            }
        }
    }

    #[test]
    fn it_ends_well_with_every_dial_at_either_end() {
        let film = crate::rain::Dials::film();
        let all = [Dials::default(), film].map(|from| from.used().map(move |a| (from.clone(), a)));
        for (from, about) in all.into_iter().flatten() {
            for to in [about.least, about.most] {
                let mut rain = crate::rain::Rain::default();
                rain.change(from.clone());
                while rain.dials().along(about.dial) != f32::from(to == about.most) {
                    rain.turn(about.dial, to == about.most);
                }
                for under in [None, Some(UNDER)] {
                    let size = (24, 12);
                    let app = Buffer::filled(Rect::new(0, 0, 24, 12), Cell::new("a"));
                    let given = (5, rain.dials(), INK);
                    let falling = Falling::new(given, size, Some(app), under.map(rows));
                    ends_well(&falling, &format!("{} at {to}", about.name));
                }
            }
        }
    }

    #[test]
    fn a_letter_is_japanese_until_it_lands_white() {
        let falling = falling(3, "", (30, 30), Some(UNDER));
        let mut waited = 0;
        for y in 0..30 {
            for x in (0..30).filter(|x| falling.letter(*x, y).is_some()) {
                let is = falling.letter(x, y).unwrap().symbol();
                let landing = falling.landings[y * 30 + x].as_ref().unwrap();
                let bare = |ms| falling.fallen(x, y, ms, (ms - falling.gets(x, y).0, 0.0));
                let from = landing.from as u16;
                for ms in (from..landing.at as u16).step_by(16) {
                    assert!(is_japanese(&bare(f32::from(ms))), "{ms} at {x},{y}");
                    waited += 1;
                }
                let landed = falling.cell(x, y, landing.at).unwrap();
                assert_eq!((landed.symbol(), landed.fg), (is, colour(INK.bright)));
                assert_eq!(landed.bg, Color::Reset, "a glow at {x},{y}");
            }
        }
        assert!(waited > 500, "{waited}");
    }

    /// A label is one block of colour, with its spaces, before it's over: it
    /// isn't left to the terminal to fill them in as the full screen closes.
    #[test]
    fn a_label_is_filled_in_with_its_spaces() {
        let label = Color::Rgb(100, 200, 150);
        let ways = [label, Color::Indexed(2)].map(|own| [(own, ""), (own, "film=1")]);
        for (own, dials) in ways.into_iter().flatten() {
            let mut under = rows(&["ls  NEEDS YOU  x"; 12].join("\n"));
            for cell in under.iter_mut().flat_map(|row| &mut row[3..14]) {
                cell.set_bg(own).set_fg(Color::Black);
            }
            let all = Rect::new(0, 0, 20, 14);
            let app = Some(Buffer::filled(all, Cell::new("a")));
            let given = (5, Dials::read(dials).unwrap_or_default(), INK);
            let falling = Falling::new(given, (20, 14), app, Some(under));
            let at = |x, y, ms| falling.cell(x, y, ms).unwrap();
            if falling.film.is_some() {
                for (y, x) in (0..12).flat_map(|y| (3..14).map(move |x| (y, x))) {
                    assert_eq!(at(x, y, falling.ends() - 1.0).bg, own, "{x} {y}");
                }
                continue;
            }
            for (y, x) in (0..12).flat_map(|y| (3..14).map(move |x| (y, x))) {
                let landing = falling.landings[y * 20 + x].as_ref().expect("never lands");
                assert_eq!(at(x, y, falling.letters.last - 1.0).bg, own, "{x} {y}");
                // Nor all at once as it lands, where the colour can be told.
                if own == label && landing.at + 300.0 < falling.letters.last {
                    let halfway = at(x, y, landing.at + 140.0).bg;
                    assert!(halfway != own && halfway != Color::Reset, "{halfway}");
                }
            }
        }
    }

    /// As in the film, most of the rain has gone by the time the letters are
    /// lit, by a stream that goes on past them. The prompt's last is the last.
    #[test]
    fn in_film_letters_are_lit_in_the_dark() {
        let under = [UNDER; 6].join("\n");
        let falling = falling(3, "film=1", (59, 36), Some(&under));
        let all = || (0..36).flat_map(|y| (0..59).map(move |x| (x, y)));
        let is_code = |x, y, ms| {
            let cell = falling.cell(x, y, ms);
            cell.is_some_and(|cell| cell.symbol() != " " && cell.symbol() != "a")
                && falling.letter(x, y).map(Cell::symbol)
                    != Some(falling.cell(x, y, ms).unwrap().symbol())
        };
        let full =
            |ms: f32| all().filter(|(x, y)| is_code(*x, *y, ms)).count() as f32 / (59.0 * 36.0);
        let film = falling.film.as_ref().unwrap();
        let lit = all().filter_map(|(x, y)| {
            falling.letter(x, y)?;
            Some((film.lights(x, y).unwrap(), x, y))
        });
        let mut lit: Vec<_> = lit.collect();
        lit.sort_by(|a, b| a.0.total_cmp(&b.0));
        let most = frames(&falling).map(full).fold(0.0, f32::max);
        let middle = full(lit[lit.len() / 2].0);
        assert!(
            most > 0.3 && middle < most * 0.6,
            "{most} and then {middle}"
        );
        let (at, x, y) = lit[lit.len() - 1];
        assert_eq!((y, x), (35, 9));
        assert_eq!(falling.ends(), at + 420.0);
        for (at, x, y) in lit {
            let cell = falling.cell(x, y, at).unwrap();
            assert_eq!(cell.symbol(), falling.letter(x, y).unwrap().symbol());
            assert_eq!(cell.fg, colour(INK.bright));
        }
    }

    /// Green behind the letters is only for while they wait: as they settle
    /// it would be all there is to look at.
    #[test]
    fn nothing_is_left_behind_the_letters_as_it_finishes() {
        let under = ["ls -l /Users/me"; 30].join("\n");
        let behind = |falling: &Falling, ms: f32| -> f32 {
            let cells = (0..40 * 30).filter_map(|i| falling.cell(i % 40, i / 40, ms));
            // Not what the app had, which is gone by then.
            cells
                .filter_map(|cell| rgb(cell.bg))
                .map(|bg| bg[1] - INK.ground[1])
                .sum()
        };
        let falling = falling(3, "", (40, 30), Some(&under));
        let last = falling.letters.last;
        let most = frames(&falling)
            .map(|ms| behind(&falling, ms))
            .fold(0.0, f32::max);
        assert!(most > 1000.0, "no blocks at all: {most}");
        let mut was = most;
        for before in [400.0, 300.0, 200.0, 100.0] {
            let now = behind(&falling, last - before);
            assert!(now < was, "{before} ms before: {now}, from {was}");
            was = now;
        }
        assert!(behind(&falling, last - 200.0) < most * 0.05);
        assert_eq!(behind(&falling, last - 50.0), 0.0);
        // Nor on the row for a prompt that isn't known, however it's set.
        let dials = Dials::read("glow=100 strong=100 many=100").unwrap();
        let code = Code::new(3, dials, INK, 12);
        for ms in 0..code.ends() as u16 {
            assert!(
                code.row(ms.into())
                    .iter()
                    .all(|cell| cell.bg == Color::Reset)
            );
        }
    }

    #[test]
    fn letters_land_in_no_order_but_the_prompts_last_is_the_last() {
        let falling = falling(3, "", (40, 40), Some(&["ls -l /Users/me"; 30].join("\n")));
        let at = |x: usize, y: usize| falling.landings[y * 40 + x].as_ref().unwrap().at;
        let row: Vec<f32> = [0, 1, 3, 4, 6, 7, 8].iter().map(|x| at(*x, 9)).collect();
        assert!(
            !row.is_sorted() && !row.is_sorted_by(|a, b| a > b),
            "{row:?}"
        );
        let latest = falling.landings.iter().flatten().map(|l| l.at);
        assert_eq!(at(14, 29), latest.fold(0.0, f32::max));
        // As it was chosen, that's before the last of the rain goes.
        assert_eq!(falling.letters.last, falling.ends() - 340.0);
    }

    #[test]
    fn a_shot_runs_down_or_up_to_each_letter_and_fades_behind() {
        for (dials, down) in [("up=0", true), ("up=100", false)] {
            let falling = falling(3, dials, (12, 30), Some(&["me@mac ~ %"; 20].join("\n")));
            let shots = || falling.shots.iter().flatten();
            assert_eq!(shots().count(), 20 * 8);
            for (x, shots) in falling.shots.iter().enumerate() {
                for shot in shots {
                    assert_eq!(shot.from <= shot.to, down, "{dials}");
                    let line = falling.at(Shoot);
                    let at = shot.passes(shot.to, line).unwrap();
                    let landing = falling.landings[shot.to * 12 + x].as_ref().unwrap();
                    assert!((at - landing.at).abs() < 0.1, "{at} {}", landing.at);
                }
            }
        }
        // White, and then fainter and fainter until it's gone.
        let falling = falling(3, "out=0", (40, 30), Some("$"));
        let falling = Falling {
            shots: vec![Vec::from([Shot {
                from: 5,
                to: 9,
                began: 900.0,
                letter: 1,
            }])],
            ..falling
        };
        let fg = |ms: f32| {
            falling
                .shot(0, 7, 918.0 + ms, Color::Reset)
                .map(|cell| cell.fg)
        };
        assert_eq!(fg(-1.0), None);
        assert_eq!(fg(0.0), Some(colour(INK.bright)));
        let green = |ms| rgb(fg(ms).unwrap()).unwrap()[1];
        assert!(green(20.0) > green(150.0) && green(150.0) > green(280.0));
        assert_eq!(fg(291.0), None);
    }

    #[test]
    fn some_letters_slip_back_if_that_is_chosen() {
        let under = ["me@mac ~ %"; 20].join("\n");
        let slips = |dials| {
            let falling = falling(3, dials, (12, 30), Some(&under));
            let all = falling.landings.iter().flatten();
            all.filter(|landing| landing.slips.is_some()).count()
        };
        assert_eq!(slips(""), 0);
        assert!(
            (20..150).contains(&slips("slip=60")),
            "{}",
            slips("slip=60")
        );
    }

    #[test]
    fn code_lands_on_a_row_that_is_not_known() {
        for columns in [0, 1, 12] {
            let code = Code::new(9, Dials::default(), INK, columns);
            assert!(code.ends() <= 230.0);
            assert!(code.row(0.0).iter().all(is_japanese));
            let last = code.row(code.ends());
            assert_eq!(last.len(), columns);
            assert!(last.iter().all(|cell| cell.fg == colour(INK.green)));
        }
    }

    #[test]
    fn a_frame_changes_colour_as_seldom_as_it_can() {
        let falling = falling(9, "", (60, 30), Some(&["ls -l /Users"; 30].join("\n")));
        let mut shown = vec![None; 60 * 30];
        let mut screen = Buffer::empty(Rect::new(0, 0, 60, 30));
        for ms in frames(&falling) {
            let changes = falling.changes(&mut shown, ms);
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
    fn code_never_takes_more_than_one_column() {
        for x in 0..500 {
            for letter in [code(7, x, 0, 0), japanese(7, x, 0, 0)] {
                assert_eq!(Span::raw(letter.to_string()).width(), 1);
            }
        }
    }

    /// Else there's a moment with nothing to see before the terminal's back.
    #[test]
    fn where_nothing_is_known_it_ends_with_rain_still_at_the_bottom() {
        for (w, h) in [(59, 55), (59, 30), (84, 26), (200, 60)] {
            let app = Buffer::with_lines((0..h).map(|_| "x".repeat(w)));
            let falling = Falling::new((9, Dials::default(), INK), (w, h), Some(app), None);
            let left = |y| {
                let seen = |x: &usize| {
                    let cell = falling.cell(*x, y, falling.ends() - 1.0);
                    cell.is_none_or(|cell| cell.symbol() != " ")
                };
                (0..w).filter(seen).count()
            };
            assert!(left(h - 1) > w / 3, "{w}x{h}: {} left", left(h - 1));
            // It has left the rest.
            assert_eq!((0..h / 2).map(left).sum::<usize>(), 0, "{w}x{h}");
        }
    }
}
