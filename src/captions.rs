//! Reading YouTube's json3 caption files.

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
    parse(&raw)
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
}
