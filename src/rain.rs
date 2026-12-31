//! How it rains as Transclip is left (see `falling`): what can be changed
//! about it, and profiles of that with names, kept with the other settings.

use crate::text;

/// Something about the rain that can be changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dial {
    Up,
    Reach,
    Shoot,
    Carry,
    Extra,
    Trail,
    Bright,
    Flash,
    Glow,
    Slip,
    Peek,
    Delay,
    Thin,
    Out,
    After,
    Churn,
    Ink,
    Strong,
    Rough,
    Many,
    Fade,
    Fall,
    Tail,
    Dusk,
    Dense,
    Speed,
}

/// What a dial's number is of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Unit {
    Percent,
    Lines,
    Ms,
    MsALine,
    /// After the first rain.
    MsLater,
    /// Before or after the last of the rain has gone.
    MsFromEnd,
    /// Kept as a whole number all the same.
    Hundredths,
}

impl Unit {
    /// What it's kept as, for one of it.
    fn one(self) -> f32 {
        if self == Unit::Hundredths { 100.0 } else { 1.0 }
    }
}

pub struct About {
    pub dial: Dial,
    /// What it's kept as.
    word: &'static str,
    pub name: &'static str,
    pub least: i16,
    pub most: i16,
    step: i16,
    start: i16,
    unit: Unit,
    pub help: &'static str,
}

const COUNT: usize = 26;

const fn dial(
    dial: Dial,
    word: &'static str,
    name: &'static str,
    // The least and the most it can be, how far a step goes, and how it starts.
    [least, most, step, start]: [i16; 4],
    unit: Unit,
    help: &'static str,
) -> About {
    About {
        dial,
        word,
        name,
        least,
        most,
        step,
        start,
        unit,
        help,
    }
}

/// In the order of `Dial`, a section after another.
#[rustfmt::skip]
pub static DIALS: [About; COUNT] = {
    use Dial::*;
    use Unit::*;
    [
        dial(Up, "up", "Shots going up", [0, 100, 5, 0], Percent, "At 0 they all go down. At 100 they all go up."),
        dial(Reach, "reach", "Length of each shot", [1, 30, 1, 30], Lines, "How far each one goes before it stops on a letter."),
        dial(Shoot, "shoot", "Speed of each shot", [3, 40, 1, 9], MsALine, "Lower is faster."),
        dial(Carry, "carry", "Letters landed on the way", [0, 100, 5, 0], Percent, "Higher means fewer shots, each landing more letters."),
        dial(Extra, "extra", "Extra shots in empty space", [0, 100, 5, 0], Percent, "They land nothing. They fill the gaps around the words."),
        dial(Trail, "trail", "Trail behind each one", [0, 600, 10, 290], Ms, "How long it takes to fade."),
        dial(Bright, "bright", "Brightness of the trail", [0, 100, 5, 65], Percent, "Higher is brighter."),
        dial(Flash, "flash", "It flashes for", [0, 500, 10, 280], Ms, "White at first, then settling into its own colour."),
        dial(Glow, "glow", "Glow around it", [0, 100, 5, 0], Percent, "Green behind it as it lands. At 0 there's none."),
        dial(Slip, "slip", "Letters that slip back", [0, 100, 5, 0], Percent, "They turn Japanese again until another shot lands them."),
        dial(Peek, "peek", "Those show first for", [40, 500, 20, 40], Ms, "How long before they slip back."),
        dial(Delay, "delay", "Shots start", [0, 600, 20, 220], MsLater, "How soon they follow the first rain down."),
        dial(Thin, "thin", "Fewer shots near the end", [100, 400, 25, 175], Hundredths, "At 1 they keep the same pace until the last letter."),
        dial(Out, "out", "Fade out over the last", [0, 1200, 20, 460], Ms, "The shots and the glow all fade together."),
        dial(After, "after", "All in place", [-400, 800, 20, -340], MsFromEnd, "0 is the moment the last of the rain goes."),
        dial(Churn, "churn", "They change every", [40, 800, 20, 40], Ms, "Lower looks more frantic, and sends more over SSH."),
        dial(Ink, "ink", "Brightness of characters", [0, 100, 5, 55], Percent, "Higher is brighter."),
        dial(Strong, "strong", "Brightness of blocks", [0, 100, 5, 50], Percent, "At 0 there are no blocks."),
        dial(Rough, "rough", "Different tones", [0, 100, 5, 70], Percent, "How much one differs from the next."),
        dial(Many, "many", "Characters with a block", [0, 100, 5, 50], Percent, "The rest have nothing behind them."),
        dial(Fade, "fade", "Fade nearer the end", [0, 100, 5, 100], Percent, "How much each block fades before its letter lands."),
        dial(Fall, "fall", "Reaches the bottom in", [400, 2500, 50, 1650], Ms, "Lower is faster."),
        dial(Tail, "tail", "Length of the tail", [150, 1500, 25, 700], Ms, "A longer one stays on the screen for longer."),
        dial(Dusk, "dusk", "Brightness of the tail", [0, 100, 5, 35], Percent, "Lower makes the shots stand out more."),
        dial(Dense, "dense", "Columns with rain", [10, 100, 5, 65], Percent, "In the rest, what was there fades."),
        dial(Speed, "speed", "Whole animation", [50, 200, 5, 105], Percent, "Higher is faster."),
    ]
};

impl Dial {
    pub fn about(self) -> &'static About {
        &DIALS[self as usize]
    }

    pub fn section(self) -> &'static str {
        use Dial::*;
        match self {
            Up | Reach | Shoot | Carry | Extra | Trail | Bright => "Shots that land the letters",
            Flash | Glow | Slip | Peek => "When a letter lands",
            Delay | Thin | Out | After => "Timing",
            Churn | Ink | Strong | Rough | Many | Fade => "Letters still waiting",
            Fall | Tail | Dusk | Dense | Speed => "First wave of rain",
        }
    }

    /// Whether it's only seen where it's known what's under the app, so that
    /// letters land on it.
    pub fn needs_letters(self) -> bool {
        use Dial::*;
        matches!(
            self,
            Up | Reach
                | Shoot
                | Carry
                | Extra
                | Trail
                | Bright
                | Glow
                | Slip
                | Peek
                | Delay
                | Thin
                | Strong
                | Many
                | Fade
        )
    }
}

/// What every dial's at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dials([i16; COUNT]);

impl Dials {
    /// Percents are out of 100, and times in ms.
    pub fn at(&self, dial: Dial) -> f32 {
        f32::from(self.0[dial as usize]) / dial.about().unit.one()
    }

    /// Between its least, 0, and its most, 1.
    pub fn along(&self, dial: Dial) -> f32 {
        let about = dial.about();
        let part = |to: i16| f32::from(to - about.least);
        part(self.0[dial as usize]) / part(about.most)
    }

    /// As the page says it.
    pub fn says(&self, dial: Dial) -> String {
        let n = self.at(dial);
        match dial.about().unit {
            Unit::Percent => format!("{n}%"),
            Unit::Lines if n == 1.0 => "1 line".into(),
            Unit::Lines => format!("{n} lines"),
            Unit::Ms => format!("{n} ms"),
            Unit::MsALine => format!("{n} ms a line"),
            Unit::MsLater if n == 0.0 => "At once".into(),
            Unit::MsLater => format!("{n} ms later"),
            Unit::MsFromEnd if n < 0.0 => format!("{} ms before", -n),
            Unit::MsFromEnd if n == 0.0 => "With the rain".into(),
            Unit::MsFromEnd => format!("{n} ms after"),
            Unit::Hundredths => n.to_string(),
        }
    }

    /// "up=0 reach=30 …", as it's kept, and as the demo gives it. Those
    /// that aren't there are as they start. None if it has none of them.
    pub fn read(text: &str) -> Option<Dials> {
        let mut dials = Dials::default();
        let mut any = false;
        for (word, number) in text.split_whitespace().filter_map(|w| w.split_once('=')) {
            let about = DIALS.iter().find(|about| about.word == word);
            let number = number.parse::<f32>().ok().filter(|n| n.is_finite());
            if let (Some(about), Some(number)) = (about, number) {
                let (least, most) = (about.least.into(), about.most.into());
                let number = (number * about.unit.one()).clamp(least, most);
                dials.0[about.dial as usize] = number.round() as i16;
                any = true;
            }
        }
        any.then_some(dials)
    }

    /// With this one at its least.
    pub fn without(mut self, dial: Dial) -> Dials {
        self.0[dial as usize] = dial.about().least;
        self
    }

    fn written(&self) -> String {
        let all = DIALS
            .iter()
            .map(|d| format!("{}={}", d.word, self.at(d.dial)));
        all.collect::<Vec<_>>().join(" ")
    }
}

impl Default for Dials {
    fn default() -> Dials {
        Dials(std::array::from_fn(|i| DIALS[i].start))
    }
}

/// The name of the profile that it starts with, which is never changed.
pub const START: &str = "Default";

/// How long a profile's name can be.
const LONGEST: usize = 24;

const TAKEN: &str = "Default always stays as it is.";

/// A name as it's kept, if it can be one.
fn named(name: &str) -> Result<String, &'static str> {
    let name = text::strip_controls(name).replace(['\n', '\t'], " ");
    let name: String = name.trim().chars().take(LONGEST).collect();
    match name.trim_end() {
        "" => Err("Type a name for it."),
        name if name.eq_ignore_ascii_case(START) => Err(TAKEN),
        name => Ok(name.to_string()),
    }
}

/// Whether it rains, and which profile it goes by.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rain {
    pub on: bool,
    saved: Vec<(String, Dials)>,
    /// Changed from a profile, and not saved as one.
    unsaved: Option<Dials>,
    /// Which of `Default`, then those saved, then the one that isn't.
    using: usize,
}

impl Default for Rain {
    fn default() -> Rain {
        Rain {
            on: true,
            saved: Vec::new(),
            unsaved: None,
            using: 0,
        }
    }
}

impl Rain {
    /// What its lines in the file start with.
    pub const KEYS: [&str; 4] = ["rain", "rain_saved", "rain_unsaved", "rain_using"];

    pub fn dials(&self) -> Dials {
        match self.using.checked_sub(1) {
            None => Dials::default(),
            Some(i) => match self.saved.get(i) {
                Some((_, dials)) => dials.clone(),
                None => self.unsaved.clone().unwrap_or_default(),
            },
        }
    }

    /// The profile in use. None if it isn't saved as one.
    pub fn name(&self) -> Option<&str> {
        match self.using.checked_sub(1) {
            None => Some(START),
            Some(i) => self.saved.get(i).map(|(name, _)| name.as_str()),
        }
    }

    /// Whether the one in use can be renamed and deleted.
    pub fn can_be_renamed(&self) -> bool {
        self.using > 0 && self.name().is_some()
    }

    /// Whether there's one saved with this name, as it would be kept.
    pub fn has(&self, name: &str) -> bool {
        named(name).is_ok_and(|name| self.find(&name).is_some())
    }

    fn find(&self, name: &str) -> Option<usize> {
        let name = name.trim().to_lowercase();
        let mut names = self.saved.iter().map(|(saved, _)| saved.to_lowercase());
        names.position(|saved| saved == name)
    }

    /// The next profile, or the one before, round to the other end.
    pub fn along(&mut self, forward: bool) {
        let all = 1 + self.saved.len() + usize::from(self.unsaved.is_some());
        let step = if forward { 1 } else { all - 1 };
        self.using = (self.using + step) % all;
    }

    pub fn turn(&mut self, dial: Dial, forward: bool) {
        let about = dial.about();
        let mut dials = self.dials();
        let at = &mut dials.0[dial as usize];
        let step = if forward { about.step } else { -about.step };
        *at = (*at + step).clamp(about.least, about.most);
        self.change(dials);
    }

    /// Put a dial back as it starts.
    pub fn reset(&mut self, dial: Dial) {
        let mut dials = self.dials();
        dials.0[dial as usize] = dial.about().start;
        self.change(dials);
    }

    /// Go by these. A profile that's just them is used, if there is one: the
    /// one in use, first.
    pub fn change(&mut self, dials: Dials) {
        if dials == self.dials() {
            return;
        }
        let saved = self.saved.iter().position(|(_, saved)| *saved == dials);
        let same = match saved {
            _ if dials == Dials::default() => Some(0),
            saved => saved.map(|i| i + 1),
        };
        self.unsaved = same.is_none().then_some(dials);
        self.using = same.unwrap_or(self.saved.len() + 1);
    }

    /// Save the dials as they are under this name, in place of any that has
    /// it. Why not, if it can't be.
    pub fn save(&mut self, name: &str) -> Result<(), &'static str> {
        let name = named(name)?;
        let dials = self.dials();
        if self.name().is_none() {
            self.unsaved = None;
        }
        let at = self.find(&name).unwrap_or_else(|| {
            self.saved.push(Default::default());
            self.saved.len() - 1
        });
        self.saved[at] = (name, dials);
        self.using = at + 1;
        Ok(())
    }

    pub fn rename(&mut self, name: &str) -> Result<(), &'static str> {
        let name = named(name)?;
        if !self.can_be_renamed() {
            return Err(TAKEN);
        }
        let at = self.using - 1;
        if self.find(&name).is_some_and(|other| other != at) {
            return Err("Another profile has that name.");
        }
        self.saved[at].0 = name;
        Ok(())
    }

    /// Delete the one in use.
    pub fn delete(&mut self) {
        if self.can_be_renamed() {
            self.saved.remove(self.using - 1);
            self.using = 0;
        }
    }

    /// As it starts, but none that's saved is lost.
    pub fn restore(&mut self) {
        (self.on, self.using) = (true, 0);
    }

    /// These, with what another Transclip has kept since: `was` is what was in
    /// the file, and `now` is what's there now. A profile is lost only if it's
    /// deleted or saved over here, and what isn't changed here is as it is now.
    pub fn with_kept_since(self, was: &Rain, now: Rain) -> Rain {
        if now == *was {
            return self;
        }
        if self == *was {
            return now;
        }
        let name = self.name().map(str::to_string);
        let on = if self.on == was.on { now.on } else { self.on };
        let mut rain = Rain { on, ..now };
        // Deleted or renamed here, and the same there as it was.
        rain.saved
            .retain(|kept| self.has(&kept.0) || !was.saved.contains(kept));
        for new in self.saved.iter().filter(|p| !was.saved.contains(p)) {
            // Only the capitals of its name are changed here.
            let renamed = was.find(&new.0).is_some_and(|i| was.saved[i].1 == new.1);
            match rain.find(&new.0) {
                Some(at) if renamed => rain.saved[at].0 = new.0.clone(),
                Some(at) => rain.saved[at] = new.clone(),
                None => rain.saved.push(new.clone()),
            }
        }
        if self.unsaved != was.unsaved {
            rain.unsaved = self.unsaved;
        }
        rain.using = match name {
            Some(name) => rain.find(&name).map_or(0, |i| i + 1),
            None if rain.unsaved.is_some() => rain.saved.len() + 1,
            None => 0,
        };
        rain
    }

    /// From the lines of the file.
    pub fn read(kept: &str) -> Rain {
        let mut rain = Rain::default();
        let mut using = START.to_string();
        for (key, value) in kept.lines().filter_map(|line| line.split_once('=')) {
            let value = value.trim();
            match key.trim() {
                "rain" => rain.on = value != "off",
                "rain_saved" => {
                    if let Some((dials, name)) = value.split_once(';')
                        && let (Some(dials), Ok(name)) = (Dials::read(dials), named(name))
                        && !rain.has(&name)
                    {
                        rain.saved.push((name, dials));
                    }
                }
                "rain_unsaved" => rain.unsaved = Dials::read(value),
                "rain_using" => using = value.to_string(),
                _ => {}
            }
        }
        rain.using = match rain.find(&using) {
            Some(i) => i + 1,
            None if using.is_empty() && rain.unsaved.is_some() => rain.saved.len() + 1,
            None => 0,
        };
        rain
    }

    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![format!("rain = {}", if self.on { "on" } else { "off" })];
        for (name, dials) in &self.saved {
            lines.push(format!("rain_saved = {}; {name}", dials.written()));
        }
        if let Some(dials) = &self.unsaved {
            lines.push(format!("rain_unsaved = {}", dials.written()));
        }
        lines.push(format!("rain_using = {}", self.name().unwrap_or_default()));
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As it was chosen in the demo, but for less behind the letters.
    const CHOSEN: &str = "up=0 reach=30 shoot=9 carry=0 extra=0 trail=290 bright=65 flash=280 glow=0 slip=0 peek=40 delay=220 thin=1.75 out=460 after=-340 churn=40 ink=55 strong=50 rough=70 many=50 fade=100 fall=1650 tail=700 dusk=35 dense=65 speed=105";

    fn read_back(rain: &Rain) -> Rain {
        Rain::read(&rain.lines().join("\n"))
    }

    #[test]
    fn it_starts_on_as_it_was_chosen_in_the_demo() {
        let rain = Rain::default();
        assert!(rain.on);
        assert_eq!(rain.name(), Some("Default"));
        assert_eq!(rain.dials().written(), CHOSEN);
        let line = format!("version 12: {CHOSEN}\n");
        assert_eq!(Dials::read(&line), Some(Dials::default()));
        assert_eq!(rain.dials().at(Dial::Thin), 1.75);
        assert_eq!(rain.dials().at(Dial::After), -340.0);
        // With nothing kept, or by a version before this one.
        assert_eq!(Rain::read(""), rain);
        assert_eq!(Rain::read("icons = off\n"), rain);
    }

    #[test]
    fn the_dials_are_in_order_and_start_where_a_step_can_get() {
        for (i, about) in DIALS.iter().enumerate() {
            assert_eq!(about.dial as usize, i);
            assert!((about.least..=about.most).contains(&about.start));
            for from in [about.most, about.start] {
                assert_eq!((from - about.least) % about.step, 0, "{}", about.word);
            }
        }
    }

    #[test]
    fn odd_numbers_are_brought_in_and_the_rest_is_as_it_starts() {
        let start = Dials::default();
        for odd in [
            "", "hello", "up", "up=", "up=lots", "up=NaN", "up=inf", "x=3",
        ] {
            assert_eq!(Dials::read(odd), None, "{odd}");
        }
        let read = Dials::read("up=900 after=-9e9 thin=2.5 new=4 reach=x").unwrap();
        assert_eq!(read.at(Dial::Up), 100.0);
        assert_eq!(read.at(Dial::After), -400.0);
        assert_eq!(read.at(Dial::Thin), 2.5);
        assert_eq!(read.at(Dial::Reach), start.at(Dial::Reach));
    }

    #[test]
    fn a_dial_stops_at_each_end_and_r_puts_it_back() {
        for about in &DIALS {
            let mut rain = Rain::default();
            for _ in 0..200 {
                rain.turn(about.dial, true);
            }
            assert_eq!(rain.dials().along(about.dial), 1.0, "{}", about.word);
            for _ in 0..200 {
                rain.turn(about.dial, false);
            }
            assert_eq!(rain.dials().along(about.dial), 0.0, "{}", about.word);
            rain.reset(about.dial);
            assert_eq!(rain, Rain::default(), "{}", about.word);
        }
    }

    #[test]
    fn what_a_dial_is_at_is_said_in_words() {
        let says = |text: &str, dial| Dials::read(text).unwrap().says(dial);
        assert_eq!(says("up=5", Dial::Up), "5%");
        assert_eq!(says("reach=1", Dial::Reach), "1 line");
        assert_eq!(says("reach=30", Dial::Reach), "30 lines");
        assert_eq!(says("shoot=9", Dial::Shoot), "9 ms a line");
        assert_eq!(says("trail=290", Dial::Trail), "290 ms");
        assert_eq!(says("thin=1.75", Dial::Thin), "1.75");
        assert_eq!(says("thin=2", Dial::Thin), "2");
        assert_eq!(says("delay=0", Dial::Delay), "At once");
        assert_eq!(says("delay=220", Dial::Delay), "220 ms later");
        assert_eq!(says("after=-340", Dial::After), "340 ms before");
        assert_eq!(says("after=0", Dial::After), "With the rain");
        assert_eq!(says("after=40", Dial::After), "40 ms after");
    }

    #[test]
    fn a_change_is_not_saved_until_it_has_a_name() {
        let mut rain = Rain::default();
        rain.turn(Dial::Up, true);
        assert_eq!(rain.name(), None);
        let changed = rain.dials();
        // Default is still there, and so is the change.
        rain.along(true);
        assert_eq!((rain.name(), rain.dials()), (Some(START), Dials::default()));
        rain.along(true);
        assert_eq!((rain.name(), rain.dials()), (None, changed.clone()));
        rain.save("  Storm \n").unwrap();
        assert_eq!(
            (rain.name(), rain.dials()),
            (Some("Storm"), changed.clone())
        );
        rain.along(true);
        assert_eq!(rain.name(), Some(START));
        rain.along(true);
        assert_eq!(rain.name(), Some("Storm"));
        // Changed and changed back, it's the same one.
        rain.turn(Dial::Up, true);
        assert_eq!(rain.name(), None);
        rain.turn(Dial::Up, false);
        assert_eq!(rain.name(), Some("Storm"));
        // The same name again, in capitals or not, is the same profile.
        rain.turn(Dial::Up, true);
        rain.save("storm").unwrap();
        assert_eq!(rain.saved.len(), 1);
        assert_eq!(rain.name(), Some("storm"));
        assert_ne!(rain.dials(), changed);
    }

    #[test]
    fn default_stays_as_it_is() {
        let mut rain = Rain::default();
        assert!(!rain.can_be_renamed());
        rain.delete();
        assert!(rain.rename("Mine").is_err());
        assert_eq!(rain, Rain::default());
        for name in ["", "  ", "Default", " default "] {
            assert!(rain.save(name).is_err(), "{name:?}");
        }
        assert!(rain.save("a name that's too long for one").is_ok());
        assert_eq!(rain.name(), Some("a name that's too long f"));
    }

    #[test]
    fn a_profile_is_renamed_and_deleted() {
        let mut rain = Rain::default();
        for name in ["One", "Two", "Three"] {
            rain.turn(Dial::Fall, true);
            rain.save(name).unwrap();
        }
        rain.along(false);
        assert_eq!(rain.name(), Some("Two"));
        assert!(rain.can_be_renamed());
        // Not over another, which would be lost.
        assert!(rain.rename("one").is_err());
        assert!(rain.rename("Default").is_err());
        rain.rename("TWO").unwrap();
        assert_eq!(rain.name(), Some("TWO"));
        rain.delete();
        assert_eq!(rain.name(), Some(START));
        assert!(rain.has("One") && rain.has("Three") && !rain.has("Two"));
    }

    #[test]
    fn what_another_transclip_has_kept_since_stays() {
        let with = |names: &[(&str, &str)]| {
            let mut rain = Rain::default();
            for (name, dials) in names {
                rain.change(Dials::read(dials).unwrap());
                rain.save(name).unwrap();
            }
            rain
        };
        let all = |rain: &Rain| -> Vec<String> {
            let one = |(name, dials): &(String, Dials)| format!("{name} {}", dials.at(Dial::Up));
            rain.saved.iter().map(one).collect()
        };
        let was = with(&[("One", "up=5"), ("Two", "up=10")]);
        let there = with(&[("One", "up=5"), ("Two", "up=15"), ("Storm", "up=20")]);
        // Nothing changed here, or nothing there.
        let same = was.clone().with_kept_since(&was, there.clone());
        assert_eq!(same, there);
        let mut here = was.clone();
        here.turn(Dial::Fall, true);
        assert_eq!(here.clone().with_kept_since(&was, was.clone()), here);
        // One made here, one deleted, and one renamed.
        here.save("Drip").unwrap();
        here.using = 1;
        here.delete();
        let both = here.clone().with_kept_since(&was, there.clone());
        assert_eq!(all(&both), ["Two 15", "Storm 20", "Drip 10"]);
        here.using = 1;
        here.rename("Second").unwrap();
        // It was changed there, so that one's kept too.
        let both = here.with_kept_since(&was, there.clone());
        assert_eq!(all(&both), ["Two 15", "Storm 20", "Second 10", "Drip 10"]);
        assert_eq!(both.name(), Some("Second"));
        // What's in use here is still in use, saved or not.
        let mut here = was.clone();
        here.turn(Dial::Fall, true);
        let dials = here.dials();
        let both = here.with_kept_since(&was, there.clone());
        assert_eq!((both.name(), both.dials()), (None, dials));
        assert_eq!(all(&both), all(&there));
        assert_eq!(read_back(&both), both);
        // Gone there, with nothing done to it here.
        let mut here = was.clone();
        here.on = false;
        let both = here.with_kept_since(&was, with(&[("One", "up=5")]));
        assert_eq!((both.on, all(&both)), (false, vec!["One 5".to_string()]));
        assert_eq!(both.name(), Some(START));
        // Named in capitals here, and changed there.
        let mut here = was.clone();
        here.using = 2;
        here.rename("TWO").unwrap();
        let both = here.with_kept_since(&was, there);
        assert_eq!(all(&both), ["One 5", "TWO 15", "Storm 20"]);
        // What isn't saved was the same here, and is put back there.
        let mut was = was;
        was.turn(Dial::Fall, true);
        let mut here = was.clone();
        here.on = false;
        let both = here.with_kept_since(&was, with(&[("One", "up=5")]));
        assert_eq!((both.name(), both.dials()), (Some(START), Dials::default()));
    }

    #[test]
    fn it_is_read_back_as_it_was_kept() {
        let mut rain = Rain::default();
        assert_eq!(read_back(&rain), rain);
        rain.on = false;
        rain.turn(Dial::Thin, true);
        rain.save("a = b; c: 雨").unwrap();
        assert_eq!(read_back(&rain), rain);
        rain.turn(Dial::After, false);
        assert_eq!(read_back(&rain), rain);
        rain.along(true);
        assert_eq!(read_back(&rain), rain);
        for line in rain.lines() {
            let (key, _) = line.split_once(" = ").unwrap();
            assert!(Rain::KEYS.contains(&key), "{line}");
        }
    }

    #[test]
    fn a_file_changed_by_hand_gives_what_makes_sense() {
        let rain = Rain::read(
            "rain_using = Mine\nrain_saved = up=5; Mine\nrain_saved = up=10; mine\n\
             rain_saved = up=5; Default\nrain_saved = up=5\nrain_saved = ;x\nrain = what\n",
        );
        assert!(rain.on);
        assert_eq!(rain.saved.len(), 1);
        assert_eq!(
            (rain.name(), rain.dials().at(Dial::Up)),
            (Some("Mine"), 5.0)
        );
        assert_eq!(Rain::read("rain_using = Gone\n"), Rain::default());
        assert_eq!(Rain::read("rain_using =\n"), Rain::default());
    }

    #[test]
    fn restoring_keeps_what_is_saved() {
        let mut rain = Rain {
            on: false,
            ..Rain::default()
        };
        rain.turn(Dial::Up, true);
        rain.save("Mine").unwrap();
        rain.restore();
        assert!(rain.on);
        assert_eq!(rain.dials(), Dials::default());
        assert!(rain.has("Mine"));
    }
}
