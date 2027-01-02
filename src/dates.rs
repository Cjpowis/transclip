//! Dates and times the way they're written on the screen. The times come from
//! the database, already in this computer's own time zone (see `history`).

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
/// From the first of January 1970, which was a Thursday.
const WEEKDAYS: [&str; 7] = [
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Day {
    pub year: i64,
    /// From 1.
    pub month: u32,
    pub day: u32,
}

/// A day, and a time of day.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct When {
    pub day: Day,
    pub hour: u32,
    pub minute: u32,
}

impl When {
    /// By this computer's clock.
    pub fn now() -> When {
        let now = || {
            let db = rusqlite::Connection::open_in_memory().ok()?;
            let sql = "SELECT strftime('%Y-%m-%d %H:%M', 'now', 'localtime')";
            let now: String = db.query_row(sql, [], |r| r.get(0)).ok()?;
            When::read(&now)
        };
        now().unwrap_or(When {
            day: Day::numbered(0),
            hour: 0,
            minute: 0,
        })
    }

    /// "30 Dec 2026, 14.05": with no colon, which a file's name can't have.
    pub fn for_a_name(&self) -> String {
        format!("{}, {:02}.{:02}", self.day.full(), self.hour, self.minute)
    }

    /// From "2026-11-23 15:02", as the database gives it.
    pub fn read(s: &str) -> Option<When> {
        let (date, time) = s.split_once(' ')?;
        let mut date = date.split('-');
        let mut time = time.split(':');
        let when = When {
            day: Day {
                year: date.next()?.parse().ok()?,
                month: date.next()?.parse().ok()?,
                day: date.next()?.parse().ok()?,
            },
            hour: time.next()?.parse().ok()?,
            minute: time.next()?.parse().ok()?,
        };
        ((1..=12).contains(&when.day.month) && (1..=31).contains(&when.day.day)).then_some(when)
    }

    /// "15:02", or "3:02 pm" where Options says 12-hour.
    pub fn clock(&self) -> String {
        if TWELVE.load(std::sync::atomic::Ordering::Relaxed) {
            let h = match self.hour % 12 {
                0 => 12,
                h => h,
            };
            let half = if self.hour < 12 { "am" } else { "pm" };
            return format!("{h}:{:02} {half}", self.minute);
        }
        format!("{:02}:{:02}", self.hour, self.minute)
    }

    /// "Mon 23rd November 2026, 15:02"
    pub fn written(&self) -> String {
        format!("{}, {}", self.day.written(), self.clock())
    }

    /// In a list grouped under dates: the time, for the last week, and after
    /// that the date.
    pub fn in_history(&self, today: Day) -> String {
        if (0..7).contains(&self.day.before(today)) {
            self.clock()
        } else {
            self.day.day_and_month()
        }
    }
}

impl Day {
    /// Today, by this computer's clock and in its time zone.
    pub fn today() -> Day {
        When::now().day
    }

    /// "Mon 23 Nov"
    pub fn with_ordinal(&self) -> String {
        let ordinal = match (self.day % 10, self.day % 100) {
            (_, 11..=13) => "th",
            (1, _) => "st",
            (2, _) => "nd",
            (3, _) => "rd",
            _ => "th",
        };
        let (weekday, month) = (&self.weekday()[..3], self.month_name());
        format!("{weekday} {}{ordinal} {month} {}", self.day, self.year)
    }

    /// "Mon 23 Nov"
    pub fn written_short(&self) -> String {
        format!("{} {}", &self.weekday()[..3], self.day_and_month())
    }

    /// Days since the first of January 1970.
    fn number(&self) -> i64 {
        // Counting years from March puts the leap day at the end of one.
        let year = if self.month <= 2 {
            self.year - 1
        } else {
            self.year
        };
        let era = year.div_euclid(400);
        let of_era = year.rem_euclid(400);
        let month = i64::from((self.month + 9) % 12);
        let of_year = (153 * month + 2) / 5 + i64::from(self.day) - 1;
        era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
    }

    /// The day that `number` is of.
    pub fn numbered(number: i64) -> Day {
        let days = number + 719_468;
        let era = days.div_euclid(146_097);
        let of_era = days.rem_euclid(146_097);
        let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
        let of_year = of_era - (365 * year + year / 4 - year / 100);
        let month = (5 * of_year + 2) / 153;
        let day = of_year - (153 * month + 2) / 5 + 1;
        let month = if month < 10 { month + 3 } else { month - 9 };
        Day {
            year: era * 400 + year + i64::from(month <= 2),
            month: month as u32,
            day: day as u32,
        }
    }

    /// The first of its month, and how many days that has.
    pub fn month(self) -> (Day, u32) {
        let first = Day { day: 1, ..self };
        let next = match self.month {
            12 => Day {
                year: self.year + 1,
                month: 1,
                day: 1,
            },
            month => Day {
                month: month + 1,
                ..first
            },
        };
        (first, (next.number() - first.number()) as u32)
    }

    /// This much later. A month from the 31st is the last day of a shorter one.
    pub fn plus(self, days: u32, months: u32, years: u32) -> Day {
        let months = i64::from(self.month) - 1 + i64::from(months);
        let moved = Day {
            year: self.year + i64::from(years) + months.div_euclid(12),
            month: months.rem_euclid(12) as u32 + 1,
            day: 1,
        };
        let day = self.day.min(moved.month().1);
        Day::numbered(Day { day, ..moved }.number() + i64::from(days))
    }

    /// This many days on, or back.
    pub fn moved(self, days: i64) -> Day {
        Day::numbered(self.number() + days)
    }

    /// 0 for a Monday.
    pub fn of_week(self) -> u32 {
        (self.number() + 3).rem_euclid(7) as u32
    }

    /// "28 Jan 2027"
    pub fn full(self) -> String {
        format!("{} {}", self.day_and_month(), self.year)
    }

    /// "January 2027"
    pub fn month_and_year(self) -> String {
        format!("{} {}", self.month_name(), self.year)
    }

    /// "Sunday 31 Jan"
    pub fn with_weekday(self) -> String {
        format!("{} {}", self.weekday(), self.day_and_month())
    }

    /// As it's typed: 31/01/2027, 31.1.27, 31 Jan 2027 or 2027-01-31.
    pub fn typed(words: &str) -> Option<Day> {
        let parts: Vec<&str> = words
            .split(|c: char| c.is_whitespace() || "/.-,".contains(c))
            .filter(|p| !p.is_empty())
            .collect();
        let [first, month, last] = parts[..] else {
            return None;
        };
        let (day, year) = match first.len() {
            4 => (last, first),
            _ => (first, last),
        };
        let month = match month.parse() {
            Ok(n) => n,
            Err(_) => {
                let month = month.to_lowercase();
                let named = |m: &&str| month.len() >= 3 && m.to_lowercase().starts_with(&month);
                MONTHS.iter().position(named)? as u32 + 1
            }
        };
        let year = match (year.len(), year.parse::<i64>().ok()?) {
            (2, n) => 2000 + n,
            (4, n) => n,
            _ => return None,
        };
        let day = Day {
            year,
            month,
            day: day.parse().ok()?,
        };
        ((1..=12).contains(&month) && (1..=day.month().1).contains(&day.day)).then_some(day)
    }

    /// How many days before `today` it is: 1 for yesterday.
    pub fn before(&self, today: Day) -> i64 {
        today.number() - self.number()
    }

    fn weekday(&self) -> &'static str {
        WEEKDAYS[self.number().rem_euclid(7) as usize]
    }

    fn month_name(&self) -> &'static str {
        MONTHS[self.month.clamp(1, 12) as usize - 1]
    }

    /// "Mon 23rd November 2026"
    pub fn written(&self) -> String {
        let ordinal = match (self.day % 10, self.day % 100) {
            (_, 11..=13) => "th",
            (1, _) => "st",
            (2, _) => "nd",
            (3, _) => "rd",
            _ => "th",
        };
        format!(
            "{} {}{ordinal} {} {}",
            &self.weekday()[..3],
            self.day,
            self.month_name(),
            self.year
        )
    }

    /// "20 Nov"
    pub fn day_and_month(&self) -> String {
        format!("{} {}", self.day, &self.month_name()[..3])
    }

    /// In a list: "today", "Sat" within the last week, then "20 Nov".
    pub fn short(&self, today: Day) -> String {
        match self.before(today) {
            0 => "today".into(),
            1..7 => self.weekday()[..3].into(),
            _ => self.day_and_month(),
        }
    }

    /// What it comes under in the History list.
    pub fn heading(&self, today: Day) -> String {
        let month = self.month_name();
        match self.before(today) {
            0 => "Today".into(),
            1 => "Yesterday".into(),
            // Or still to come, if the clock has been put back.
            ..7 => format!("{} {} {month}", self.weekday(), self.day),
            _ if self.year != today.year => format!("{month} {}", self.year),
            _ if self.month == today.month => format!("Earlier in {month}"),
            _ => month.into(),
        }
    }
}

static TWELVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Times as "3:02 pm" from now on, or as "15:02".
pub fn set_12_hour(on: bool) {
    TWELVE.store(on, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on(year: i64, month: u32, day: u32) -> Day {
        Day { year, month, day }
    }

    #[test]
    fn a_day_can_be_counted_on_from() {
        let start = on(2026, 12, 29);
        assert_eq!(start.plus(30, 0, 0), on(2027, 1, 28));
        assert_eq!(start.plus(0, 6, 1), on(2028, 6, 29));
        assert_eq!(start.plus(0, 2, 0), on(2027, 2, 28));
        assert_eq!(on(2027, 1, 31).plus(0, 13, 0), on(2028, 2, 29));
        // Every day for some years is the one after the last.
        let mut day = on(2023, 12, 31);
        for n in 0..3000 {
            let next = day.moved(1);
            assert_eq!(next.of_week(), (day.of_week() + 1) % 7);
            assert!(next > day && next.day <= next.month().1, "{n} {next:?}");
            assert_eq!(next.moved(-1), day);
            day = next;
        }
        assert_eq!(start.of_week(), 1);
        assert_eq!(on(2027, 1, 31).with_weekday(), "Sunday 31 Jan");
    }

    #[test]
    fn a_date_is_read_however_it_is_typed() {
        for typed in [
            "31/01/2027",
            "31.1.27",
            " 31 Jan 2027 ",
            "31 january 27",
            "2027-01-31",
        ] {
            assert_eq!(Day::typed(typed), Some(on(2027, 1, 31)), "{typed}");
        }
        for no in [
            "",
            "31/01",
            "31/02/2027",
            "0/1/27",
            "1/13/27",
            "1 ja 27",
            "1/1/127",
            "é/1/27",
        ] {
            assert_eq!(Day::typed(no), None, "{no}");
        }
    }

    fn day(year: i64, month: u32, day: u32) -> Day {
        Day { year, month, day }
    }

    const MONDAY: Day = Day {
        year: 2026,
        month: 11,
        day: 23,
    };

    #[test]
    fn dates_written_out() {
        assert_eq!(MONDAY.written(), "Mon 23rd November 2026");
        for (d, want) in [
            (day(2026, 11, 1), "Sun 1st November 2026"),
            (day(2026, 11, 2), "Mon 2nd November 2026"),
            (day(2026, 11, 11), "Wed 11th November 2026"),
            (day(2026, 11, 12), "Thu 12th November 2026"),
            (day(2026, 11, 13), "Fri 13th November 2026"),
            (day(2026, 11, 21), "Sat 21st November 2026"),
            (day(2026, 11, 22), "Sun 22nd November 2026"),
            (day(2026, 3, 19), "Thu 19th March 2026"),
            (day(2028, 2, 29), "Tue 29th February 2028"),
            (day(2000, 1, 1), "Sat 1st January 2000"),
            (day(1970, 1, 1), "Thu 1st January 1970"),
            (day(1969, 12, 31), "Wed 31st December 1969"),
        ] {
            assert_eq!(d.written(), want);
        }
    }

    #[test]
    fn reads_what_the_database_gives() {
        let when = When::read("2026-11-23 09:40").unwrap();
        assert_eq!(when.day, MONDAY);
        assert_eq!(when.clock(), "09:40");
        assert_eq!(when.written(), "Mon 23rd November 2026, 09:40");
        for wrong in ["", "2026-11-23", "2026-13-01 10:00", "2026-11-00 10:00"] {
            assert_eq!(When::read(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn short_in_a_list() {
        for (d, want) in [
            (MONDAY, "today"),
            (day(2026, 11, 22), "Sun"),
            (day(2026, 11, 21), "Sat"),
            // Six days ago is still a weekday; a week ago would read as today.
            (day(2026, 11, 17), "Tue"),
            (day(2026, 11, 16), "16 Nov"),
            (day(2026, 10, 28), "28 Oct"),
            // The clock was put back.
            (day(2026, 11, 24), "24 Nov"),
        ] {
            assert_eq!(d.short(MONDAY), want);
        }
    }

    #[test]
    fn headings_and_times_in_history() {
        let at = |day| When {
            day,
            hour: 15,
            minute: 2,
        };
        for (d, heading, shown) in [
            (MONDAY, "Today", "15:02"),
            (day(2026, 11, 22), "Yesterday", "15:02"),
            (day(2026, 11, 21), "Saturday 21 November", "15:02"),
            (day(2026, 11, 17), "Tuesday 17 November", "15:02"),
            (day(2026, 11, 16), "Earlier in November", "16 Nov"),
            (day(2026, 11, 9), "Earlier in November", "9 Nov"),
            (day(2026, 10, 28), "October", "28 Oct"),
            (day(2025, 11, 28), "November 2025", "28 Nov"),
            (day(2026, 11, 24), "Tuesday 24 November", "24 Nov"),
        ] {
            assert_eq!(d.heading(MONDAY), heading);
            assert_eq!(at(d).in_history(MONDAY), shown, "{heading}");
        }
        // The last week can start in the month before, or the year before.
        let second = day(2026, 11, 2);
        assert_eq!(day(2026, 10, 30).heading(second), "Friday 30 October");
        assert_eq!(day(2026, 10, 20).heading(second), "October");
        let new_year = day(2027, 1, 1);
        assert_eq!(day(2026, 12, 31).heading(new_year), "Yesterday");
        assert_eq!(day(2026, 12, 20).heading(new_year), "December 2026");
    }

    #[test]
    fn a_time_in_a_name_has_no_colon() {
        let when = When::read("2026-12-30 14:05").unwrap();
        assert_eq!(when.for_a_name(), "30 Dec 2026, 14.05");
        assert!(When::now().day.year >= 2026);
    }
}
