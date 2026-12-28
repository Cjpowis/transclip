//! A podcast's feed: reading it, and finding an episode in it. Nothing here
//! asks the internet for anything.

use quick_xml::XmlVersion;
use quick_xml::events::{BytesStart, Event};
use quick_xml::name::{Namespace, NamespaceResolver, ResolveResult};
use quick_xml::reader::Reader;

/// The most of each that's taken from a feed, which anyone can write. Of 46
/// real ones (27 December 2026), the longest tag had 501 bytes, the longest
/// title 196, and the most episodes were 2,805, with 3 transcripts for one.
const LONGEST_TAG: usize = 16 * 1024;
const LONGEST: usize = 1024;
const MOST_EPISODES: usize = 20_000;
const MOST_LISTED: usize = 50;

/// What a feed says, of what's needed here.
#[derive(Debug, Default)]
pub struct Feed {
    pub name: Option<String>,
    pub language: Option<String>,
    /// The addresses it says it's at itself.
    pub own: Vec<String>,
    pub episodes: Vec<Episode>,
}

#[derive(Debug, Default)]
pub struct Episode {
    pub title: String,
    /// In seconds since 1970.
    pub released: Option<i64>,
    /// The address of its sound.
    pub sound: Option<String>,
    /// In seconds.
    pub length: Option<f64>,
    pub transcripts: Vec<Listed>,
    /// The addresses of its other versions (`podcast:alternateEnclosure`),
    /// mostly video.
    pub videos: Vec<String>,
}

/// A transcript a feed lists (`podcast:transcript`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub url: String,
    /// "text/vtt", say.
    pub kind: String,
    pub language: Option<String>,
}

impl Feed {
    /// How many of its episodes list a transcript.
    pub fn listed(&self) -> usize {
        let listing = self.episodes.iter().filter(|e| !e.transcripts.is_empty());
        listing.count()
    }
}

/// It isn't a feed, or not all of one: what's missing can't be known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Broken;

/// What a tag's name belongs to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Space {
    /// RSS itself.
    Rss,
    /// Podcasting 2.0's, by either of its two names.
    Podcast,
    Itunes,
    Atom,
    Other,
}

impl Space {
    fn of(name: &ResolveResult) -> Space {
        match name {
            ResolveResult::Unbound => Space::Rss,
            ResolveResult::Bound(Namespace(
                "https://podcastindex.org/namespace/1.0"
                | "https://github.com/Podcastindex-org/podcast-namespace/blob/main/docs/1.0.md",
            )) => Space::Podcast,
            // Written with capitals here and there.
            ResolveResult::Bound(Namespace(name))
                if name.eq_ignore_ascii_case("http://www.itunes.com/dtds/podcast-1.0.dtd") =>
            {
                Space::Itunes
            }
            ResolveResult::Bound(Namespace("http://www.w3.org/2005/Atom")) => Space::Atom,
            _ => Space::Other,
        }
    }
}

/// Read a feed. Broken if it stops before its end, so that an episode or a
/// transcript further on isn't said not to be there, or if `stop` says to
/// give up.
pub fn read(xml: &[u8], stop: &dyn Fn() -> bool) -> Result<Feed, Broken> {
    let xml = String::from_utf8_lossy(xml);
    let mut reader = Reader::from_str(xml.trim_start_matches('\u{feff}'));
    let mut names = NamespaceResolver::default();
    // "Rock & roll", which isn't right but is meant.
    reader.config_mut().allow_dangling_amp = true;
    let mut feed = Feed::default();
    // The tags it's inside, and the words in the innermost so far.
    let mut inside: Vec<(Space, String)> = Vec::new();
    let mut words = String::new();
    let mut episode: Option<Episode> = None;
    let mut whole = false;
    for n in 0u32.. {
        if n.is_multiple_of(100) && stop() {
            return Err(Broken);
        }
        let event = reader.read_event().map_err(|_| Broken)?;
        let has_end = matches!(event, Event::Start(_));
        match event {
            Event::Start(tag) | Event::Empty(tag) => {
                // Looking for names in a long one takes the square of its
                // length.
                if tag.len() > LONGEST_TAG {
                    return Err(Broken);
                }
                names.push(&tag).map_err(|_| Broken)?;
                let space = Space::of(&names.resolve_element(tag.name()).0);
                if !has_end {
                    names.pop();
                }
                let name = tag.local_name().as_ref().to_string();
                if (space, name.as_str()) == (Space::Rss, "item") {
                    episode = Some(Episode::default());
                } else if let Some(episode) = &mut episode {
                    start(episode, &tag, space, &name, &inside);
                } else if (space, name.as_str()) == (Space::Atom, "link")
                    && within(&inside, Space::Rss, "channel")
                    && attribute(&tag, "rel").as_deref() == Some("self")
                    && feed.own.len() < MOST_LISTED
                {
                    feed.own.extend(attribute(&tag, "href"));
                }
                words.clear();
                if has_end {
                    inside.push((space, name));
                }
            }
            // Text comes in pieces, with what's written "&amp;" between them.
            Event::Text(text) => words.push_str(&text.html_content()),
            Event::CData(text) => words.push_str(&text),
            Event::GeneralRef(name) => match name.resolve_char_ref() {
                Ok(Some(c)) => words.push(c),
                _ => words.push_str(&written_as(&name)),
            },
            Event::End(_) => {
                names.pop();
                let (space, name) = inside.pop().ok_or(Broken)?;
                let parent = match inside.last() {
                    Some((Space::Rss, parent)) => parent.as_str(),
                    _ => "",
                };
                let said = match words.len() {
                    0..=LONGEST => words.trim(),
                    _ => "",
                };
                match (parent, space, name.as_str(), &mut episode) {
                    ("channel", Space::Rss, "language", None) if !said.is_empty() => {
                        feed.language = Some(said.to_string());
                    }
                    ("channel", Space::Rss, "title", None) if !said.is_empty() => {
                        feed.name = Some(said.to_string());
                    }
                    ("channel", Space::Itunes, "new-feed-url", None)
                        if !said.is_empty() && feed.own.len() < MOST_LISTED =>
                    {
                        feed.own.push(said.to_string());
                    }
                    ("item", Space::Rss, "title", Some(e)) => e.title = said.to_string(),
                    ("item", Space::Rss, "pubDate", Some(e)) => e.released = released(said),
                    ("item", Space::Itunes, "duration", Some(e)) => e.length = length(said),
                    (_, Space::Rss, "item", _) => {
                        feed.episodes.extend(episode.take());
                        if feed.episodes.len() > MOST_EPISODES {
                            return Err(Broken);
                        }
                    }
                    ("", Space::Rss, "rss", _) => whole = true,
                    _ => {}
                }
                words.clear();
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if whole { Ok(feed) } else { Err(Broken) }
}

/// What a tag says of something.
fn attribute(tag: &BytesStart, of: &str) -> Option<String> {
    let mut all = tag.attributes();
    let mut all = all.with_checks(false).flatten();
    let found = all.find(|a| a.key.as_ref() == of)?;
    // One with a plain "&" can't be read as it should be.
    let value = found.normalized_value(XmlVersion::Implicit1_0);
    let value = value.unwrap_or_else(|_| plain_ampersands(&found.value).into());
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_string())
}

/// Whether the innermost of the tags it's `inside` is this one.
fn within(inside: &[(Space, String)], space: Space, name: &str) -> bool {
    inside.last().is_some_and(|(s, n)| *s == space && n == name)
}

/// What an episode's own tags say as they start.
fn start(
    episode: &mut Episode,
    tag: &BytesStart,
    space: Space,
    name: &str,
    inside: &[(Space, String)],
) {
    let said = |of: &str| attribute(tag, of);
    let within = |space: Space, name: &str| within(inside, space, name);
    match (space, name) {
        (Space::Rss, "enclosure") if within(Space::Rss, "item") && episode.sound.is_none() => {
            episode.sound = said("url");
        }
        (Space::Podcast, "transcript")
            if within(Space::Rss, "item") && episode.transcripts.len() < MOST_LISTED =>
        {
            episode.transcripts.extend(said("url").map(|url| Listed {
                url,
                kind: said("type").unwrap_or_default().to_ascii_lowercase(),
                language: said("language"),
            }));
        }
        (Space::Podcast, "source")
            if within(Space::Podcast, "alternateEnclosure")
                && episode.videos.len() < MOST_LISTED =>
        {
            episode.videos.extend(said("uri"));
        }
        _ => {}
    }
}

/// An address with a "&" that should have been written "&amp;", and maybe
/// others that were.
fn plain_ampersands(value: &str) -> String {
    let mut plain = value.to_string();
    for name in ["lt", "gt", "quot", "apos", "amp"] {
        plain = plain.replace(&format!("&{name};"), &written_as(name));
    }
    plain
}

/// What "&name;" stands for, of the five names XML has. Any other is left as
/// it's written.
fn written_as(name: &str) -> String {
    match name {
        "amp" => "&".into(),
        "lt" => "<".into(),
        "gt" => ">".into(),
        "quot" => "\"".into(),
        "apos" => "'".into(),
        other => format!("&{other};"),
    }
}

/// A date as feeds write them ("Tue, 15 Dec 2026 08:00:00 GMT"), in seconds
/// since 1970.
fn released(date: &str) -> Option<i64> {
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let lower = date.to_ascii_lowercase();
    let mut parts = lower
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|p| !p.is_empty())
        .skip_while(|p| p.starts_with(|c: char| c.is_ascii_alphabetic()));
    let day: i64 = parts.next()?.parse().ok()?;
    let month = parts.next()?;
    let month = MONTHS.iter().position(|m| month.starts_with(m))? as i64 + 1;
    let year: i64 = parts.next()?.parse().ok()?;
    let mut clock = parts.next()?.split(':').map(str::parse::<i64>);
    let (hour, minute) = (clock.next()?.ok()?, clock.next()?.ok()?);
    let second = clock.next().unwrap_or(Ok(0)).ok()?;
    let fits = (1..=31).contains(&day)
        && (1970..=9999).contains(&year)
        && (0..24).contains(&hour)
        && (0..60).contains(&minute)
        && (0..=60).contains(&second);
    if !fits {
        return None;
    }
    let ahead = zone(parts.next().unwrap_or("gmt"));
    let days = crate::ytdlp::days_from_civil(year, month, day);
    Some(days * 86_400 + hour * 3600 + minute * 60 + second - ahead)
}

/// How far ahead of UTC a time zone is, in seconds: "+0130", "est". One not
/// known here is taken for UTC.
fn zone(zone: &str) -> i64 {
    let hours = match zone {
        "est" | "cdt" => -5,
        "edt" => -4,
        "cst" | "mdt" => -6,
        "mst" | "pdt" => -7,
        "pst" => -8,
        _ => 0,
    };
    let sign = if zone.starts_with('-') { -1 } else { 1 };
    let digits = zone.trim_start_matches(['+', '-']).replace(':', "");
    match digits.parse::<i64>() {
        Ok(n) if digits.len() == 4 => sign * (n / 100 * 3600 + n % 100 * 60),
        _ => hours * 3600,
    }
}

/// A length as feeds write them, in seconds: "2101", "35:01", "0:35:01".
/// None if it can't be read, or says there's none.
fn length(said: &str) -> Option<f64> {
    let parts: Vec<&str> = said.trim().split(':').collect();
    let plain = |p: &&str| p.starts_with(|c: char| c.is_ascii_digit());
    if parts.len() > 3 || !parts.iter().all(plain) {
        return None;
    }
    let mut total = 0.0;
    for part in parts {
        total = total * 60.0 + part.parse::<f64>().ok()?;
    }
    (total > 0.0 && total.is_finite()).then_some(total)
}

/// An episode to find, by what's known of it from elsewhere.
#[derive(Debug, Default)]
pub struct Wanted {
    pub title: String,
    pub released: Option<i64>,
    pub sound: Option<String>,
    pub length: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Match {
    /// Which of the episodes it is.
    One(usize),
    /// None of them is anything like it.
    NotThere,
    /// More than one could be it, or one might be but it isn't certain.
    Unsure,
}

/// Find an episode in a feed. No fact is enough alone: at least two agree, one
/// of them its title or its sound's address. The wrong episode's words would
/// be worse than none, so when it isn't clear there's no answer.
///
/// Tried on 5,003 real episodes and in 459 feeds (27 December 2026): no other
/// episode was ever found for one, there or not.
pub fn find(episodes: &[Episode], wanted: &Wanted) -> Match {
    find_by(episodes, wanted, false)
}

/// The same in a feed that may not be the podcast's own, which has to have its
/// sound, its time and its title all right.
pub fn find_strictly(episodes: &[Episode], wanted: &Wanted) -> Match {
    find_by(episodes, wanted, true)
}

fn find_by(episodes: &[Episode], wanted: &Wanted, strictly: bool) -> Match {
    let ends_like = |e: &Episode| ends_with(e.sound.as_deref(), wanted.sound.as_deref());
    // Not one of a video podcast's streams, which no feed has.
    let own_file = wanted.sound.as_deref().is_some_and(|s| {
        let path = s.split(['?', '#']).next().unwrap_or_default();
        !path.to_ascii_lowercase().ends_with(".m3u8")
    });
    /// Release times this near are the same.
    const NEAR: i64 = 120;
    const HOUR: i64 = 3600;
    /// Lengths this near are, in seconds.
    const SAME_LENGTH: f64 = 2.0;

    // An address two of them end with says nothing about either.
    let mut ending = episodes
        .iter()
        .enumerate()
        .filter(|(_, e)| ends_like(e))
        .map(|(i, _)| i);
    let by_address = match (ending.next(), ending.next()) {
        (Some(only), None) => Some(only),
        _ => None,
    };
    // Those that fit, and whether everything about them does.
    let mut fit: Vec<(usize, bool)> = Vec::new();
    for (i, episode) in episodes.iter().enumerate() {
        let apart = episode
            .released
            .zip(wanted.released)
            .map(|(a, b)| (a - b).abs());
        let time = apart.is_some_and(|apart| apart <= NEAR);
        // A time zone written wrongly. News on the hour would look like that,
        // but its sound would be another file.
        let hours_out = !time
            && !own_file
            && apart.is_some_and(|apart| {
                let over = apart % HOUR;
                apart <= 14 * HOUR + NEAR && over.min(HOUR - over) <= NEAR
            });
        let address = by_address == Some(i);
        if !time && !hours_out && !address {
            continue;
        }
        let numbers = numbers_agree(&wanted.title, &episode.title);
        let title = numbers && same_title(&wanted.title, &episode.title);
        let whole_title = || words(&wanted.title) == words(&episode.title);
        let lengths = episode.length.zip(wanted.length);
        let length = lengths.map(|(a, b)| (a - b).abs() <= SAME_LENGTH);
        let same_length = length == Some(true);
        let loosely = || {
            (time && address && numbers)
                // With no length to go by, "Part A" is nearly "Part B".
                || (time && title && (same_length || length.is_none() && whole_title()))
                || (hours_out && title && same_length)
                || (address && title && same_length)
        };
        if (time && address && title) || (!strictly && loosely()) {
            fit.push((i, time && address && title && same_length));
        }
    }
    match fit.as_slice() {
        [] => {
            // It isn't said not to be there if anything about it is.
            let like = |e: &Episode| {
                let time = e.released.zip(wanted.released);
                time.is_some_and(|(a, b)| (a - b).abs() <= NEAR)
                    || ends_like(e)
                    || same_title(&wanted.title, &e.title)
            };
            match episodes.iter().any(like) {
                true => Match::Unsure,
                false => Match::NotThere,
            }
        }
        [(i, _)] => Match::One(*i),
        several => {
            let mut all = several.iter().filter(|(_, all)| *all);
            match (all.next(), all.next()) {
                (Some((i, _)), None) => Match::One(*i),
                _ => Match::Unsure,
            }
        }
    }
}

/// Whether the address a feed has for an episode's sound ends with the whole
/// of `given`. What's in front is where podcasts put services that count
/// listeners. Everything else has to be the same: any of it might tell one
/// episode from another, and nobody can say which.
pub fn ends_with(feeds: Option<&str>, given: Option<&str>) -> bool {
    /// Its pieces (the site first), and what's after the "?".
    fn pieces(address: &str) -> Option<(Vec<&str>, &str)> {
        let (_, rest) = address.split_once("://")?;
        let rest = rest.split('#').next().unwrap_or_default();
        let (place, query) = rest.split_once('?').unwrap_or((rest, ""));
        Some((place.split('/').collect(), query))
    }
    let (Some((feeds, feeds_query)), Some((given, query))) =
        (feeds.and_then(pieces), given.and_then(pieces))
    else {
        return false;
    };
    let Some(extra) = feeds.len().checked_sub(given.len()) else {
        return false;
    };
    let end = &feeds[extra..];
    given.len() >= 2
        && feeds_query == query
        && end[0].eq_ignore_ascii_case(given[0])
        && end[1..] == given[1..]
}

/// A title's words, in lower case, without punctuation.
fn words(title: &str) -> Vec<String> {
    title
        .to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

/// Whether two titles are the same but for punctuation, or nearly all the
/// words of the shorter are in the longer.
fn same_title(a: &str, b: &str) -> bool {
    let (a, b) = (words(a), words(b));
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a == b {
        return true;
    }
    let set = |words: Vec<String>| words.into_iter().collect::<std::collections::HashSet<_>>();
    let (a, b) = (set(a), set(b));
    let shared = a.intersection(&b).count();
    let shorter = a.len().min(b.len());
    shorter >= 3 && shared * 10 >= shorter * 8
}

/// Whether two names are the same, but for capitals and punctuation. "Harbour
/// Lights Fans" isn't Harbour Lights.
pub fn same_name(a: &str, b: &str) -> bool {
    let (a, b) = (words(a), words(b));
    !a.is_empty() && a == b
}

/// Whether the numbers in two titles could be the same episode's: all of
/// one's are in the other's, together and in order. "184: NoirNet 2" and
/// "NoirNet 2" are; "Part 1" and "Part 2" never.
fn numbers_agree(a: &str, b: &str) -> bool {
    let (a, b) = (numbers(a), numbers(b));
    let (shorter, longer) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    shorter.is_empty() || longer.windows(shorter.len()).any(|part| part == shorter)
}

/// The numbers in a title, however they're written, in order.
fn numbers(title: &str) -> Vec<String> {
    const WRITTEN: [&str; 24] = [
        "i", "ii", "iii", "iv", "v", "vi", "vii", "viii", "ix", "x", "one", "two", "three", "four",
        "five", "six", "seven", "eight", "nine", "ten", "first", "second", "third", "final",
    ];
    let mut found = Vec::new();
    for word in words(title) {
        // "ep12" is a word and a number.
        let mut rest = word.as_str();
        while let Some(c) = rest.chars().next() {
            let digit = c.is_ascii_digit();
            let letter = c.is_ascii_lowercase();
            let end = rest
                .find(|n: char| n.is_ascii_digit() != digit || n.is_ascii_lowercase() != letter)
                .unwrap_or(rest.len());
            let (piece, after) = rest.split_at(end);
            if digit {
                let plain = piece.trim_start_matches('0');
                found.push(if plain.is_empty() { "0" } else { plain }.to_string());
            } else if WRITTEN.contains(&piece) {
                found.push(piece.to_string());
            }
            rest = after;
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A feed with `items`, and `more` on its first tag.
    fn feed(more: &str, items: &str) -> String {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:itunes="http://www.itunes.com/dtds/podcast-1.0.dtd" {more}>
<channel><title>Harbour Lights Radio</title><language>en-GB</language>
{items}
</channel></rss>"#
        )
    }

    fn read(xml: &[u8]) -> Result<Feed, Broken> {
        super::read(xml, &|| false)
    }

    /// Feeds made to take for ever, or all the memory there is. (The first
    /// took quick-xml ten seconds for each two megabytes, squared.)
    #[test]
    fn a_feed_made_to_be_slow_is_given_up_on() {
        let names: String = (0..60_000).map(|i| format!(" a{i}=''")).collect();
        let again = " z=''".repeat(100_000);
        let tag = format!("<rss xmlns:a='b'{names}{again}></rss>");
        let start = std::time::Instant::now();
        assert_eq!(read(tag.as_bytes()).unwrap_err(), Broken);
        assert!(start.elapsed() < std::time::Duration::from_secs(2));
        // More episodes than anyone has made.
        let many = feed(NEW, &"<item></item>".repeat(MOST_EPISODES + 1));
        assert_eq!(read(many.as_bytes()).unwrap_err(), Broken);
        // What's far too long to be what it says it is isn't kept.
        let long = "1 ".repeat(LONGEST);
        let item = format!(
            "<item><title>{long}</title><itunes:duration>{}</itunes:duration></item>",
            "1:".repeat(LONGEST)
        );
        let one = read_one(NEW, &item);
        assert_eq!((one.title.as_str(), one.length), ("", None));
        let listed = r#"<podcast:transcript url="https://a.com/x" type="text/vtt"/>"#;
        let one = read_one(NEW, &format!("<item>{}</item>", listed.repeat(1000)));
        assert_eq!(one.transcripts.len(), MOST_LISTED);
    }

    #[test]
    fn reading_stops_when_it_is_told_to() {
        let whole = feed(NEW, &"<item><title>x</title></item>".repeat(5000));
        let asked = std::cell::Cell::new(0);
        let stop = || {
            asked.set(asked.get() + 1);
            asked.get() > 3
        };
        assert_eq!(super::read(whole.as_bytes(), &stop).unwrap_err(), Broken);
        assert_eq!(asked.get(), 4);
    }

    /// Text allows for a plain "&" (see below), and so do addresses.
    #[test]
    fn an_address_with_a_plain_ampersand_is_read() {
        let item = r#"<item><enclosure url="https://a.com/x.mp3?a=1&b=2&amp;c=3"/>
            <podcast:transcript url='https://a.com/x.vtt?a=1&b=2' type="text/vtt"/></item>"#;
        let one = read_one(NEW, item);
        assert_eq!(
            one.sound.as_deref(),
            Some("https://a.com/x.mp3?a=1&b=2&c=3")
        );
        assert_eq!(one.transcripts[0].url, "https://a.com/x.vtt?a=1&b=2");
    }

    fn read_one(more: &str, item: &str) -> Episode {
        let mut feed = read(feed(more, item).as_bytes()).unwrap();
        assert_eq!(feed.episodes.len(), 1);
        feed.episodes.remove(0)
    }

    const NEW: &str = r#"xmlns:podcast="https://podcastindex.org/namespace/1.0""#;

    #[test]
    fn its_own_name_is_told_from_a_pictures_and_an_episodes() {
        let xml = "<rss><channel><image><title>A picture</title></image>
            <title>Harbour &amp; Lights</title><item><title>One</title></item>
            <image><title>Another</title></image></channel></rss>";
        let feed = read(xml.as_bytes()).unwrap();
        assert_eq!(feed.name.as_deref(), Some("Harbour & Lights"));
        assert_eq!(feed.episodes[0].title, "One");
    }

    #[test]
    fn a_feeds_own_address_is_read_from_both_tags() {
        let names = r#"xmlns:atom="http://www.w3.org/2005/Atom"
            xmlns:itunes="http://www.itunes.com/dtds/podcast-1.0.dtd""#;
        let own = |inside: &str| {
            let xml = format!("<rss {names}><channel><title>One</title>{inside}</channel></rss>");
            read(xml.as_bytes()).unwrap().own
        };
        let link = r#"<atom:link href="https://a.com/feed?a=1&amp;b=2" rel="self" type="application/rss+xml"/>"#;
        let moved = "<itunes:new-feed-url> https://b.com/feed </itunes:new-feed-url>";
        assert_eq!(
            own(&format!("{link}{moved}")),
            ["https://a.com/feed?a=1&b=2", "https://b.com/feed"]
        );
        // What an episode says, or a picture, or what isn't said to be itself.
        for not in [
            format!("<item>{link}{moved}</item>"),
            format!("<image>{link}{moved}</image>"),
            link.replace("self", "next"),
            link.replace(r#" rel="self""#, ""),
            link.replace("atom:", ""),
            moved.replace("itunes:", ""),
            r#"<atom:link rel="self"/>"#.into(),
        ] {
            assert!(own(&not).is_empty(), "{not}");
        }
        // Nor any number of them.
        assert!(own(&link.repeat(5000)).len() <= MOST_LISTED);
    }

    #[test]
    fn an_episode_is_read_with_its_transcripts() {
        let old = r#"xmlns:podcast="https://github.com/Podcastindex-org/podcast-namespace/blob/main/docs/1.0.md""#;
        let other_prefix = r#"xmlns:pod="https://podcastindex.org/namespace/1.0""#;
        for (names, prefix) in [(NEW, "podcast"), (old, "podcast"), (other_prefix, "pod")] {
            let item = format!(
                r#"<item><title>12: The Lighthouse Keeper</title>
                <itunes:title>Not this one</itunes:title>
                <pubDate>Tue, 15 Dec 2026 08:00:00 GMT</pubDate>
                <itunes:duration>34:54</itunes:duration>
                <enclosure url="https://t.site.com/r/audio.site.com/12.mp3?a=1&amp;b=2" length="1" type="audio/mpeg"/>
                <{prefix}:transcript url="https://site.com/12.vtt" type="text/vtt" language="en" rel="captions"/>
                <{prefix}:transcript url="https://site.com/12.srt" type="application/x-subrip"></{prefix}:transcript>
                <{prefix}:transcript type="text/html"/>
                <{prefix}:alternateEnclosure type="video/youtube"><{prefix}:source uri="https://youtu.be/abc123XYZ_0"/></{prefix}:alternateEnclosure>
                </item>"#
            );
            let one = read_one(names, &item);
            assert_eq!(one.title, "12: The Lighthouse Keeper");
            assert_eq!(one.released, Some(1797321600));
            assert_eq!(one.length, Some(2094.0));
            assert_eq!(
                one.sound.as_deref(),
                Some("https://t.site.com/r/audio.site.com/12.mp3?a=1&b=2")
            );
            let listed = |url: &str, kind: &str, language: Option<&str>| Listed {
                url: url.into(),
                kind: kind.into(),
                language: language.map(str::to_string),
            };
            assert_eq!(
                one.transcripts,
                [
                    listed("https://site.com/12.vtt", "text/vtt", Some("en")),
                    listed("https://site.com/12.srt", "application/x-subrip", None),
                ]
            );
            assert_eq!(one.videos, ["https://youtu.be/abc123XYZ_0"]);
        }
        let whole = read(feed("", "").as_bytes()).unwrap();
        assert_eq!(whole.language.as_deref(), Some("en-GB"));
        assert!(whole.episodes.is_empty());
    }

    /// The reader gives a title in pieces.
    #[test]
    fn a_title_is_put_together_from_all_its_parts() {
        for (written, title) in [
            ("Q&amp;A <![CDATA[& more]]> &#8211; one", "Q&A & more – one"),
            ("<![CDATA[ Fish & chips <3 ]]>", "Fish & chips <3"),
            ("&lt;b&gt; &quot;x&quot; &apos;y&apos;", "<b> \"x\" 'y'"),
            ("Rock & roll", "Rock & roll"),
            ("Caf&eacute;", "Caf&eacute;"),
            ("Two\n  lines", "Two\n  lines"),
        ] {
            let one = read_one("", &format!("<item><title>{written}</title></item>"));
            assert_eq!(one.title, title, "{written}");
        }
    }

    #[test]
    fn a_transcript_outside_an_episode_is_not_an_episodes() {
        let tag = r#"<podcast:transcript url="https://site.com/x.vtt" type="text/vtt"/>"#;
        let all = format!(
            "{tag}<item><title>One</title><podcast:alternateEnclosure>{tag}\
             </podcast:alternateEnclosure></item>{tag}"
        );
        assert!(read_one(NEW, &all).transcripts.is_empty());
    }

    #[test]
    fn a_tag_that_only_looks_like_a_transcript_is_not_one() {
        let item = r#"<item><title>One</title>
            <transcript url="https://site.com/a.vtt" type="text/vtt"/>
            <other:transcript url="https://site.com/b.vtt" type="text/vtt"/>
            <nobody:transcript url="https://site.com/c.vtt" type="text/vtt"/></item>"#;
        let names = r#"xmlns:other="https://other.example/podcast""#;
        assert!(read_one(names, item).transcripts.is_empty());
    }

    /// None listed is a thing to say; not having seen it all is another.
    #[test]
    fn a_feed_that_ends_early_is_broken() {
        let whole = feed(
            NEW,
            "<item><title>One</title></item><item><title>Two</title></item>",
        );
        assert!(read(whole.as_bytes()).is_ok());
        for part in ["</item><item>", "<title>Two", "</channel>", "</rss>"] {
            let cut = &whole[..whole.find(part).unwrap() + 3];
            assert_eq!(read(cut.as_bytes()).unwrap_err(), Broken, "{cut}");
        }
        for other in [
            "",
            "Not found",
            "<!DOCTYPE html><html><head><title>Sign in</title></head><body><p>Hello<br></body></html>",
            "<html><body>Sign in to the Wi-Fi</body></html>",
            "{\"error\":\"no\"}",
        ] {
            assert_eq!(read(other.as_bytes()).unwrap_err(), Broken, "{other}");
        }
    }

    #[test]
    fn dates_are_read_in_every_usual_form() {
        for said in [
            "Tue, 15 Dec 2026 08:00:00 GMT",
            "Tue, 15 Dec 2026 08:00:00 +0000",
            "15 Dec 2026 08:00:00 -0000",
            "Tue, 15 Dec 2026 08:00:00 UT",
            "Tue, 15 Dec 2026 08:00 Z",
            "Tue, 15 Dec 2026 03:00:00 EST",
            "Tue, 15 Dec 2026 00:00:00 PST",
            "Tue, 15 Dec 2026 09:30:00 +0130",
            "Mon, 14 Dec 2026 22:00:00 -1000",
            "tue,15 dec 2026 08:00:00 gmt",
        ] {
            assert_eq!(released(said), Some(1797321600), "{said}");
        }
        for not in [
            "",
            "yesterday",
            "15 Foo 2026 08:00:00 GMT",
            "32 Dec 2026 08:00:00 GMT",
            "Dec 15 2026",
        ] {
            assert_eq!(released(not), None, "{not}");
        }
    }

    #[test]
    fn lengths_are_read_in_every_usual_form() {
        for (said, seconds) in [
            ("2101", Some(2101.0)),
            ("35:01", Some(2101.0)),
            ("0:35:01", Some(2101.0)),
            ("00:35:01", Some(2101.0)),
            (" 2101 ", Some(2101.0)),
            ("0", None),
            ("", None),
            ("35m", None),
            ("1:2:3:4", None),
            ("-5", None),
            ("inf", None),
        ] {
            assert_eq!(length(said), seconds, "{said}");
        }
    }

    const NOW: i64 = 1_797_321_600;

    fn episode(title: &str, released: i64, sound: &str, length: f64) -> Episode {
        Episode {
            title: title.into(),
            released: Some(released),
            sound: Some(sound.into()),
            length: (length > 0.0).then_some(length),
            ..Episode::default()
        }
    }

    fn wanted(title: &str, released: i64, sound: &str, length: f64) -> Wanted {
        Wanted {
            title: title.into(),
            released: Some(released),
            sound: Some(sound.into()),
            length: (length > 0.0).then_some(length),
        }
    }

    const A: &str = "https://a.com/12.mp3";
    const B: &str = "https://a.com/other.mp3";
    const HOUR: i64 = 3600;

    /// Any two of them would do in the podcast's own.
    #[test]
    fn strictly_all_three_have_to_match() {
        const NOW: i64 = 1_797_321_600;
        const A: &str = "https://audio.site.com/12.mp3";
        let there = |title: &str, released, sound: &str| Episode {
            title: title.into(),
            released: Some(released),
            sound: Some(sound.into()),
            length: Some(2101.0),
            ..Episode::default()
        };
        let whole = "12: The Lighthouse Keeper";
        let want = wanted(whole, NOW, A, 2101.0);
        let counted = "https://count.com/r/audio.site.com/12.mp3";
        let right = there("12. The lighthouse keeper", NOW + 60, counted);
        assert_eq!(find_strictly(&[right], &want), Match::One(0));
        for (loosely, episode) in [
            (Match::One(0), there("A day at the harbour", NOW, A)),
            (Match::One(0), there(whole, NOW + 86_400, A)),
            (
                Match::One(0),
                there(whole, NOW, "https://audio.site.com/x.mp3"),
            ),
        ] {
            let all = [episode];
            assert_eq!(find(&all, &want), loosely, "{all:?}");
            assert_eq!(find_strictly(&all, &want), Match::Unsure, "{all:?}");
        }
        let other = there("3: Bread", 0, "https://audio.site.com/3.mp3");
        assert_eq!(find_strictly(&[other], &want), Match::NotThere);
        // Nor when nobody knows where the sound is, or only of its stream.
        let list = "https://play.site.com/12.m3u8";
        for sound in [None, Some(list.to_string())] {
            let want = Wanted {
                sound,
                ..wanted(whole, NOW, A, 2101.0)
            };
            let all = [there(whole, NOW, A)];
            assert_eq!(find_strictly(&all, &want), Match::Unsure);
        }
    }

    #[test]
    fn an_episode_is_found_by_two_facts_that_include_its_title_or_address() {
        let want = wanted("184: NoirNet 2, the Harbour Job", NOW, A, 2101.0);
        for (why, there) in [
            (
                "everything",
                episode("184: NoirNet 2, the Harbour Job", NOW, A, 2101.0),
            ),
            (
                "time and address",
                episode("A new name entirely", NOW + 90, A, 0.0),
            ),
            (
                "time and title",
                episode("184 NoirNet 2 - The Harbour Job", NOW - 90, B, 0.0),
            ),
            (
                "time, title and length",
                episode("184 - noirnet 2 (the harbour job)!", NOW, B, 2100.0),
            ),
            (
                "address, title and length, hours out",
                episode("NoirNet 2: The Harbour Job", NOW + 4 * HOUR, A, 2101.0),
            ),
            (
                "address, title and length",
                episode(
                    "NoirNet 2: The Harbour Job",
                    NOW - 90 * 24 * HOUR,
                    A,
                    2101.0,
                ),
            ),
        ] {
            assert_eq!(find(&[there], &want), Match::One(0), "{why}");
        }
        // Without a date on either side, there's still the last way.
        let mut undated = episode("NoirNet 2: The Harbour Job", 0, A, 2101.0);
        undated.released = None;
        assert_eq!(find(&[undated], &want), Match::One(0));
        // Two words nearly the same aren't enough to go by.
        let short = [episode("NoirNet 2", NOW, B, 2101.0)];
        assert_eq!(
            find(&short, &wanted("184: NoirNet 2", NOW, A, 2101.0)),
            Match::Unsure
        );
    }

    #[test]
    fn one_fact_alone_never_finds_an_episode() {
        let want = wanted("NoirNet 2", NOW, A, 2101.0);
        let long_ago = NOW - 90 * 24 * HOUR;
        for (why, there) in [
            ("time", episode("Something else", NOW, B, 0.0)),
            ("time and length", episode("Something else", NOW, B, 2101.0)),
            ("title", episode("NoirNet 2", long_ago, B, 0.0)),
            (
                "title and length",
                episode("NoirNet 2", long_ago, B, 2101.0),
            ),
            ("address", episode("Something else", long_ago, A, 0.0)),
            (
                "address and length",
                episode("Something else", long_ago, A, 2101.0),
            ),
            (
                "time and title, but not length",
                episode("NoirNet 2", NOW, B, 1000.0),
            ),
        ] {
            assert_eq!(find(&[there], &want), Match::Unsure, "{why}");
        }
        // Only when nothing agrees is it said not to be there.
        assert_eq!(find(&[], &want), Match::NotThere);
        let other = episode("Something else", long_ago, B, 2101.0);
        assert_eq!(find(&[other], &want), Match::NotThere);
    }

    #[test]
    fn part_one_is_never_taken_for_part_two() {
        for (one, two) in [
            (
                "The Rise of the Harbour (Part 1)",
                "The Rise of the Harbour (Part 2)",
            ),
            (
                "The Rise of the Harbour Part One",
                "The Rise of the Harbour Part Two",
            ),
            ("The Rise of the Harbour II", "The Rise of the Harbour III"),
            (
                "The Rise of the Harbour, First",
                "The Rise of the Harbour, Final",
            ),
            (
                "Harbour news for 12 December",
                "Harbour news for 13 December",
            ),
            ("Harbour news, episode 012", "Harbour news, episode 13"),
        ] {
            let want = wanted(one, NOW, B, 2101.0);
            let other = episode(two, NOW, "https://a.com/13.mp3", 2101.0);
            assert_eq!(
                find(std::slice::from_ref(&other), &want),
                Match::Unsure,
                "{two}"
            );
            let both = [other, episode(one, NOW, "https://a.com/12.mp3", 2101.0)];
            assert_eq!(find(&both, &want), Match::One(1), "{one}");
            // Nor by the address, if that's been used again.
            let again = [episode(two, NOW, B, 2101.0)];
            assert_eq!(find(&again, &want), Match::Unsure, "{two}");
        }
    }

    #[test]
    fn an_episode_listed_twice_is_not_guessed_at() {
        let want = wanted("Harbour news", NOW, A, 2101.0);
        let twice = [
            episode("Harbour news", NOW, B, 2101.0),
            episode("Harbour news", NOW, "https://a.com/3.mp3", 2101.0),
        ];
        assert_eq!(find(&twice, &want), Match::Unsure);
        // Unless everything fits just one of them.
        let one = [
            episode("Harbour news", NOW, B, 2101.0),
            episode("Harbour news", NOW, A, 2101.0),
        ];
        assert_eq!(find(&one, &want), Match::One(1));
        // An address two of them share says nothing about either.
        let shared = [
            episode("Old", NOW, A, 0.0),
            episode("Older", NOW - 24 * HOUR, A, 0.0),
        ];
        assert_eq!(find(&shared, &want), Match::Unsure);
    }

    #[test]
    fn a_date_out_by_whole_hours_needs_title_and_length() {
        let stream = "https://play.a.com/2/master.m3u8?x=1";
        let want = wanted("Harbour news", NOW, stream, 2101.0);
        for (out, length, found) in [
            (4 * HOUR, 2101.0, Match::One(0)),
            (-14 * HOUR, 2101.0, Match::One(0)),
            (4 * HOUR + 60, 2101.0, Match::One(0)),
            (4 * HOUR - 60, 2101.0, Match::One(0)),
            (4 * HOUR + 600, 2101.0, Match::Unsure),
            (15 * HOUR, 2101.0, Match::Unsure),
            (4 * HOUR, 0.0, Match::Unsure),
            (4 * HOUR, 2000.0, Match::Unsure),
        ] {
            let there = [episode("Harbour news", NOW + out, B, length)];
            assert_eq!(find(&there, &want), found, "{out} {length}");
        }
        // News on the hour, all of one name and length, with only the latest
        // in the feed. Its sound is another file.
        let want = wanted("Harbour news", NOW, A, 300.0);
        let latest = [episode("Harbour news", NOW + 3 * HOUR, B, 300.0)];
        assert_eq!(find(&latest, &want), Match::Unsure);
    }

    /// Several released together, as whole books are.
    #[test]
    fn with_no_length_to_go_by_the_titles_must_be_the_same() {
        for (one, two) in [
            (
                "The Sea Wall: Chapter Eleven",
                "The Sea Wall: Chapter Twelve",
            ),
            ("The Sea Wall, Part A", "The Sea Wall, Part B"),
            (
                "Harbour news this fine morning",
                "Harbour news this fine evening",
            ),
        ] {
            let want = wanted(one, NOW, A, 300.0);
            let other = [episode(two, NOW, B, 0.0)];
            assert_eq!(find(&other, &want), Match::Unsure, "{two}");
            let same = [episode(&one.to_uppercase(), NOW, B, 0.0)];
            assert_eq!(find(&same, &want), Match::One(0), "{one}");
        }
    }

    /// Each with a title that's been rewritten, so that the address decides.
    #[test]
    fn addresses_are_compared_whole() {
        let (one, two) = (Match::One(0), Match::Unsure);
        for (why, there, given, found) in [
            (
                "a site's name inside the path",
                &[
                    "https://cdn.a.com/12/files.b.com/audio.mp3",
                    "https://cdn.a.com/13/files.b.com/audio.mp3",
                ][..],
                "https://cdn.a.com/12/files.b.com/audio.mp3",
                &one,
            ),
            (
                "the same, with only the other there",
                &["https://cdn.a.com/13/files.b.com/audio.mp3"],
                "https://cdn.a.com/12/files.b.com/audio.mp3",
                &two,
            ),
            (
                "a folder that looks like a site",
                &[
                    "https://a.com/s1.show/12.mp3",
                    "https://a.com/s2.show/12.mp3",
                ],
                "https://a.com/s1.show/12.mp3",
                &one,
            ),
            (
                "only what's after the ? differs",
                &["https://a.com/play?id=12", "https://a.com/play?id=13"],
                "https://a.com/play?id=12",
                &one,
            ),
            (
                "the same, with only the other there",
                &["https://a.com/play?id=13"],
                "https://a.com/play?id=12",
                &two,
            ),
            (
                "in another order",
                &["https://a.com/p?x=1&id=12"],
                "https://a.com/p?id=12&x=1",
                &two,
            ),
            (
                "tracking services in front",
                &["https://t.com/e/2/u.com/r.mp3/host.com/12.mp3"],
                "https://host.com/12.mp3",
                &one,
            ),
            (
                "two that end the same",
                &[
                    "https://t.com/12/host.com/a.mp3",
                    "https://t.com/13/host.com/a.mp3",
                ],
                "https://host.com/a.mp3",
                &two,
            ),
            (
                "capitals in the path",
                &["https://a.com/EP12.mp3"],
                "https://a.com/ep12.mp3",
                &two,
            ),
            (
                "capitals in the site",
                &["https://A.com/12.mp3"],
                "https://a.COM/12.mp3",
                &one,
            ),
            (
                "coded characters",
                &["https://a.com/a%20b.mp3"],
                "https://a.com/a b.mp3",
                &two,
            ),
            (
                "a site that ends the same",
                &["https://x.com/nothost.com/12.mp3"],
                "https://host.com/12.mp3",
                &two,
            ),
            (
                "a name in front of the site",
                &["https://host.com@evil.com/12.mp3"],
                "https://host.com/12.mp3",
                &two,
            ),
            ("only the site", &["https://a.com"], "https://a.com", &two),
        ] {
            let there: Vec<Episode> = there
                .iter()
                .enumerate()
                .map(|(i, sound)| episode(["Rewritten", "Another"][i], NOW, sound, 0.0))
                .collect();
            let want = wanted("Daily news", NOW, given, 1800.0);
            assert_eq!(&find(&there, &want), found, "{why}");
        }
    }
}
