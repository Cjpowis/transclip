//! A podcast's own transcript of an episode: finding where it's published,
//! choosing one, and checking it before it's used. The wrong words, or part of
//! them given as all, would be worse than none, so each way it can go wrong has
//! a reason of its own, and the episode is transcribed here instead.

use crate::captions;
use crate::feed::{self, Episode, Feed, Listed, Match, Wanted};
use crate::links;
use crate::text::{self, Timed};
use crate::web::{self, Ask, Trouble};
use crate::ytdlp::base_lang;

/// The most each may be, in bytes, once unpacked.
const LOOKUP: usize = 1024 * 1024;
const FEED: usize = 64 * 1024 * 1024;
const TRANSCRIPT: usize = 10 * 1024 * 1024;

/// The most transcripts of one episode that are fetched to find a good one.
const TRIED: usize = 4;

/// Why a podcast's own transcript wasn't used.
#[derive(Clone, Debug, PartialEq)]
pub enum Why {
    NotListed,
    OtherFormat,
    Empty,
    Unreadable,
    /// It stops at `at` seconds, in an episode `of` seconds long.
    Incomplete {
        at: f32,
        of: f64,
    },
    /// Its first caption is at `at` seconds.
    StartsLate {
        at: f32,
    },
    WrongTimes,
    Summary,
    NotInFeed,
    /// More than one episode in the feed could be it.
    Unsure,
    FeedUnread,
    /// Apple doesn't say where the feed is.
    NoFeed,
    Proxy,
    NotFetched,
}

impl Why {
    /// In a word or two, for the right of its row.
    pub fn right(&self) -> &'static str {
        match self {
            Why::NotListed => "none",
            Why::OtherFormat => "other format",
            Why::Empty => "empty",
            Why::Unreadable => "unreadable",
            Why::Incomplete { .. } | Why::StartsLate { .. } => "incomplete",
            Why::WrongTimes => "wrong times",
            Why::Summary => "a summary",
            Why::NotInFeed => "not in feed",
            Why::Unsure => "no clear match",
            Why::FeedUnread | Why::NoFeed | Why::Proxy => "couldn't check",
            Why::NotFetched => "couldn't fetch",
        }
    }

    /// In a sentence, for the line under it.
    pub fn line(&self) -> String {
        match self {
            Why::NotListed => "This podcast doesn't list one for this episode.",
            Why::OtherFormat => "It's only published in a format Transclip can't use yet.",
            Why::Empty => "The podcast's transcript is empty.",
            Why::Unreadable => "What the podcast links to isn't text that can be read.",
            Why::Incomplete { at, of } => {
                let (at, of) = (text::clock(f64::from(*at)), text::clock(*of));
                return format!("It stops at {at} of {of}, so it wasn't used.");
            }
            Why::StartsLate { at } => {
                let at = text::clock(f64::from(*at));
                return format!("It only starts at {at}, so it wasn't used.");
            }
            Why::WrongTimes => "Its times don't fit the episode, so it wasn't used.",
            Why::Summary => "It's too short to be the whole episode, so it wasn't used.",
            Why::NotInFeed => "This episode isn't in the podcast's public feed.",
            Why::Unsure => "Transclip couldn't be sure which episode in the feed this is.",
            Why::FeedUnread => "The podcast's feed couldn't be read, so there may still be one.",
            Why::NoFeed => "Apple doesn't say where this podcast's feed is.",
            Why::Proxy => "A proxy is set, so Transclip can't check that the feed is safe to open.",
            Why::NotFetched => "The transcript couldn't be downloaded.",
        }
        .into()
    }
}

/// A transcript that passed.
#[derive(Debug)]
pub struct Words {
    pub items: Vec<Timed>,
    pub language: Option<String>,
    /// When its last caption ends, in seconds. It isn't said to be complete:
    /// nothing here shows that.
    pub runs_to: f32,
}

/// What a podcast's feed had to say of an episode.
#[derive(Debug)]
pub struct Answer {
    pub words: Result<Words, Why>,
    /// The language the podcast says it's in, if its feed was read.
    pub language: Option<String>,
    /// The YouTube video it lists for the episode, by its id.
    pub video: Option<String>,
}

/// Something that fetches an address, up to so many bytes.
type Get<'a> = &'a dyn Fn(&str, usize) -> Result<Vec<u8>, Trouble>;

/// Whether it's time to give up.
type Over<'a> = &'a dyn Fn() -> bool;

/// Where Apple says a show's feed is, by its number, in a country's Apple
/// Podcasts ("gb").
pub fn apples_feed(show: u64, country: &str, ask: &Ask) -> Result<String, Why> {
    apples_feed_with(&|at, most| web::get(at, most, ask), show, country)
}

fn apples_feed_with(get: Get, show: u64, country: &str) -> Result<String, Why> {
    let address = format!("https://itunes.apple.com/lookup?id={show}&country={country}");
    let answer = get(&address, LOOKUP).map_err(feed_trouble)?;
    let said: serde_json::Value = serde_json::from_slice(&answer).map_err(|_| Why::FeedUnread)?;
    let feed = said["results"][0]["feedUrl"].as_str();
    feed.map(str::to_string).ok_or(Why::NoFeed)
}

/// The transcript the feed at `feed` lists for an episode, if it's a good
/// one: in the language asked for (`lang`) if there is one, or the podcast's.
pub fn look(feed: &str, wanted: &Wanted, lang: Option<&str>, ask: &Ask) -> Answer {
    let get = |at: &str, most| web::get(at, most, ask);
    look_with(&get, &|| ask.over(), feed, wanted, lang)
}

fn look_with(get: Get, over: Over, feed: &str, wanted: &Wanted, lang: Option<&str>) -> Answer {
    let feed = match read_feed(get, over, feed) {
        Ok(feed) => feed,
        Err(why) => {
            return Answer {
                words: Err(why),
                language: None,
                video: None,
            };
        }
    };
    let own = language(feed.language.as_deref());
    let mut video = None;
    let words = match feed::find(&feed.episodes, wanted) {
        Match::One(i) => {
            let episode = &feed.episodes[i];
            video = youtube(&feed.episodes, i);
            let length = wanted.length.or(episode.length);
            best(
                (get, over),
                &episode.transcripts,
                length,
                lang,
                own.as_deref(),
            )
        }
        Match::NotThere => Err(Why::NotInFeed),
        Match::Unsure => Err(Why::Unsure),
    };
    Answer {
        words,
        language: own,
        video,
    }
}

/// The YouTube video a feed lists for an episode, if it's a video, and no
/// other episode's: one they share is an advert for the podcast, or a mistake.
fn youtube(episodes: &[Episode], which: usize) -> Option<String> {
    let of = |e: usize| episodes[e].videos.iter().filter_map(|v| links::video_id(v));
    let id = of(which).next()?;
    let others = (0..episodes.len()).filter(|e| *e != which);
    (!others.flat_map(of).any(|other| other == id)).then(|| id.to_string())
}

/// Fetch the feed and read it. If it comes cut short, or something else comes,
/// it's asked for once more.
fn read_feed(get: Get, over: Over, feed: &str) -> Result<Feed, Why> {
    for _ in 0..2 {
        let xml = get(feed, FEED).map_err(feed_trouble)?;
        if let Ok(feed) = feed::read(&xml, over) {
            return Ok(feed);
        }
    }
    Err(Why::FeedUnread)
}

/// Why there's no feed to go by. Not that it lists nothing: nobody looked.
fn feed_trouble(trouble: Trouble) -> Why {
    match trouble {
        Trouble::Proxy => Why::Proxy,
        _ => Why::FeedUnread,
    }
}

/// The first of the `listed` transcripts that passes, best first; or why the
/// best of them didn't.
fn best(
    (get, over): (Get, Over),
    listed: &[Listed],
    length: Option<f64>,
    lang: Option<&str>,
    own: Option<&str>,
) -> Result<Words, Why> {
    // Each that can be used, with its language: the podcast's, if it doesn't
    // say.
    let usable: Vec<(&Listed, u8, String)> = listed
        .iter()
        .filter_map(|l| {
            let own = own.unwrap_or_default().to_string();
            let said = language(l.language.as_deref()).unwrap_or(own);
            Some((l, format(l)?, said))
        })
        .collect();
    let Some((_, _, first)) = usable.first() else {
        return Err(match listed {
            [] => Why::NotListed,
            _ => Why::OtherFormat,
        });
    };
    let lang = language(lang);
    let there = |want: &&str| {
        usable
            .iter()
            .any(|(_, _, l)| base_lang(l) == base_lang(want))
    };
    let want = [lang.as_deref(), own]
        .into_iter()
        .flatten()
        .find(there)
        .unwrap_or(first)
        .to_string();
    let mut fit: Vec<_> = usable
        .iter()
        .filter(|(_, _, l)| base_lang(l) == base_lang(&want))
        .collect();
    // Another region's last, and otherwise by format. Those alike stay as
    // listed.
    let region = |l: &str| l.split_once('-').map(|(_, r)| r.to_ascii_lowercase());
    let another = |l: &str| region(l).zip(region(&want)).is_some_and(|(a, b)| a != b);
    fit.sort_by_key(|(_, format, l)| (another(l), *format, !l.eq_ignore_ascii_case(&want)));
    let mut why = None;
    for (listed, _, language) in fit.into_iter().take(TRIED) {
        if over() {
            break;
        }
        let passed = get(&listed.url, TRANSCRIPT)
            .map_err(|_| Why::NotFetched)
            .and_then(|file| check(&file, length));
        match passed {
            Ok((items, runs_to)) => {
                return Ok(Words {
                    items,
                    language: (!language.is_empty()).then(|| language.clone()),
                    runs_to,
                });
            }
            Err(e) => why = why.or(Some(e)),
        }
    }
    Err(why.unwrap_or(Why::NotFetched))
}

/// How good a listed transcript's format is, the lowest best; None for one
/// that can't be used. WebVTT can say who's speaking. Plain text is only
/// tried in case it's captions, wrongly labelled.
fn format(listed: &Listed) -> Option<u8> {
    let kind = listed.kind.split(';').next().unwrap_or_default().trim();
    let path = listed.url.split(['?', '#']).next().unwrap_or_default();
    let path = path.to_ascii_lowercase();
    match kind {
        "text/vtt" => Some(0),
        "application/x-subrip" | "application/srt" | "text/srt" => Some(1),
        _ if path.ends_with(".vtt") => Some(0),
        _ if path.ends_with(".srt") => Some(1),
        "text/plain" => Some(2),
        _ => None,
    }
}

/// A language's code as it's shown and saved ("en-GB"), if that's what it is.
fn language(said: Option<&str>) -> Option<String> {
    let code = said?.trim().replace('_', "-");
    let part = |p: &str| (1..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphanumeric());
    let (name, rest) = code.split_at(code.find('-').unwrap_or(code.len()));
    if code.len() > 35 || !code.split('-').all(part) || !(2..=3).contains(&name.len()) {
        return None;
    }
    let name = match name.len() {
        // "eng" is "en", as it's known everywhere else here.
        3 => base_lang(name),
        _ => name.to_ascii_lowercase(),
    };
    Some(name + rest)
}

/// Check a transcript against its episode, `length` seconds long if that's
/// known. Returns what's said, and when the last caption ends. The limits come
/// from 609 real files, and episodes known to be cut short (27 December 2026).
fn check(file: &[u8], length: Option<f64>) -> Result<(Vec<Timed>, f32), Why> {
    /// Words a minute, over what there is. False times gave over 4,300, and
    /// nobody real over 284.
    const TOO_FAST: f64 = 400.0;
    /// And over the whole episode. The least a real one had was 90.
    const TOO_FEW: f64 = 60.0;
    /// How far past the end the last caption may be. The furthest was 106%.
    const TOO_LONG: f64 = 1.10;

    let file = String::from_utf8_lossy(file);
    let file = file.trim_start_matches('\u{feff}');
    if file.trim().is_empty() {
        return Err(Why::Empty);
    }
    let odd = |c: &char| *c == '\u{fffd}' || (c.is_control() && !"\n\r\t".contains(*c));
    let (all, odd) = (file.chars().count(), file.chars().filter(odd).count());
    if odd * 100 >= all * 2 {
        return Err(Why::Unreadable);
    }
    let items = captions::published(file).map_err(|_| Why::OtherFormat)?;
    if items.is_empty() {
        return Err(Why::Empty);
    }
    let runs_to = items.iter().map(|i| i.end).fold(0.0, f32::max);
    let last = f64::from(runs_to);
    let words: usize = items
        .iter()
        .map(|i| i.text.split_whitespace().count())
        .sum();
    // Words with no spaces between them can't be counted.
    let countable = !written_without_spaces(&items);
    let a_minute = |seconds: f64| words as f64 / (seconds / 60.0);
    if last <= 0.0 || (countable && a_minute(last) > TOO_FAST) {
        return Err(Why::WrongTimes);
    }
    let Some(length) = length.filter(|l| *l > 0.0) else {
        return Ok((items, runs_to));
    };
    if last > length * TOO_LONG {
        return Err(Why::WrongTimes);
    }
    // Music at the end isn't something missing: a minute of it, or a tenth of
    // the episode. In a long one a tenth could be a lot, so five minutes is
    // always too much.
    let too_much = |gone: f64| (gone > 60.0 && gone > length * 0.1) || gone > 300.0;
    if too_much(length - last) {
        return Err(Why::Incomplete {
            at: runs_to,
            of: length,
        });
    }
    let first = items[0].start;
    if too_much(first.into()) {
        return Err(Why::StartsLate { at: first });
    }
    if countable && a_minute(length) < TOO_FEW {
        return Err(Why::Summary);
    }
    Ok((items, runs_to))
}

/// Whether much of it is in a script that doesn't put spaces between words:
/// Chinese, Japanese, Thai, Lao, Khmer or Burmese.
fn written_without_spaces(items: &[Timed]) -> bool {
    let (mut letters, mut without) = (0usize, 0usize);
    for c in items.iter().flat_map(|i| i.text.chars()) {
        if c.is_alphabetic() {
            letters += 1;
            without += usize::from(matches!(c,
                '\u{0e00}'..='\u{0eff}'
                | '\u{1000}'..='\u{109f}'
                | '\u{1780}'..='\u{17ff}'
                | '\u{3040}'..='\u{30ff}'
                | '\u{3400}'..='\u{9fff}'
                | '\u{f900}'..='\u{faff}'
                | '\u{20000}'..='\u{3ffff}'));
        }
    }
    without * 10 >= letters * 3 && without > 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn each_reason_is_said_as_designed() {
        for (why, right, line) in [
            (
                Why::NotListed,
                "none",
                "This podcast doesn't list one for this episode.",
            ),
            (
                Why::OtherFormat,
                "other format",
                "It's only published in a format Transclip can't use yet.",
            ),
            (Why::Empty, "empty", "The podcast's transcript is empty."),
            (
                Why::Unreadable,
                "unreadable",
                "What the podcast links to isn't text that can be read.",
            ),
            (
                Why::Incomplete {
                    at: 534.0,
                    of: 3452.0,
                },
                "incomplete",
                "It stops at 8:54 of 57:32, so it wasn't used.",
            ),
            (
                Why::StartsLate { at: 1500.0 },
                "incomplete",
                "It only starts at 25:00, so it wasn't used.",
            ),
            (
                Why::WrongTimes,
                "wrong times",
                "Its times don't fit the episode, so it wasn't used.",
            ),
            (
                Why::Summary,
                "a summary",
                "It's too short to be the whole episode, so it wasn't used.",
            ),
            (
                Why::NotInFeed,
                "not in feed",
                "This episode isn't in the podcast's public feed.",
            ),
            (
                Why::Unsure,
                "no clear match",
                "Transclip couldn't be sure which episode in the feed this is.",
            ),
            (
                Why::FeedUnread,
                "couldn't check",
                "The podcast's feed couldn't be read, so there may still be one.",
            ),
            (
                Why::NoFeed,
                "couldn't check",
                "Apple doesn't say where this podcast's feed is.",
            ),
            (
                Why::Proxy,
                "couldn't check",
                "A proxy is set, so Transclip can't check that the feed is safe to open.",
            ),
            (
                Why::NotFetched,
                "couldn't fetch",
                "The transcript couldn't be downloaded.",
            ),
        ] {
            assert_eq!((why.right(), why.line().as_str()), (right, line));
        }
    }

    /// Captions with this many words in all, evenly spread, the last of them
    /// ending at `last` seconds.
    fn captions(words: usize, last: f64) -> String {
        captions_of("lamp", words, last)
    }

    fn captions_of(word: &str, words: usize, last: f64) -> String {
        const CUES: usize = 100;
        let at = |s: f64| {
            let ms = (s * 1000.0).round() as u64;
            let (h, m) = (ms / 3_600_000, ms / 60_000 % 60);
            format!("{h:02}:{m:02}:{:02}.{:03}", ms / 1000 % 60, ms % 1000)
        };
        let mut file = String::from("WEBVTT\n");
        for i in 0..CUES {
            let share = words * (i + 1) / CUES - words * i / CUES;
            let (from, to) = (last * i as f64 / 100.0, last * (i + 1) as f64 / 100.0);
            let said = vec![word; share].join(" ");
            file += &format!("\n{} --> {}\n{said}\n", at(from), at(to));
        }
        file
    }

    fn checked(file: &str, length: f64) -> Result<f32, Why> {
        check(file.as_bytes(), Some(length)).map(|(_, runs_to)| runs_to)
    }

    #[test]
    fn each_way_a_transcript_can_be_wrong_is_told_apart() {
        const HOUR: f64 = 3600.0;
        let good = captions(9000, 3590.0);
        assert_eq!(checked(&good, HOUR), Ok(3590.0));
        for (why, file) in [
            (Why::Empty, String::new()),
            (Why::Empty, "\u{feff} \n\n".into()),
            (Why::Empty, "WEBVTT\n\n".into()),
            (
                Why::Empty,
                "WEBVTT\n\n00:00.000 --> 59:00.000\n<i></i>\n".into(),
            ),
            (
                Why::OtherFormat,
                "<html><p>Hello and welcome.</p></html>".into(),
            ),
            (Why::OtherFormat, "Hello and welcome to the show.".into()),
            (
                Why::OtherFormat,
                "{\"segments\":[{\"body\":\"Hello\"}]}".into(),
            ),
            (
                Why::Unreadable,
                format!("PK\u{3}\u{4}{}", "\u{1}x".repeat(500)),
            ),
            (Why::WrongTimes, captions(9000, 60.0)),
            (Why::WrongTimes, captions(9000, 4500.0)),
            (
                Why::Incomplete {
                    at: 1200.0,
                    of: HOUR,
                },
                captions(3000, 1200.0),
            ),
            (Why::Summary, captions(1000, 3590.0)),
        ] {
            assert_eq!(
                checked(&file, HOUR),
                Err(why),
                "{}",
                &file[..file.len().min(60)]
            );
        }
        // A file that isn't text at all, as it comes.
        let mp3: Vec<u8> = (0..4000u32).map(|i| (i * 7 % 256) as u8).collect();
        assert_eq!(check(&mp3, None).unwrap_err(), Why::Unreadable);
    }

    #[test]
    fn each_limit_is_where_it_was_measured_to_be() {
        const HOUR: f64 = 3600.0;
        let stops = |of: f64, early: f64| checked(&captions((of * 2.5) as usize, of - early), of);
        let cut = |of: f64, early: f64| {
            let at = (of - early) as f32;
            Err(Why::Incomplete { at, of })
        };
        assert_eq!(checked(&captions(24_000, HOUR), HOUR), Ok(3600.0));
        assert_eq!(checked(&captions(24_060, HOUR), HOUR), Err(Why::WrongTimes));
        assert_eq!(checked(&captions(9000, 3960.0), HOUR), Ok(3960.0));
        assert_eq!(checked(&captions(9000, 3964.0), HOUR), Err(Why::WrongTimes));
        assert_eq!(stops(300.0, 60.0), Ok(240.0));
        assert_eq!(stops(300.0, 61.0), cut(300.0, 61.0));
        assert_eq!(stops(1200.0, 120.0), Ok(1080.0));
        assert_eq!(stops(1200.0, 121.0), cut(1200.0, 121.0));
        assert_eq!(stops(HOUR, 300.0), Ok(3300.0));
        assert_eq!(stops(HOUR, 301.0), cut(HOUR, 301.0));
        assert_eq!(checked(&captions(3600, HOUR), HOUR), Ok(3600.0));
        assert_eq!(checked(&captions(3599, HOUR), HOUR), Err(Why::Summary));
        // One in a hundred unprintable, near enough, and then two.
        let odd = |n: usize| {
            let file = captions(9000, HOUR);
            let all = file.chars().count();
            file + &"\u{1}".repeat(all * n / (1000 - n) + n / 20)
        };
        assert_eq!(checked(&odd(19), HOUR), Ok(3600.0));
        assert_eq!(checked(&odd(20), HOUR), Err(Why::Unreadable));
    }

    /// As much missing from the front as is too much at the end.
    #[test]
    fn one_that_starts_partway_is_not_used() {
        // An hour's worth, but for the captions before `from`.
        let from = |from: f64, of: f64| {
            let whole = captions((of * 2.5) as usize, of);
            let cues = whole.split("\n\n").filter(|cue| {
                let clock = |c: &str| {
                    c.split(':')
                        .fold(0.0, |t, p| t * 60.0 + p.parse().unwrap_or(0.0))
                };
                cue.split_once(" --> ")
                    .is_none_or(|(start, _)| clock(start) >= from)
            });
            checked(&cues.collect::<Vec<_>>().join("\n\n"), of)
        };
        let late = |at| Err(Why::StartsLate { at });
        assert_eq!(from(36.0, 3600.0), Ok(3600.0));
        assert_eq!(from(288.0, 3600.0), Ok(3600.0));
        assert_eq!(from(324.0, 3600.0), late(324.0));
        assert_eq!(from(1500.0, 3600.0), late(1512.0));
        assert_eq!(from(57.0, 300.0), Ok(300.0));
        assert_eq!(from(63.0, 300.0), late(63.0));
    }

    #[test]
    fn what_cannot_be_judged_is_not() {
        // No length to go by: only whether its own times can be right.
        let short = captions(100, 600.0);
        assert_eq!(check(short.as_bytes(), None).unwrap().1, 600.0);
        assert_eq!(
            check(captions(9000, 60.0).as_bytes(), None).unwrap_err(),
            Why::WrongTimes
        );
        // No spaces to count words by.
        let japanese = captions_of("灯台守は毎晩階段を上ります", 200, 3590.0);
        assert_eq!(checked(&japanese, 3600.0), Ok(3590.0));
        let thai = captions_of("สวัสดีครับ", 100, 3590.0);
        assert_eq!(checked(&thai, 3600.0), Ok(3590.0));
        // It still has to go to the end.
        let cut = captions_of("灯台守は毎晩階段を上ります", 200, 600.0);
        assert!(matches!(checked(&cut, 3600.0), Err(Why::Incomplete { .. })));
    }

    /// What's on the internet, by address, and what was asked for.
    struct Net<'a> {
        there: Vec<(&'a str, Result<String, Trouble>)>,
        asked: RefCell<Vec<String>>,
    }

    impl<'a> Net<'a> {
        fn of(there: &[(&'a str, Result<&str, Trouble>)]) -> Net<'a> {
            Net {
                there: there
                    .iter()
                    .map(|(at, what)| (*at, what.map(str::to_string)))
                    .collect(),
                asked: RefCell::default(),
            }
        }

        /// The next answer there is for an address; the last goes on.
        fn get(&self, address: &str, _most: usize) -> Result<Vec<u8>, Trouble> {
            let mut asked = self.asked.borrow_mut();
            let before = asked.iter().filter(|a| *a == address).count();
            asked.push(address.to_string());
            let answers: Vec<_> = self.there.iter().filter(|(at, _)| *at == address).collect();
            match answers.get(before).or(answers.last()) {
                Some((_, answer)) => answer.clone().map(String::into_bytes),
                None => Err(Trouble::Gone),
            }
        }

        fn look_until(&self, over: Over, lang: Option<&str>) -> Answer {
            look_with(&|a, m| self.get(a, m), over, FEED, &wanted(), lang)
        }

        fn look(&self, lang: Option<&str>) -> Answer {
            self.look_until(&|| false, lang)
        }
    }

    const FEED: &str = "https://feeds.site.com/harbour";
    const VTT: &str = "https://site.com/12.vtt";
    const SRT: &str = "https://site.com/12.srt";

    fn wanted() -> Wanted {
        Wanted {
            title: "12: The Lighthouse Keeper".into(),
            released: Some(1797321600),
            sound: Some("https://audio.site.com/12.mp3".into()),
            length: Some(3600.0),
        }
    }

    /// The feed, with these transcripts listed for the episode.
    fn feed(listed: &str) -> String {
        format!(
            r#"<rss xmlns:podcast="https://podcastindex.org/namespace/1.0"><channel>
            <language>en</language><item><title>12: The Lighthouse Keeper</title>
            <pubDate>Tue, 15 Dec 2026 08:00:00 GMT</pubDate>
            <enclosure url="https://t.site.com/r/audio.site.com/12.mp3"/>{listed}</item>
            </channel></rss>"#
        )
    }

    fn tag(url: &str, kind: &str, language: &str) -> String {
        let language = match language {
            "" => String::new(),
            l => format!(" language=\"{l}\""),
        };
        format!("<podcast:transcript url=\"{url}\" type=\"{kind}\"{language}/>")
    }

    #[test]
    fn apple_not_knowing_the_show_is_said() {
        let address = "https://itunes.apple.com/lookup?id=1296350485&country=gb";
        let found = r#"{"resultCount":1,"results":[{"kind":"podcast","feedUrl":"https://feeds.site.com/harbour"}]}"#;
        for (answer, feed) in [
            (Ok(found), Ok(FEED.to_string())),
            (Ok(r#"{"resultCount":0,"results":[]}"#), Err(Why::NoFeed)),
            (
                Ok(r#"{"resultCount":1,"results":[{"kind":"podcast"}]}"#),
                Err(Why::NoFeed),
            ),
            (Ok("<html>Sign in</html>"), Err(Why::FeedUnread)),
            (Err(Trouble::Failed), Err(Why::FeedUnread)),
            (Err(Trouble::Proxy), Err(Why::Proxy)),
        ] {
            let net = Net::of(&[(address, answer)]);
            assert_eq!(
                apples_feed_with(&|a, m| net.get(a, m), 1296350485, "gb"),
                feed
            );
            assert_eq!(*net.asked.borrow(), [address]);
        }
    }

    /// Hotel Wi-Fi, say. It doesn't mean the podcast lists none.
    #[test]
    fn a_page_in_place_of_the_feed_is_not_no_transcript() {
        let net = Net::of(&[(FEED, Ok("<html>Sign in to Wi-Fi</html>"))]);
        assert_eq!(net.look(None).words.unwrap_err(), Why::FeedUnread);
        assert_eq!(net.asked.borrow().len(), 2);
        // Cut off once, and then whole.
        let whole = feed("");
        let net = Net::of(&[(FEED, Ok(&whole[..200])), (FEED, Ok(&whole))]);
        assert_eq!(net.look(None).words.unwrap_err(), Why::NotListed);
        for (trouble, why) in [
            (Trouble::Gone, Why::FeedUnread),
            (Trouble::Refused, Why::FeedUnread),
            (Trouble::TooBig, Why::FeedUnread),
            (Trouble::Proxy, Why::Proxy),
        ] {
            let net = Net::of(&[(FEED, Err(trouble))]);
            assert_eq!(net.look(None).words.unwrap_err(), why);
            assert_eq!(net.asked.borrow().len(), 1);
        }
    }

    #[test]
    fn an_episode_that_is_not_there_or_not_certain_is_said() {
        let other = feed("")
            .replace("12: The", "13: The")
            .replace("12.mp3", "13.mp3");
        // Another, but out at the same moment.
        let net = Net::of(&[(FEED, Ok(&other))]);
        assert_eq!(net.look(None).words.unwrap_err(), Why::Unsure);
        let other = other
            .replace("The Lighthouse Keeper", "A Storm")
            .replace("15 Dec", "22 Dec");
        let net = Net::of(&[(FEED, Ok(&other))]);
        let answer = net.look(None);
        assert_eq!(answer.words.unwrap_err(), Why::NotInFeed);
        assert_eq!(answer.language.as_deref(), Some("en"));
        let item =
            &feed("")[feed("").find("<item>").unwrap()..feed("").find("</channel>").unwrap()];
        let twice = feed("").replace("</channel>", &format!("{item}</channel>"));
        let net = Net::of(&[(FEED, Ok(&twice))]);
        assert_eq!(net.look(None).words.unwrap_err(), Why::Unsure);
    }

    #[test]
    fn the_best_transcript_is_chosen() {
        let good = captions(9000, 3590.0);
        let (v, s, p) = ("text/vtt", "application/x-subrip", "text/plain");
        let german = "https://site.com/12.de.vtt";
        for (why, listed, lang, first, language) in [
            (
                "VTT first",
                tag(SRT, s, "en") + &tag(VTT, v, "en"),
                None,
                VTT,
                "en",
            ),
            (
                "then SRT",
                tag("https://site.com/12", p, "") + &tag(SRT, s, ""),
                None,
                SRT,
                "en",
            ),
            (
                "other names for SRT",
                tag(SRT, "application/srt", ""),
                None,
                SRT,
                "en",
            ),
            (
                "by its address",
                tag(SRT, "application/octet-stream", ""),
                None,
                SRT,
                "en",
            ),
            (
                "the feed's language",
                tag(german, v, "de") + &tag(SRT, s, "en"),
                None,
                SRT,
                "en",
            ),
            (
                "one asked for",
                tag(VTT, v, "en") + &tag(german, v, "de"),
                Some("de"),
                german,
                "de",
            ),
            (
                "asked for and not there",
                tag(VTT, v, "en"),
                Some("fr"),
                VTT,
                "en",
            ),
            (
                "the same region",
                tag(VTT, v, "en-US") + &tag(SRT, s, "en-GB"),
                Some("en-GB"),
                SRT,
                "en-GB",
            ),
            (
                "VTT when it could be any region",
                tag(SRT, s, "") + &tag(VTT, v, "en"),
                Some("en-GB"),
                VTT,
                "en",
            ),
            (
                "the same language written another way",
                tag(german, v, "de") + &tag(SRT, s, "eng"),
                Some("EN_us"),
                SRT,
                "en",
            ),
            (
                "a region of it",
                tag(german, v, "de") + &tag(SRT, s, "en-GB"),
                None,
                SRT,
                "en-GB",
            ),
            ("only another", tag(german, v, "de"), None, german, "de"),
            (
                "with none it's the feed's",
                tag(german, v, "de") + &tag(VTT, v, ""),
                None,
                VTT,
                "en",
            ),
        ] {
            let whole = feed(&listed);
            let net = Net::of(&[
                (FEED, Ok(&whole)),
                (VTT, Ok(&good)),
                (SRT, Ok(&good)),
                (german, Ok(&good)),
            ]);
            let words = net
                .look(lang)
                .words
                .unwrap_or_else(|e| panic!("{why}: {e:?}"));
            assert_eq!(*net.asked.borrow(), [FEED, first], "{why}");
            assert_eq!(words.language.as_deref(), Some(language), "{why}");
            assert_eq!(words.runs_to, 3590.0);
            assert_eq!(words.items.len(), 100);
        }
        for kind in ["text/html", "application/json", "application/pdf"] {
            let whole = feed(&tag("https://site.com/12", kind, "en"));
            let net = Net::of(&[(FEED, Ok(&whole))]);
            assert_eq!(
                net.look(None).words.unwrap_err(),
                Why::OtherFormat,
                "{kind}"
            );
            assert_eq!(*net.asked.borrow(), [FEED]);
        }
    }

    #[test]
    fn a_bad_first_choice_leads_to_the_next_format() {
        let (good, cut) = (captions(9000, 3590.0), captions(3000, 1200.0));
        let both = feed(&(tag(VTT, "text/vtt", "") + &tag(SRT, "application/x-subrip", "")));
        let net = Net::of(&[(FEED, Ok(&both)), (VTT, Ok(&cut)), (SRT, Ok(&good))]);
        assert_eq!(net.look(None).words.unwrap().runs_to, 3590.0);
        // The first one's reason, if neither will do.
        let net = Net::of(&[(FEED, Ok(&both)), (VTT, Ok(&cut)), (SRT, Ok(""))]);
        assert!(matches!(
            net.look(None).words.unwrap_err(),
            Why::Incomplete { .. }
        ));
        assert_eq!(*net.asked.borrow(), [FEED, VTT, SRT]);
        // Not one in another language.
        let other = feed(&(tag(VTT, "text/vtt", "en") + &tag(SRT, "application/srt", "de")));
        let net = Net::of(&[(FEED, Ok(&other)), (VTT, Ok(&cut)), (SRT, Ok(&good))]);
        assert!(net.look(None).words.is_err());
    }

    #[test]
    fn a_youtube_video_two_episodes_share_is_not_offered() {
        let video = |at: &str| {
            format!(
                r#"<podcast:alternateEnclosure type="video/youtube"><podcast:source uri="{at}"/></podcast:alternateEnclosure>"#
            )
        };
        let (one, two) = (
            "https://youtu.be/abc123XYZ_0",
            "https://youtu.be/def456UVW_1",
        );
        let found = |ours: &str, theirs: &str| {
            let theirs = format!("<item><title>13: A Storm</title>{theirs}</item></channel>");
            let whole = feed(ours).replace("</channel>", &theirs);
            let net = Net::of(&[(FEED, Ok(&whole))]);
            net.look(None).video
        };
        let ours = Some("abc123XYZ_0".to_string());
        assert_eq!(found(&video(one), ""), ours);
        assert_eq!(found(&video(one), &video(two)), ours);
        let long = "https://www.youtube.com/watch?v=abc123XYZ_0&amp;t=9";
        assert_eq!(found(&video(long), ""), ours);
        assert_eq!(found(&video(one), &video(long)), None);
        for other in [
            "https://www.youtube.com/@harbour",
            "https://www.youtube.com/playlist?list=PL123",
            "https://cdn.site.com/12.mp4",
            "https://vimeo.com/123456",
        ] {
            assert_eq!(found(&video(other), ""), None, "{other}");
        }
    }

    /// yt-dlp doesn't always know it, and the feed usually does.
    #[test]
    fn the_feeds_length_is_gone_by_when_there_is_no_other() {
        let listed = tag(VTT, "text/vtt", "");
        let cut = captions(3000, 1200.0);
        let stops = |feed: &str, length: Option<f64>| {
            let net = Net::of(&[(FEED, Ok(feed)), (VTT, Ok(&cut))]);
            let wanted = Wanted { length, ..wanted() };
            look_with(&|a, m| net.get(a, m), &|| false, FEED, &wanted, None).words
        };
        let itunes = r#"<rss xmlns:itunes="http://www.itunes.com/dtds/podcast-1.0.dtd""#;
        let timed = feed(&(listed.clone() + "<itunes:duration>1:00:00</itunes:duration>"));
        let timed = timed.replace("<rss", itunes);
        let why = Why::Incomplete {
            at: 1200.0,
            of: 3600.0,
        };
        assert_eq!(stops(&timed, None).unwrap_err(), why);
        // Nobody knows.
        assert!(stops(&feed(&listed), None).is_ok());
    }

    /// A feed can list any number, at anyone's address.
    #[test]
    fn only_a_few_are_tried_and_none_once_it_is_over() {
        let many: Vec<String> = (0..40)
            .map(|i| format!("https://site.com/{i}.vtt"))
            .collect();
        let listed = feed(
            &many
                .iter()
                .map(|at| tag(at, "text/vtt", ""))
                .collect::<String>(),
        );
        let net = Net::of(&[(FEED, Ok(&listed))]);
        assert_eq!(net.look(None).words.unwrap_err(), Why::NotFetched);
        assert_eq!(net.asked.borrow().len(), 1 + TRIED);
        // Over once the feed has come, or once the first has.
        for so_far in [1, 2] {
            let net = Net::of(&[(FEED, Ok(&listed))]);
            let answer = net.look_until(&|| net.asked.borrow().len() > so_far, None);
            assert_eq!(answer.words.unwrap_err(), Why::NotFetched);
            assert_eq!(net.asked.borrow().len(), so_far + 1);
        }
        let net = Net::of(&[(FEED, Ok(&listed))]);
        let answer = net.look_until(&|| !net.asked.borrow().is_empty(), None);
        assert_eq!(answer.words.unwrap_err(), Why::FeedUnread);
    }

    #[test]
    fn mislabelled_captions_are_used_and_plain_text_is_not() {
        let at = "https://site.com/12";
        let listed = feed(&tag(at, "text/plain; charset=utf-8", ""));
        let good = captions(9000, 3590.0);
        let net = Net::of(&[(FEED, Ok(&listed)), (at, Ok(&good))]);
        assert!(net.look(None).words.is_ok());
        let net = Net::of(&[(FEED, Ok(&listed)), (at, Ok("Hello and welcome."))]);
        assert_eq!(net.look(None).words.unwrap_err(), Why::OtherFormat);
    }

    #[test]
    fn a_missing_transcript_file_is_couldnt_fetch() {
        let listed = feed(&tag(VTT, "text/vtt", ""));
        for trouble in [
            Trouble::Gone,
            Trouble::Failed,
            Trouble::Refused,
            Trouble::TooBig,
        ] {
            let net = Net::of(&[(FEED, Ok(&listed)), (VTT, Err(trouble))]);
            assert_eq!(net.look(None).words.unwrap_err(), Why::NotFetched);
        }
    }

    /// A language is shown and saved, so it has to look like one.
    #[test]
    fn only_a_language_is_taken_for_one() {
        for (said, taken) in [
            ("en", Some("en")),
            ("en-US", Some("en-US")),
            (" pt_BR ", Some("pt-BR")),
            ("EN-us", Some("en-us")),
            ("eng", Some("en")),
            ("eng-GB", Some("en-GB")),
            ("yue", Some("yue")),
            ("zh-Hant-TW", Some("zh-Hant-TW")),
            ("", None),
            ("English (United States)", None),
            ("en\u{1b}[2J", None),
        ] {
            assert_eq!(language(Some(said)).as_deref(), taken, "{said:?}");
        }
        assert_eq!(language(None), None);
    }
}
