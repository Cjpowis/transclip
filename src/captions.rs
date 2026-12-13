//! Reading caption files: YouTube's json3, and the WebVTT and SRT that other
//! sites have.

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
        out.push(Timed { start, end, text });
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
    let raw = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let raw = raw.replace("\r\n", "\n").replace('\r', "\n");
    let mut out: Vec<Timed> = Vec::new();
    // The lines the last cue showed, for captions that roll up.
    let mut last_lines: Vec<String> = Vec::new();
    let mut read_any = false;
    for block in raw.split("\n\n") {
        let mut lines = block.lines().skip_while(|l| !l.contains("-->"));
        let Some((start, end)) = lines.next().and_then(times) else {
            continue;
        };
        read_any = true;
        let shown: Vec<String> = lines.map(cue_text).filter(|l| !l.is_empty()).collect();
        if shown.is_empty() {
            continue;
        }
        // Drawn again, over the top of the last: the same lines, whatever of
        // them was new then.
        if let Some(last) = out.last_mut()
            && shown == last_lines
            && start < last.end
        {
            last.end = last.end.max(end);
            continue;
        }
        // Captions that roll up: the line or two still showing from the last
        // cue, and under them the new one. Only what's new is said.
        let close = out.last().is_some_and(|last| start <= last.end + 0.05);
        let kept = if close && shown.len() > 1 {
            let again = (1..shown.len())
                .rev()
                .find(|&n| last_lines.ends_with(&shown[..n]))
                .unwrap_or(0);
            &shown[again..]
        } else {
            &shown[..]
        };
        last_lines = shown.clone();
        out.push(Timed {
            start,
            end,
            text: kept.join(" "),
        });
    }
    if !read_any && !raw.trim().is_empty() && !raw.trim_start().starts_with("WEBVTT") {
        anyhow::bail!("captions weren't in the expected format");
    }
    Ok(out)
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
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '<' => {
                if !chars.by_ref().any(|c| c == '>') {
                    break;
                }
            }
            '{' if chars.peek() == Some(&'\\') => {
                if !chars.by_ref().any(|c| c == '}') {
                    break;
                }
            }
            c => plain.push(c),
        }
    }
    let plain = unescaped(&plain);
    crate::text::strip_controls(&plain)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// What's written as "&amp;", "&lt;", "&#39;" and so on, put back. One that
/// isn't known is left as it is.
fn unescaped(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let named = after.find(';').filter(|&end| end <= 10).and_then(|end| {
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
                "Kept. &bogus; &#xZZ; &#1114112; & [2Jstill"
            ]
        );
        assert_eq!((items[0].start, items[0].end), (9.0, 9.0));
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
