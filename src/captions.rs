//! Reading caption files: YouTube's json3, and the WebVTT and SRT that other
//! sites have.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::Value;

use crate::text::{Timed, is_note};

#[derive(Deserialize)]
struct Json3 {
    #[serde(default)]
    events: Vec<Event>,
}

#[derive(Deserialize)]
struct Event {
    #[serde(rename = "tStartMs")]
    start_ms: Option<f64>,
    #[serde(rename = "dDurationMs")]
    dur_ms: Option<f64>,
    segs: Option<Vec<Seg>>,
    /// The window it's a new line in, as in automatic transcripts. The lines
    /// in it roll up, each still there while the next one is said.
    #[serde(rename = "wWinId")]
    window: Option<Value>,
    /// Its place on the screen and its style.
    #[serde(rename = "wpWinPosId")]
    place: Option<Value>,
    #[serde(rename = "wsWinStyleId")]
    style: Option<Value>,
    #[serde(rename = "pPenId")]
    pen: Option<Value>,
}

#[derive(Deserialize)]
struct Seg {
    utf8: Option<String>,
    #[serde(rename = "pPenId")]
    pen: Option<Value>,
}

pub fn load(path: &Path) -> Result<Vec<Timed>> {
    let raw = std::fs::read_to_string(path).context("couldn't read the captions file")?;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if name.ends_with(".vtt") || name.ends_with(".srt") {
        cues(&raw)
    } else {
        parse(&raw)
    }
}

pub fn parse(raw: &str) -> Result<Vec<Timed>> {
    let j: Json3 = serde_json::from_str(raw).context("captions weren't in the expected format")?;
    let mut out: Vec<Timed> = Vec::new();
    // How the last one looked.
    let mut last_look = None;
    for e in j.events {
        let Some(segs) = e.segs else { continue };
        // Its text, in runs that each have one pen.
        let mut runs: Vec<(Option<Value>, String)> = Vec::new();
        for seg in segs {
            let said = seg.utf8.unwrap_or_default();
            match runs.last_mut() {
                Some((pen, run)) if *pen == seg.pen => run.push_str(&said),
                _ => runs.push((seg.pen, said)),
            }
        }
        let joined: String = runs.iter().map(|(_, run)| run.as_str()).collect();
        let text = crate::text::strip_controls(&joined)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if text.is_empty() {
            continue;
        }
        let start = e.start_ms.unwrap_or(0.0) / 1000.0;
        let end = start + e.dur_ms.unwrap_or(0.0) / 1000.0;
        let (start, end) = (start as f32, end as f32);
        // A time too big to be one couldn't be saved and read back.
        if !start.is_finite() || !end.is_finite() {
            continue;
        }
        let look = Some((runs, e.place, e.style, e.pen));
        let same_look = look == last_look;
        last_look = look;
        if let Some(last) = out.last_mut().filter(|l| l.text == text)
            && drawn_again(last, start, same_look, e.window.is_some())
        {
            last.end = last.end.max(end);
            continue;
        }
        out.push(Timed {
            start,
            end,
            text,
            ..Timed::default()
        });
    }
    Ok(out)
}

/// Read WebVTT or SRT: cues, each a line with its times ("00:01:02.500 -->
/// 00:01:04.000", with a comma in SRT, and the hours left off in WebVTT when
/// there are none), then its text, and a blank line after. Anything else
/// (WebVTT's header, notes and styles, SRT's numbers) is passed over. They
/// come from the internet, so a cue that can't be read is left out rather
/// than trusted, and nothing in one can stop the rest being read.
pub fn cues(raw: &str) -> Result<Vec<Timed>> {
    let mut out = Read::default();
    for (start, end, lines) in in_order(raw)? {
        out.add((start, end, plain(lines.iter().map(String::as_str))));
    }
    Ok(out.said)
}

/// Lines of a cue as they're said, but for any with nothing in them.
fn plain<'a>(lines: impl Iterator<Item = &'a str>) -> Vec<String> {
    lines.map(cue_text).filter(|l| !l.is_empty()).collect()
}

/// The cues in WebVTT or SRT, in the order they're shown: when each starts
/// and ends, and its lines as they're written.
fn in_order(raw: &str) -> Result<Vec<(f32, f32, Vec<String>)>> {
    let raw = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let raw = raw.replace("\r\n", "\n").replace('\r', "\n");
    let mut all = Vec::new();
    let mut read_any = false;
    // The cue being read: when it starts and ends, and the lines it shows.
    // None between cues, and after times that can't be read, until the next.
    let mut cue: Option<(f32, f32, Vec<String>)> = None;
    for line in raw.lines() {
        // A cue starts at its times, whatever came before them. In a cue, an
        // arrow that isn't times is part of what it says ("Follow this -->
        // exit"), as ffmpeg reads it.
        if line.contains("-->") && (cue.is_none() || times(line).is_some()) {
            all.extend(cue.take());
            cue = times(line).map(|(start, end)| (start, end, Vec::new()));
            read_any |= cue.is_some();
        } else if line.trim().is_empty() {
            all.extend(cue.take());
        } else if let Some((_, _, shown)) = &mut cue {
            shown.push(line.to_string());
        }
    }
    all.extend(cue.take());
    if !read_any && !raw.trim().is_empty() && !raw.trim_start().starts_with("WEBVTT") {
        anyhow::bail!("captions weren't in the expected format");
    }
    // In the order they're shown, as a player puts them: Facebook's
    // automatic transcripts come out of order. Cues that start together keep
    // the file's order.
    all.sort_by(|a, b| a.0.total_cmp(&b.0));
    Ok(all)
}

/// Read a podcast's published WebVTT or SRT, as `cues` does, but keeping who
/// speaks: a name the file gives in a tag ("<v Sam>") goes in front of the
/// first words of each turn. So does one written on every caption. Names
/// written only where the speaker changes are left as they are. Nobody is ever
/// named who isn't in the file.
pub fn published(raw: &str) -> Result<Vec<Timed>> {
    let mut out = Read::default();
    // Who says each of `out.said`.
    let mut by: Vec<Option<String>> = Vec::new();
    let mut last = None;
    for (start, end, lines) in in_order(raw)? {
        for (who, lines) in by_voice(&lines) {
            // Another person's words aren't these drawn again.
            if who != last {
                out.last_lines.clear();
                last.clone_from(&who);
            }
            let new = out.add((start, end, plain(lines.into_iter())));
            // Two people's lines in one caption, by the names in the words.
            if who.is_none() && new > 1 {
                let parts = at_names(&out.last_lines[out.last_lines.len() - new..]);
                if parts.len() > 1 {
                    out.said.pop();
                    out.said.extend(parts.into_iter().map(|text| Timed {
                        start,
                        end,
                        text,
                        ..Timed::default()
                    }));
                }
            }
            // Unless it was only drawn again.
            by.resize(out.said.len(), who);
        }
    }
    let mut said = out.said;
    if by.iter().all(Option::is_none) {
        let labels = labels(&said);
        if !on_every_caption(&said, &labels) {
            mark_labels(&mut said, &labels);
            return Ok(said);
        }
        // The same as a tag, then: it's said once a turn, not each time. Even
        // someone heard only once.
        for (it, who) in said.iter_mut().zip(&mut by) {
            if let Some(name) = label(&it.text) {
                *who = Some(name.to_string());
                it.text = it.text[name.len() + 1..].trim_start().to_string();
            }
        }
    }
    let voices: HashSet<&String> = by.iter().flatten().collect();
    if voices.len() == 1 && voices.iter().any(|who| is_nobody(who)) {
        return Ok(said);
    }
    let mut last = None;
    for (it, who) in said.iter_mut().zip(&by) {
        let Some(who) = who else {
            // Nobody knows who, so whoever's next is named again.
            last = None;
            continue;
        };
        if last == Some(who) {
            continue;
        }
        last = Some(who);
        it.turn = true;
        // Some say it in the words too.
        if label(&it.text) != Some(who) {
            it.text = format!("{who}: {}", it.text);
        }
    }
    Ok(said)
}

/// A cue's lines, in runs that each have one voice: "<v Sam>Hi.</v>". A voice
/// goes on to the next line, until it ends or another starts.
fn by_voice(lines: &[String]) -> Vec<(Option<String>, Vec<&str>)> {
    let mut runs: Vec<(Option<String>, Vec<&str>)> = Vec::new();
    let mut who: Option<String> = None;
    for line in lines {
        let mut rest = line.as_str();
        loop {
            // Up to the next voice's start, or this one's end.
            let next = rest
                .match_indices('<')
                .find_map(|(at, _)| Some((at, voice(&rest[at..])?)));
            let piece = next.as_ref().map_or(rest, |(at, _)| &rest[..*at]);
            if !piece.trim().is_empty() {
                match runs.last_mut() {
                    Some((last, pieces)) if *last == who => pieces.push(piece),
                    _ => runs.push((who.clone(), vec![piece])),
                }
            }
            let Some((at, (name, length))) = next else {
                break;
            };
            who = name;
            rest = &rest[at + length..];
        }
    }
    runs
}

/// The most a voice's tag can hold, in bytes.
const LONGEST_NAME: usize = 400;

/// The voice a tag starts ("<v Sam>", "<v.loud Sam>"), or None in one that
/// ends it ("</v>"), and how long the tag is.
fn voice(tag: &str) -> Option<(Option<String>, usize)> {
    if tag.starts_with("</v>") {
        return Some((None, 4));
    }
    let inside = tag.strip_prefix("<v")?;
    // Not looked for all along a line of tags that never close.
    let end = inside[..inside.floor_char_boundary(LONGEST_NAME)].find('>')?;
    let inside = &inside[..end];
    if !inside.starts_with([' ', '\t', '.']) {
        return None;
    }
    let name = inside.split_once([' ', '\t']).map_or("", |(_, name)| name);
    let name = cue_text(name);
    Some(((!name.is_empty()).then_some(name), inside.len() + 3))
}

/// Whether a speaker's name says nothing by itself: "Speaker 1",
/// "SPEAKER_00", "unknown".
fn is_nobody(who: &str) -> bool {
    let plain = who.trim_end_matches(|c: char| c.is_ascii_digit() || " _-".contains(c));
    ["speaker", "spk", "unknown"]
        .iter()
        .any(|word| plain.eq_ignore_ascii_case(word))
}

/// A name at the start of what's said: "JACK: Hello". Up to forty letters
/// from a capital, with no full stop.
fn label(said: &str) -> Option<&str> {
    let (name, after) = said.split_once(':')?;
    let fits = name.chars().count() <= 40
        && name.starts_with(char::is_uppercase)
        && !name.contains('.')
        && (after.is_empty() || after.starts_with(' '));
    fits.then_some(name)
}

/// The names captions give in their words. One has to come up three times to be
/// taken for a name: "Remember: ..." isn't.
fn labels(said: &[Timed]) -> HashSet<String> {
    let mut times: HashMap<&str, usize> = HashMap::new();
    for name in said.iter().filter_map(|it| label(&it.text)) {
        *times.entry(name).or_default() += 1;
    }
    let often = times.into_iter().filter(|(_, times)| *times >= 3);
    often.map(|(name, _)| name.to_string()).collect()
}

/// The new lines of a caption, taken apart where one starts with a name.
fn at_names(lines: &[String]) -> Vec<String> {
    let mut parts: Vec<String> = Vec::new();
    for line in lines {
        match parts.last_mut() {
            Some(part) if label(line).is_none() => {
                part.push(' ');
                part.push_str(line);
            }
            _ => parts.push(line.clone()),
        }
    }
    parts
}

/// Whether most captions have one, and most of those come again while the same
/// person is still speaking, not just where the speaker changes.
fn on_every_caption(said: &[Timed], labels: &HashSet<String>) -> bool {
    let named: Vec<&str> = said
        .iter()
        .filter_map(|it| label(&it.text))
        .filter(|name| labels.contains(*name))
        .collect();
    let again = named.windows(2).filter(|two| two[0] == two[1]).count();
    again * 2 > named.len() && named.len() * 2 > said.len()
}

/// Mark where the speaker changes, by the names in the words, which stay as
/// they're written.
fn mark_labels(said: &mut [Timed], labels: &HashSet<String>) {
    let mut last: Option<&String> = None;
    for it in said {
        let name = label(&it.text).and_then(|name| labels.get(name));
        if name.is_some() && name != last {
            last = name;
            it.turn = true;
        }
    }
}

/// The most lines of a cue that can still be showing from the last one, in
/// captions that roll up. More would only be looked through for nothing.
const ROLLED_UP: usize = 3;

/// What's been said so far, in WebVTT or SRT.
#[derive(Default)]
struct Read {
    said: Vec<Timed>,
    /// The lines the last cue showed, for captions that roll up.
    last_lines: Vec<String>,
}

impl Read {
    /// The next cue: when it starts and ends, and the lines it shows. Returns
    /// how many of them, at the end, are new.
    fn add(&mut self, (start, end, shown): (f32, f32, Vec<String>)) -> usize {
        if shown.is_empty() {
            return 0;
        }
        // Drawn again, over the top of the last: the same lines, whatever of
        // them was new then.
        if let Some(last) = self.said.last_mut()
            && shown == self.last_lines
            && start < last.end
        {
            last.end = last.end.max(end);
            return 0;
        }
        // Captions that roll up: the line or two still showing from the last
        // cue, and under them the new one. Only what's new is said.
        let close = self
            .said
            .last()
            .is_some_and(|last| start <= last.end + 0.05);
        let again = if close && shown.len() > 1 {
            (1..shown.len().min(ROLLED_UP + 1))
                .rev()
                .find(|&n| self.last_lines.ends_with(&shown[..n]))
                .unwrap_or(0)
        } else {
            0
        };
        let text = shown[again..].join(" ");
        self.last_lines = shown;
        self.said.push(Timed {
            start,
            end,
            text,
            ..Timed::default()
        });
        self.last_lines.len() - again
    }
}

/// The times on a cue's first line: when it starts and ends, in seconds.
/// None if they can't be read, or aren't times that could be.
fn times(line: &str) -> Option<(f32, f32)> {
    let (from, to) = line.split_once("-->")?;
    let start = timestamp(from.trim())?;
    // Settings for where it goes on the screen can follow.
    let end = timestamp(to.split_whitespace().next()?)?;
    Some((start, end.max(start)))
}

/// "01:02:03.456", "01:02:03,456" or "02:03.456", in seconds.
fn timestamp(s: &str) -> Option<f32> {
    let (whole, fraction) = s.split_once(['.', ',']).unwrap_or((s, "0"));
    let digits = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
    if !digits(fraction) || fraction.len() > 3 {
        return None;
    }
    let parts: Vec<&str> = whole.split(':').collect();
    if parts.len() < 2 || parts.len() > 3 || !parts.iter().all(|p| digits(p)) {
        return None;
    }
    let number = |p: &str| p.parse::<f64>().ok();
    let (hours, minutes, seconds) = match parts.as_slice() {
        [h, m, s] => (number(h)?, number(m)?, number(s)?),
        [m, s] => (0.0, number(m)?, number(s)?),
        _ => return None,
    };
    if minutes >= 60.0 || seconds >= 60.0 {
        return None;
    }
    let millis = number(fraction)? / 10f64.powi(fraction.len() as i32);
    let at = (hours * 3600.0 + minutes * 60.0 + seconds + millis) as f32;
    at.is_finite().then_some(at)
}

/// A line of a cue as it's said: without the tags that style it or say who
/// speaks ("<i>", "<v Sam>", "<00:00:01.200>", "{\an8}"), with what's
/// written as "&amp;" and the like put back, and without control codes.
fn cue_text(line: &str) -> String {
    let mut plain = String::with_capacity(line.len());
    // Where the rest of the line starts.
    let mut at = 0;
    // Where the next ">", "}" and "<" are, once looked for, used again for
    // each "<" or "{\\" before them: the line is looked through once, however
    // many there are (CodeRabbit's review).
    let (mut angle, mut brace) = (Closer::default(), Closer::default());
    let mut opener = Closer::default();
    while let Some(found) = line[at..].find(['<', '{']) {
        let start = at + found;
        plain.push_str(&line[at..start]);
        let from = &line[start..];
        let end = if from.starts_with("{\\") {
            brace.after(line, start, '}')
        } else if from.starts_with('<') {
            // A "<" said in an SRT file isn't a tag running on to the ">"
            // of the next one: "x<y and <i>stop</i>". Looked at before
            // `is_tag`, which reads on to the ">", so the line is still read
            // once however many "<" it has.
            angle
                .after(line, start, '>')
                .filter(|&end| opener.after(line, start, '<').is_none_or(|next| next > end))
                .filter(|&end| is_tag(&line[start + 1..end]))
        } else {
            None
        };
        match end {
            Some(end) => at = end + 1,
            // Not a tag: "I <3 you", "2 < 3".
            None => {
                plain.push_str(&from[..1]);
                at = start + 1;
            }
        }
    }
    let rest = &line[at..];
    plain.push_str(rest);
    let plain = unescaped(&plain);
    crate::text::strip_controls(&plain)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Where the next of one closing mark is in a line, kept from one look to
/// the next.
#[derive(Default)]
enum Closer {
    /// Not looked for yet, or passed.
    #[default]
    Unknown,
    At(usize),
    /// None from where it was last looked for, so none after either.
    Gone,
}

impl Closer {
    /// The first `mark` in `line` after the "<" or "{" at `start`.
    fn after(&mut self, line: &str, start: usize, mark: char) -> Option<usize> {
        match *self {
            Closer::At(at) if at > start => return Some(at),
            Closer::Gone => return None,
            _ => {}
        }
        let found = line[start + 1..].find(mark).map(|at| start + 1 + at);
        *self = found.map_or(Closer::Gone, Closer::At);
        found
    }
}

/// The tags that style a line or say who speaks, in WebVTT and as SRT files
/// write them.
const TAGS: [&str; 16] = [
    "b", "i", "u", "s", "c", "v", "lang", "ruby", "rt", "font", "span", "br", "em", "strong",
    "sub", "sup",
];

/// Whether what's between "<" and ">" is a tag: "i", "/I", "v Sam",
/// "c.yellow", "font color=…", "br/", or a time ("00:00:01.200"). Anything
/// else is what's said: "if x<y and y>z".
fn is_tag(inside: &str) -> bool {
    let name = inside.strip_prefix('/').unwrap_or(inside);
    let name = name
        .split(|c: char| c.is_ascii_whitespace() || c == '.' || c == '/')
        .next()
        .unwrap_or_default();
    TAGS.iter().any(|tag| tag.eq_ignore_ascii_case(name))
        || (!inside.is_empty()
            && inside
                .bytes()
                .all(|b| b.is_ascii_digit() || b == b':' || b == b'.'))
}

/// What's written as "&amp;", "&lt;", "&#39;" and so on, put back. One that
/// isn't known is left as it is.
fn unescaped(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        // Only as far as the longest name could go, not the rest of the line.
        let end = after.bytes().take(11).position(|b| b == b';');
        let named = end.and_then(|end| {
            let name = &after[..end];
            let c = match name {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                "nbsp" => ' ',
                "lrm" | "rlm" => '\u{200b}',
                _ => {
                    let number = name.strip_prefix('#')?;
                    let code = match number.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => number.parse().ok()?,
                    };
                    char::from_u32(code)?
                }
            };
            Some((c, end))
        });
        match named {
            Some((c, end)) => {
                if c != '\u{200b}' {
                    out.push(c);
                }
                rest = &after[end + 1..];
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Whether the same text as `last` from `start` is only drawn again, not said
/// again: over the top of it (for an outline, say), or straight after it and
/// looking different, as when it's coloured in a word at a time. A new line in
/// a window (`rolls`) is neither. A sound that goes on ("[Music]", "♪ ♪") is
/// only worth noting once. Round brackets can have words in them that are said,
/// or sung, again, and "[ __ ]" is a word YouTube leaves out.
fn drawn_again(last: &Timed, start: f32, same_look: bool, rolls: bool) -> bool {
    let text = last.text.as_str();
    let words = text.contains(|c: char| c.is_alphanumeric() || c == '_');
    let sound = (text.starts_with('[') && is_note(text)) || !words;
    let over = start <= (last.start + last.end) / 2.0;
    let straight_after = start - last.end < 0.05;
    sound || (!rolls && (over || (straight_after && !same_look)))
}

/// YouTube's automatic transcripts have full stops and capitals on newer
/// videos but are one long lowercase stream on older ones. Count it as
/// punctuated if there's at least one sentence ending per 100 words.
/// Full-width endings (as in Chinese and Japanese) count too.
pub fn is_punctuated(items: &[Timed]) -> bool {
    let words: usize = items
        .iter()
        .map(|i| i.text.split_whitespace().count())
        .sum();
    let ends: usize = items
        .iter()
        .map(|i| {
            i.text
                .chars()
                .filter(|c| matches!(c, '.' | '?' | '!' | '。' | '？' | '！'))
                .count()
        })
        .sum();
    words >= 20 && ends * 100 >= words
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(text: &str) -> Timed {
        Timed {
            start: 0.0,
            end: 1.0,
            text: text.into(),
            ..Timed::default()
        }
    }

    #[test]
    fn tells_punctuated_transcripts_from_lowercase_streams() {
        let lines = [
            "so in college I was a government major which means I had to",
            "write a lot of papers now when a normal student writes a paper",
            "they might spread the work out a little like this so you know",
        ];
        let plain: Vec<Timed> = lines.iter().map(|l| t(l)).collect();
        assert!(!is_punctuated(&plain));
        let punctuated: Vec<Timed> = lines.iter().map(|l| t(&format!("{l}."))).collect();
        assert!(is_punctuated(&punctuated));
        assert!(!is_punctuated(&[t("Too short.")]));
    }

    #[test]
    fn keeps_words_apart_and_drops_escape_codes() {
        let raw = r#"{"events":[
            {"tStartMs":0,"dDurationMs":1000,"segs":[{"utf8":"Hello\rthere \u001b[2Jfriend"}]}
        ]}"#;
        let items = parse(raw).unwrap();
        assert_eq!(items[0].text, "Hello there [2Jfriend");
    }

    fn texts(raw: &str) -> Vec<String> {
        parse(raw).unwrap().into_iter().map(|i| i.text).collect()
    }

    #[test]
    fn parses_events_and_skips_empty_ones() {
        let raw = r#"{"events":[
            {"tStartMs":0,"dDurationMs":2000,"id":1,"wpWinPosId":1},
            {"tStartMs":0,"dDurationMs":2000,"segs":[{"utf8":"Hello\nthere."}]},
            {"tStartMs":3000,"dDurationMs":1500,"segs":[{"utf8":"(Laughter)"}]},
            {"tStartMs":5000,"segs":[{"utf8":"\n"}]}
        ]}"#;
        let items = parse(raw).unwrap();
        assert_eq!(texts(raw), ["Hello there.", "(Laughter)"]);
        assert_eq!(items[1].start, 3.0);
        assert_eq!(items[1].end, 4.5);
    }

    #[test]
    fn keeps_a_line_said_twice_running() {
        let raw = r#"{"events":[
            {"tStartMs":119840,"dDurationMs":3120,"segs":[{"utf8":"♪ (Ooh, give you up) ♪"}]},
            {"tStartMs":123720,"dDurationMs":3640,"segs":[{"utf8":"♪ (Ooh, give you up) ♪"}]},
            {"tStartMs":130000,"dDurationMs":600,"id":1,"segs":[{"utf8":"Yes."}]},
            {"tStartMs":130600,"dDurationMs":600,"id":2,"segs":[{"utf8":"Yes."}]},
            {"tStartMs":131150,"dDurationMs":600,"id":3,"segs":[{"utf8":"Yes."}]},
            {"tStartMs":132000,"segs":[{"utf8":"No."}]},
            {"tStartMs":133000,"segs":[{"utf8":"No."}]},
            {"tStartMs":140000,"dDurationMs":2000,"segs":[{"utf8":"(give you up)"}]},
            {"tStartMs":142000,"dDurationMs":2000,"segs":[{"utf8":"(give you up)"}]}
        ]}"#;
        let (sung, up) = ("♪ (Ooh, give you up) ♪", "(give you up)");
        assert_eq!(
            texts(raw),
            [sung, sung, "Yes.", "Yes.", "Yes.", "No.", "No.", up, up]
        );
    }

    #[test]
    fn a_line_drawn_twice_is_said_once() {
        // One on top of the other, then one faded in, a word at a time.
        let raw = r#"{"events":[
            {"tStartMs":0,"dDurationMs":2000,"segs":[{"utf8":"Hello there."}]},
            {"tStartMs":0,"dDurationMs":2000,"segs":[{"utf8":"Hello there."}]},
            {"tStartMs":500,"dDurationMs":2000,"segs":[{"utf8":"Hello there."}]},
            {"tStartMs":5000,"dDurationMs":300,"segs":[{"utf8":"And now","pPenId":1}]},
            {"tStartMs":5300,"dDurationMs":400,"segs":[{"utf8":"And","pPenId":2},{"utf8":" now","pPenId":1}]},
            {"tStartMs":5700,"dDurationMs":900,"segs":[{"utf8":"And now","pPenId":2}]},
            {"tStartMs":6600,"dDurationMs":200,"wpWinPosId":4,"segs":[{"utf8":"And now","pPenId":2}]},
            {"tStartMs":9000,"segs":[{"utf8":"No duration"}]},
            {"tStartMs":9000,"segs":[{"utf8":"No duration"}]}
        ]}"#;
        assert_eq!(texts(raw), ["Hello there.", "And now", "No duration"]);
        let items = parse(raw).unwrap();
        assert_eq!((items[0].start, items[0].end), (0.0, 2.5));
        assert_eq!((items[1].start, items[1].end), (5.0, 6.8));
    }

    /// In these a line stays up while the next one is said, and the time each
    /// word is said comes with it.
    #[test]
    fn keeps_a_line_said_twice_in_an_automatic_transcript() {
        let raw = r#"{"events":[
            {"tStartMs":0,"dDurationMs":60000,"id":1,"wpWinPosId":1,"wsWinStyleId":1},
            {"tStartMs":0,"dDurationMs":4000,"wWinId":1,"segs":[{"utf8":"Thank","acAsrConf":0},{"utf8":" you.","tOffsetMs":320,"acAsrConf":0}]},
            {"tStartMs":1990,"dDurationMs":2010,"wWinId":1,"aAppend":1,"segs":[{"utf8":"\n"}]},
            {"tStartMs":2000,"dDurationMs":4000,"wWinId":1,"segs":[{"utf8":"Thank","acAsrConf":0},{"utf8":" you.","tOffsetMs":480,"acAsrConf":0}]},
            {"tStartMs":4990,"dDurationMs":1010,"wWinId":1,"aAppend":1,"segs":[{"utf8":"\n"}]},
            {"tStartMs":6000,"dDurationMs":4000,"wWinId":1,"segs":[{"utf8":"Thank you.","pPenId":1}]},
            {"tStartMs":7000,"dDurationMs":9000,"wWinId":1,"segs":[{"utf8":"[Music]","acAsrConf":0}]},
            {"tStartMs":9000,"dDurationMs":9000,"wWinId":1,"segs":[{"utf8":"[Music]","acAsrConf":0}]}
        ]}"#;
        let thanks = "Thank you.";
        assert_eq!(texts(raw), [thanks, thanks, thanks, "[Music]"]);
    }

    #[test]
    fn when_a_word_is_said_is_not_how_it_looks() {
        let raw = r#"{"events":[
            {"tStartMs":0,"dDurationMs":600,"segs":[{"utf8":"Thank"},{"utf8":" you.","tOffsetMs":200}]},
            {"tStartMs":600,"dDurationMs":600,"segs":[{"utf8":"Thank"},{"utf8":" you.","tOffsetMs":300}]},
            {"tStartMs":1200,"dDurationMs":600,"segs":[{"utf8":"Thank you."}]}
        ]}"#;
        assert_eq!(texts(raw), ["Thank you."; 3]);
    }

    #[test]
    fn a_change_of_look_straight_after_is_the_same_line() {
        let was = r#""segs":[{"utf8":"Thank you.","pPenId":1}]"#;
        for (is, said) in [
            (was.to_string(), 2),
            (was.replace("1}", "2}"), 1),
            (
                r#""segs":[{"utf8":"Thank","pPenId":2},{"utf8":" you.","pPenId":1}]"#.into(),
                1,
            ),
            (format!(r#""pPenId":1,{was}"#), 1),
            (format!(r#""wsWinStyleId":1,{was}"#), 1),
            (format!(r#""wpWinPosId":1,{was}"#), 1),
        ] {
            let raw = format!(
                r#"{{"events":[{{"tStartMs":0,"dDurationMs":600,{was}}},{{"tStartMs":600,"dDurationMs":600,{is}}}]}}"#
            );
            assert_eq!(texts(&raw).len(), said, "{is}");
        }
    }

    #[test]
    fn a_time_too_big_to_be_one_is_left_out() {
        let raw = r#"{"events":[
            {"tStartMs":0,"dDurationMs":900,"segs":[{"utf8":"Hello"}]},
            {"tStartMs":1e42,"dDurationMs":900,"segs":[{"utf8":"never"}]},
            {"tStartMs":2000,"dDurationMs":1e42,"segs":[{"utf8":"nor this"}]},
            {"tStartMs":4000,"dDurationMs":900,"segs":[{"utf8":"there."}]}
        ]}"#;
        assert_eq!(texts(raw), ["Hello", "there."]);
    }

    #[test]
    fn a_word_left_out_is_not_a_sound() {
        let raw = r#"{"events":[
            {"tStartMs":0,"dDurationMs":900,"segs":[{"utf8":"[ __ ]"}]},
            {"tStartMs":4000,"dDurationMs":900,"segs":[{"utf8":"[ __ ]"}]}
        ]}"#;
        assert_eq!(texts(raw), ["[ __ ]", "[ __ ]"]);
    }

    #[test]
    fn a_sound_that_goes_on_is_noted_once() {
        let raw = r#"{"events":[
            {"tStartMs":0,"dDurationMs":9000,"segs":[{"utf8":"[Music]"}]},
            {"tStartMs":10000,"dDurationMs":9000,"segs":[{"utf8":"[Music]"}]},
            {"tStartMs":20000,"dDurationMs":9000,"segs":[{"utf8":"♪ ♪"}]},
            {"tStartMs":30000,"dDurationMs":9000,"segs":[{"utf8":"♪ ♪"}]},
            {"tStartMs":40000,"dDurationMs":900,"segs":[{"utf8":"Hello"}]},
            {"tStartMs":41000,"dDurationMs":900,"segs":[{"utf8":"[Music]"}]}
        ]}"#;
        assert_eq!(texts(raw), ["[Music]", "♪ ♪", "Hello", "[Music]"]);
    }

    fn said(raw: &str) -> Vec<String> {
        cues(raw).unwrap().into_iter().map(|i| i.text).collect()
    }

    #[test]
    fn reads_webvtt() {
        let raw = "WEBVTT\nKind: captions\nLanguage: en\n\nNOTE made by hand\n\nSTYLE\n::cue { color: lime }\n\n1\n00:00:01.000 --> 00:00:03.500 align:start position:10%\n<v Sam>Hello <i>there</i>.</v>\n\n00:04.250 --> 00:06.000\nTwo lines\nin one cue.\n";
        let items = cues(raw).unwrap();
        assert_eq!(said(raw), ["Hello there.", "Two lines in one cue."]);
        assert_eq!((items[0].start, items[0].end), (1.0, 3.5));
        assert_eq!((items[1].start, items[1].end), (4.25, 6.0));
    }

    #[test]
    fn reads_srt() {
        let raw = "\u{feff}1\r\n00:00:01,000 --> 00:00:02,500\r\n<font color=\"#fff\">Hello</font> &amp; welcome\r\n\r\n2\r\n01:02:03,040 --> 01:02:05,000\r\n{\\an8}An hour in.\r\n";
        let items = cues(raw).unwrap();
        assert_eq!(said(raw), ["Hello & welcome", "An hour in."]);
        assert_eq!(items[1].start, 3723.04);
        assert_eq!(items[1].end, 3725.0);
    }

    #[test]
    fn times_past_a_hundred_hours_and_missing_hours_are_read() {
        assert_eq!(timestamp("100:00:00.000"), Some(360_000.0));
        assert_eq!(timestamp("01:30.5"), Some(90.5));
        assert_eq!(timestamp("00:00:01,25"), Some(1.25));
        for not in [
            "",
            "1.000",
            "00:60.000",
            "00:00:61.000",
            "aa:00.000",
            "00:00.1234",
            "1:2:3:4.000",
            "-1:00.000",
        ] {
            assert_eq!(timestamp(not), None, "{not}");
        }
    }

    /// From the internet, so a cue that can't be read is left out, and none
    /// can stop the rest being read.
    #[test]
    fn cues_that_cannot_be_read_are_left_out() {
        let raw = "WEBVTT\n\n00:00:01.000 --> nonsense\nLeft out.\n\n00:00:02.000 -->\nLeft out too.\n\n00:00:09.000 --> 00:00:03.000\nEnds before it starts.\n\n00:00:10.000 --> 00:00:11.000\n\n00:00:12.000 --> 00:00:13.000\n<unclosed tag\n\n00:00:14.000 --> 00:00:15.000\nKept. &bogus; &#xZZ; &#1114112; & \u{1b}[2Jstill\n";
        let items = cues(raw).unwrap();
        assert_eq!(
            said(raw),
            [
                "Ends before it starts.",
                "<unclosed tag",
                "Kept. &bogus; &#xZZ; &#1114112; & [2Jstill"
            ]
        );
        assert_eq!((items[0].start, items[0].end), (9.0, 9.0));
    }

    /// The independent review: a blank line with a space in it ran two cues
    /// together, times and all, and a "<" that starts no tag lost the rest
    /// of its line.
    #[test]
    fn a_cue_starts_at_its_times_and_a_lone_angle_bracket_is_kept() {
        let raw = "1\n00:00:01,000 --> 00:00:02,000\nHello\n \n2\n00:00:03,000 --> 00:00:04,000\nWorld\n\t\n3\n00:00:05,000 --> 00:00:06,000\nI <3 you, and 2 < 3 is <i>true</i>\n00:00:07,000 --> 00:00:08,000\nNo blank line before.\n";
        assert_eq!(
            said(raw),
            [
                "Hello",
                "World",
                "I <3 you, and 2 < 3 is true",
                "No blank line before."
            ]
        );
    }

    /// CodeRabbit's review of #40: an SRT file can have a "<" in what's said,
    /// and it was taken to start a tag running to the next ">", losing the
    /// words between, or to the ">" of a real tag further on.
    #[test]
    fn a_less_than_sign_in_what_is_said_loses_no_words() {
        let raw = "1\n00:00:01,000 --> 00:00:02,000\nUse x<y and <i>stop</i> there\n\n2\n00:00:03,000 --> 00:00:04,000\nif x<y and y>z then\n\n3\n00:00:05,000 --> 00:00:06,000\nwhen a<b or <b>c</b>\n\n4\n00:00:07,000 --> 00:00:08,000\nthe <i and <i>j</i> case\n";
        assert_eq!(
            said(raw),
            [
                "Use x<y and stop there",
                "if x<y and y>z then",
                "when a<b or c",
                "the <i and j case"
            ]
        );
    }

    /// Facebook's automatic transcripts come with their cues out of order
    /// (seen on a public Reel, 18 December 2026), and were said in that order.
    #[test]
    fn cues_out_of_order_are_said_in_the_order_they_are_shown() {
        let raw = "1\n00:00:20,260 --> 00:00:23,300\nsuccess look like in this\nposition and how is it measured?\n\n2\n00:00:14,180 --> 00:00:17,140\nreally getting a clear account\n\n3\n00:00:00,000 --> 00:00:04,180\nSo here's three questions that\nmake you seem more engaged and\n\n4\n00:00:17,140 --> 00:00:20,260\nwould be if you receive the\nrole.\n\n5\n00:00:04,180 --> 00:00:06,740\nmore interested\n";
        let items = cues(raw).unwrap();
        assert_eq!(
            said(raw),
            [
                "So here's three questions that make you seem more engaged and",
                "more interested",
                "really getting a clear account",
                "would be if you receive the role.",
                "success look like in this position and how is it measured?"
            ]
        );
        assert_eq!(
            items.iter().map(|i| i.start).collect::<Vec<_>>(),
            [0.0, 4.18, 14.18, 17.14, 20.26]
        );
        // Cues that start together keep the file's order (the fresh review).
        let raw = "1\n00:00:05,000 --> 00:00:06,000\nZ\n\n2\n00:00:01,000 --> 00:00:02,000\nA\n\n3\n00:00:01,000 --> 00:00:02,000\nB\n\n4\n00:00:01,000 --> 00:00:02,000\nC\n";
        assert_eq!(said(raw), ["A", "B", "C", "Z"]);
    }

    /// What styles a line, as SRT files and WebVTT write it, is still left out.
    #[test]
    fn what_styles_a_line_is_left_out() {
        let raw = "1\n00:00:01,000 --> 00:00:02,000\n<I>Shouting</I> in <FONT COLOR=\"red\">red</FONT>,<br/>then <u>under</u> <s>struck</s> <span style=\"x\">spanned</span>\n\n2\n00:00:02,000 --> 00:00:03,000\nH<sub>2</sub>O and x<sup>2</sup>, <em>this</em> and <strong>that</strong>\n";
        assert_eq!(
            said(raw),
            [
                "Shouting in red,then under struck spanned",
                "H2O and x2, this and that"
            ]
        );
        let raw = "WEBVTT\n\n00:00.000 --> 00:01.000\n<c.yellow.bg_blue>Hi</c> <v.loud Sam>there</v> <lang en-GB>mate</lang>, <ruby>漢<rt>kan</rt></ruby>\n\n00:01.000 --> 00:02.000\n<00:00:01.200><c> one</c><00:00:01.500><c> two</c>\n";
        assert_eq!(said(raw), ["Hi there mate, 漢kan", "one two"]);
    }

    /// Rolled-up lines are looked for only among the last few, so a cue with
    /// a great many lines doesn't take long.
    #[test]
    fn a_cue_with_a_great_many_lines_does_not_take_long() {
        let lines: String = (0..20_000).map(|i| format!("line {i}\n")).collect();
        let raw =
            format!("WEBVTT\n\n00:00.000 --> 00:01.000\n{lines}\n00:01.000 --> 00:02.000\n{lines}");
        let started = std::time::Instant::now();
        assert_eq!(cues(&raw).unwrap().len(), 2);
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    /// CodeRabbit's review: an arrow in what a cue says isn't its times, and
    /// it ended the cue there, losing the rest of what it said.
    #[test]
    fn an_arrow_in_what_a_cue_says_is_kept() {
        let raw = "1\n00:00:01,000 --> 00:00:03,000\nFollow this --> exit\nand then left.\n\n2\n00:00:04,000 --> 00:00:05,000\nNext.\n";
        assert_eq!(said(raw), ["Follow this --> exit and then left.", "Next."]);
    }

    /// CodeRabbit's review: a line from the internet with a great many "<",
    /// "{\\" or "&" and nothing to close them looked through the rest of
    /// the line for each.
    #[test]
    fn a_line_of_unclosed_marks_does_not_take_long() {
        // And with one at the very end, which each would look for (CodeRabbit
        // again, after the first fix).
        for (mark, close) in [("<", ""), ("{\\", ""), ("&", ""), ("<", ">"), ("&", ";")] {
            let line = mark.repeat(1_000_000 / mark.len()) + close;
            let raw = format!("WEBVTT\n\n00:00.000 --> 00:01.000\n{line}\n");
            let started = std::time::Instant::now();
            let items = cues(&raw).unwrap();
            assert!(
                started.elapsed() < std::time::Duration::from_secs(5),
                "{mark:?} {close:?}"
            );
            assert_eq!(items.len(), 1, "{mark:?} {close:?}");
        }
    }

    #[test]
    fn a_file_that_is_neither_says_so() {
        assert!(cues("{\"events\":[]}").is_err());
        assert_eq!(said(""), [""; 0]);
        assert_eq!(said("WEBVTT\n"), [""; 0]);
    }

    #[test]
    fn a_cue_drawn_again_over_the_last_is_said_once() {
        let raw = "WEBVTT\n\n00:01.000 --> 00:03.000\nHello.\n\n00:02.000 --> 00:04.000\nHello.\n\n00:05.000 --> 00:06.000\nNo.\n\n00:06.000 --> 00:07.000\nNo.\n";
        let items = cues(raw).unwrap();
        assert_eq!(said(raw), ["Hello.", "No.", "No."]);
        assert_eq!(items[0].end, 4.0);
    }

    /// The line still showing from the last cue isn't said twice.
    #[test]
    fn captions_that_roll_up_are_said_once() {
        let raw = "WEBVTT\n\n00:00.000 --> 00:02.000\nthe first line\n\n00:02.000 --> 00:04.000\nthe first line\nthe second line\n\n00:04.000 --> 00:06.000\nthe second line\nthe third line\n\n00:09.000 --> 00:10.000\nthe third line\nlater, so both\n";
        assert_eq!(
            said(raw),
            [
                "the first line",
                "the second line",
                "the third line",
                "the third line later, so both"
            ]
        );
    }

    /// Codex's review: a cue that rolled up, drawn again over itself, was
    /// said whole a second time.
    #[test]
    fn a_rolled_up_cue_drawn_again_is_said_once() {
        let raw = "WEBVTT\n\n00:00.000 --> 00:02.000\nFirst\n\n00:01.000 --> 00:03.000\nFirst\nSecond\n\n00:02.000 --> 00:04.000\nFirst\nSecond\n";
        let items = cues(raw).unwrap();
        assert_eq!(said(raw), ["First", "Second"]);
        assert_eq!(items[1].end, 4.0);
    }

    /// The paragraphs a podcast's transcript makes: each caption's words, one
    /// a second.
    fn spoken(captions: &[&str]) -> Vec<String> {
        let mut raw = String::from("WEBVTT\n");
        for (i, said) in captions.iter().enumerate() {
            let at = |s: usize| format!("{:02}:{:02}:{:02}.000", s / 3600, s / 60 % 60, s % 60);
            raw += &format!("\n{} --> {}\n{said}\n", at(i), at(i + 1));
        }
        paragraphs(&raw)
    }

    fn paragraphs(raw: &str) -> Vec<String> {
        crate::text::paragraphs(&published(raw).unwrap())
            .into_iter()
            .map(|(_, words)| words)
            .collect()
    }

    #[test]
    fn each_speaker_is_named_when_they_start() {
        assert_eq!(
            spoken(&[
                "<v Ann>Hi.",
                "<v Ann>There.</v>",
                "<v Bob>Hello.</v>",
                "<v.loud Ann Smith>And &amp; again.",
                "<v Ann Smith><i>Bye.</i>",
            ]),
            [
                "Ann: Hi. There.",
                "Bob: Hello.",
                "Ann Smith: And & again. Bye."
            ]
        );
        // A voice goes on to the caption's next line.
        assert_eq!(
            spoken(&["<v Ann>Hi\nthere.", "<v Bob>Oh."]),
            ["Ann: Hi there.", "Bob: Oh."]
        );
        // Nobody's named twice.
        assert_eq!(
            spoken(&["<v Ann>Ann: Hi.", "<v Bob>Oh."]),
            ["Ann: Hi.", "Bob: Oh."]
        );
    }

    #[test]
    fn two_speakers_in_one_caption_are_kept_apart() {
        let both = "<v Ann>Hi.</v> <v Bob>Hello.</v>";
        assert_eq!(spoken(&[both]), ["Ann: Hi.", "Bob: Hello."]);
        assert_eq!(
            spoken(&["<v Ann>Hi.\n<v Bob>Hello.", "<v Bob>Yes."]),
            ["Ann: Hi.", "Bob: Hello. Yes."]
        );
    }

    #[test]
    fn a_label_that_tells_nobody_apart_is_left_out() {
        for label in ["Speaker 1", "SPEAKER_00", "speaker", "Unknown", "spk_1"] {
            let one = format!("<v {label}>Hi.");
            let two = format!("<v {label}>There.");
            assert_eq!(spoken(&[&one, &two]), ["Hi. There."], "{label}");
        }
        assert_eq!(
            spoken(&["<v Ann>Hi.", "<v Ann>There."]),
            ["Ann: Hi. There."]
        );
    }

    #[test]
    fn two_numbered_speakers_are_kept() {
        assert_eq!(
            spoken(&["<v Speaker 1>Hi.", "<v Speaker 2>Hello."]),
            ["Speaker 1: Hi.", "Speaker 2: Hello."]
        );
    }

    /// Published in the words themselves, they stay exactly as they are.
    #[test]
    fn names_in_the_words_start_paragraphs_and_are_not_touched() {
        assert_eq!(
            spoken(&[
                "JACK: One.",
                "Two.",
                "GUEST: Three.",
                "JACK: Four.",
                "JACK: Five.",
                "GUEST: Six.",
                "GUEST: Seven.",
            ]),
            [
                "JACK: One. Two.",
                "GUEST: Three.",
                "JACK: Four. JACK: Five.",
                "GUEST: Six. GUEST: Seven."
            ]
        );
        // Seen only twice, it may not be a name.
        assert_eq!(
            spoken(&["So.", "Remember: one.", "Then.", "Remember: two."]),
            ["So. Remember: one. Then. Remember: two."]
        );
        // Nor is a time, or a sentence with a colon in it.
        for not in ["12: x", "at: x", "This one. Yes: x", "Ratio 3:1 x"] {
            assert_eq!(label(not), None, "{not}");
        }
        assert_eq!(label("Jim O'Brien: x"), Some("Jim O'Brien"));
    }

    /// Where names are on every caption, someone heard once or twice is a
    /// speaker too, and whoever speaks after them is named again.
    #[test]
    fn nobody_is_given_another_persons_words() {
        assert_eq!(
            spoken(&[
                "Ann: One.",
                "Ann: Two.",
                "Ann: Three.",
                "Bob: No.",
                "Ann: Yes."
            ]),
            ["Ann: One. Two. Three.", "Bob: No.", "Ann: Yes."]
        );
        let nobody = [
            "Speaker 1: One.",
            "Speaker 1: Two.",
            "Speaker 1: Three.",
            "Speaker 2: No.",
            "Speaker 1: Yes.",
        ];
        assert_eq!(
            spoken(&nobody),
            [
                "Speaker 1: One. Two. Three.",
                "Speaker 2: No.",
                "Speaker 1: Yes."
            ]
        );
        // Two in one caption.
        assert_eq!(
            spoken(&[
                "ANN: One.",
                "ANN: Two.",
                "ANN: Three.",
                "ANN: Four.\nBOB: No.",
                "ANN: Yes."
            ]),
            ["ANN: One. Two. Three. Four.", "BOB: No.", "ANN: Yes."]
        );
        // One nobody's named on, so the next is named again.
        assert_eq!(
            spoken(&[
                "Ann: One.",
                "Ann: Two.",
                "Ann: Three.",
                "What?",
                "Ann: Yes."
            ]),
            ["Ann: One. Two. Three. What?", "Ann: Yes."]
        );
    }

    /// "Question:" three times in a long talk isn't a name on every caption.
    #[test]
    fn a_word_that_only_looks_like_a_name_stays_where_it_is() {
        let mut lines: Vec<String> = (0..30).map(|i| format!("words {i}")).collect();
        for i in [3, 12, 21] {
            lines[i] = format!("Question: when? {i}");
        }
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        let all = spoken(&lines).join(" ");
        assert_eq!(all.matches("Question: when?").count(), 3, "{all}");
        // Only the questions of an interview are marked.
        let interview = [
            "Q: One?",
            "First.",
            "Q: Two?",
            "Second.",
            "Q: Three?",
            "Third.",
        ];
        let all = spoken(&interview).join(" ");
        assert_eq!(all, "Q: One? First. Q: Two? Second. Q: Three? Third.");
    }

    /// Two people can say the same. Only the same person's words can have been
    /// drawn again, or rolled up.
    #[test]
    fn the_same_words_from_someone_else_are_kept() {
        let said = |cues: &str| paragraphs(&format!("WEBVTT\n\n{cues}"));
        assert_eq!(
            said("00:01.000 --> 00:03.000\n<v Ann>Yes.</v>\n<v Bob>Yes.</v>\n"),
            ["Ann: Yes.", "Bob: Yes."]
        );
        assert_eq!(
            said("00:01.000 --> 00:03.000\n<v Ann>Yes.\n\n00:02.000 --> 00:04.000\n<v Bob>Yes.\n"),
            ["Ann: Yes.", "Bob: Yes."]
        );
        assert_eq!(
            said(
                "00:01.000 --> 00:03.000\n<v Ann>Sure.\n\n00:03.000 --> 00:04.000\n<v Bob>Sure.\nOkay.\n"
            ),
            ["Ann: Sure.", "Bob: Sure. Okay."]
        );
        // The same person's are still said once.
        assert_eq!(
            said("00:01.000 --> 00:03.000\n<v Ann>Yes.\n\n00:02.000 --> 00:04.000\n<v Ann>Yes.\n"),
            ["Yes."].map(|w| format!("Ann: {w}"))
        );
    }

    /// Over half the podcasts that write names in the words put one on every
    /// caption (27 December 2026), which nobody could read.
    #[test]
    fn a_name_on_every_caption_is_said_once_a_turn() {
        assert_eq!(
            spoken(&[
                "Speaker 1: And we look at",
                "Speaker 1: the lamp.",
                "Speaker 1: Every night.",
                "Speaker 2: Oh.",
                "Speaker 2: Remember: every night.",
                "Speaker 2: Yes.",
                "Speaker 1: Good.",
            ]),
            [
                "Speaker 1: And we look at the lamp. Every night.",
                "Speaker 2: Oh. Remember: every night. Yes.",
                "Speaker 1: Good."
            ]
        );
        // With nobody to tell from them, as with tags.
        let alone = ["Speaker 1: One.", "Speaker 1: Two.", "Speaker 1: Three."];
        assert_eq!(spoken(&alone), ["One. Two. Three."]);
    }

    /// Some publishers' captions are a word at a time.
    #[test]
    fn captions_of_one_word_each_make_ordinary_paragraphs() {
        let words: Vec<String> = (0..300)
            .map(|i| match i % 10 {
                9 => "<v Ann>harbour.".to_string(),
                _ => "<v Ann>lamp".to_string(),
            })
            .collect();
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        let made = spoken(&words);
        assert!(made.len() > 1, "{made:#?}");
        assert!(made.iter().all(|p| p.len() > 100), "{made:#?}");
        assert_eq!(made.concat().matches("Ann:").count(), 1);
        assert_eq!(made.join(" ").split(' ').count(), 301);
    }

    /// The limit is in bytes, and can fall in the middle of a letter.
    #[test]
    fn a_voices_name_can_be_long_but_not_too_long() {
        for letter in ["a", "é", "灯", "🎙"] {
            for extra in 0..4 {
                let spare = LONGEST_NAME - 2 - extra;
                let name = "b".repeat(extra) + &letter.repeat(spare / letter.len());
                let fits = format!("<v {name}>Hello.");
                let (who, length) = voice(&fits).unwrap();
                assert_eq!(who.as_deref(), Some(name.as_str()));
                assert_eq!(&fits[length..], "Hello.");
                let long = format!("<v {name}{}>Hello.", letter.repeat(4));
                assert_eq!(voice(&long), None, "{letter} {extra}");
            }
        }
    }

    #[test]
    fn a_line_of_unclosed_voices_does_not_take_long() {
        let start = std::time::Instant::now();
        for line in ["<v ".repeat(300_000), "<v a>".repeat(200_000)] {
            let raw = format!("WEBVTT\n\n00:00.000 --> 00:02.000\n{line}\n");
            published(&raw).unwrap();
        }
        assert!(start.elapsed() < std::time::Duration::from_secs(5));
    }

    /// The same parser, so nothing else about them is different.
    #[test]
    fn a_podcasts_captions_are_read_as_other_sites_are() {
        for raw in [
            "1\n00:00:00,000 --> 00:00:02,000\nHello.\n\n2\n00:00:02,000 --> 00:00:04,000\n<i>It works.</i>\n",
            "WEBVTT\n\nNOTE x\n\n00:00.000 --> 00:02.000 align:start\nOne\ntwo\n\n00:02.000 --> 00:04.000\ntwo\nthree\n",
            "WEBVTT\n\n00:03.000 --> 00:04.000\nLast.\n\n00:01.000 --> 00:02.000\nFirst.\n",
        ] {
            let plain = cues(raw).unwrap();
            let ours = published(raw).unwrap();
            let all = |items: &[Timed]| {
                let one = |i: &Timed| (i.start, i.end, i.text.clone(), i.turn);
                items.iter().map(one).collect::<Vec<_>>()
            };
            assert_eq!(all(&plain), all(&ours), "{raw}");
            assert!(plain.iter().all(|i| !i.turn));
        }
        assert!(published("not captions").is_err());
    }

    #[test]
    fn a_file_is_read_by_what_its_name_says_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let vtt = dir.path().join("captions.en.vtt");
        std::fs::write(&vtt, "WEBVTT\n\n00:01.000 --> 00:02.000\nFrom WebVTT.\n").unwrap();
        let srt = dir.path().join("captions.eng-US.srt");
        std::fs::write(&srt, "1\n00:00:01,000 --> 00:00:02,000\nFrom SRT.\n").unwrap();
        let json3 = dir.path().join("captions.en.json3");
        std::fs::write(
            &json3,
            r#"{"events":[{"tStartMs":0,"dDurationMs":900,"segs":[{"utf8":"From json3."}]}]}"#,
        )
        .unwrap();
        for (path, words) in [
            (vtt, "From WebVTT."),
            (srt, "From SRT."),
            (json3, "From json3."),
        ] {
            assert_eq!(load(&path).unwrap()[0].text, words);
        }
    }
}
