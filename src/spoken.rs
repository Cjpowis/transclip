//! Every word of something that was listened to, with when it's said and by
//! whom: what's kept in the database of all that a service answers with, and
//! what subtitles are made from.

use serde_json::{Value, json};

use crate::text::{Block, Timed};

/// A word, or a sound such as "(laughter)".
#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub text: String,
    /// In seconds.
    pub start: f32,
    pub end: f32,
    /// Who says it, by their place in `Spoken::people`.
    pub who: Option<usize>,
    pub sound: bool,
}

/// All of them, in order. Empty, if it isn't known when each was said.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Spoken {
    pub words: Vec<Word>,
    /// "Speaker 1", or a name that was worked out. None, if they weren't told
    /// apart.
    pub people: Vec<String>,
    /// If it's of several files in one: which words are the first of the second
    /// file and of those after it.
    pub joins: Vec<usize>,
}

/// Times are kept in hundredths of a second, which take less room than parts of
/// one do, and are finer than any of them are known to.
const PARTS: f32 = 100.0;

impl Spoken {
    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    /// From sentences that say when each of their words is. One that doesn't is
    /// kept as it is, all of it between its two times.
    pub fn of(items: &[Timed]) -> Spoken {
        let mut words = Vec::new();
        for item in items {
            let each: Vec<&str> = item.text.split_whitespace().collect();
            let word = |text: &str, (start, end): (f32, f32)| Word {
                text: text.to_string(),
                start,
                end,
                who: None,
                sound: false,
            };
            match each.len() == item.words.len() {
                true => words.extend(each.iter().zip(&item.words).map(|(w, at)| word(w, *at))),
                false => words.push(word(&item.text, (item.start, item.end))),
            }
        }
        Spoken {
            words,
            ..Spoken::default()
        }
    }

    /// Those of several files in one, each from so many seconds in. None, if
    /// it isn't known for all of them.
    pub fn together(all: &[(f64, &Spoken)]) -> Option<Spoken> {
        let mut whole = Spoken::default();
        for (from, said) in all {
            if said.is_empty() {
                return None;
            }
            // Two files' "Speaker 1" aren't the same person, as far as it's
            // known, so each file's people are its own; a name is a name.
            let places: Vec<usize> = said
                .people
                .iter()
                .map(|name| {
                    let numbered = name.starts_with("Speaker ");
                    let known = whole.people.iter().position(|p| p == name && !numbered);
                    known.unwrap_or_else(|| {
                        whole.people.push(name.clone());
                        whole.people.len() - 1
                    })
                })
                .collect();
            let from = *from as f32;
            let joined = (!whole.is_empty()).then_some(whole.words.len());
            whole.joins.extend(joined);
            // One that's of several itself.
            let before = whole.words.len();
            whole.joins.extend(said.joins.iter().map(|at| before + at));
            whole.words.extend(said.words.iter().map(|w| Word {
                start: w.start + from,
                end: w.end + from,
                who: w.who.and_then(|who| places.get(who).copied()),
                ..w.clone()
            }));
        }
        (!whole.is_empty()).then_some(whole)
    }

    /// As it's kept: `{"people":["Speaker 1"],"words":[["Hello",50,70,0]]}`. Each
    /// has who says it if that's known, and a 1 after that if it's a sound.
    pub fn written(&self) -> String {
        let at = |s: f32| (s.max(0.0) * PARTS).round() as i64;
        let words: Vec<Value> = self
            .words
            .iter()
            .map(|w| {
                let who = w.who.map_or(-1, |who| who as i64);
                let (start, end) = (at(w.start), at(w.end));
                match (w.sound, who) {
                    (true, who) => json!([w.text, start, end, who, 1]),
                    (false, -1) => json!([w.text, start, end]),
                    (false, who) => json!([w.text, start, end, who]),
                }
            })
            .collect();
        let mut all = json!({ "people": self.people, "words": words });
        if !self.joins.is_empty() {
            all["joins"] = json!(self.joins);
        }
        all.to_string()
    }

    /// Read back. Empty, if it can't be made sense of.
    pub fn read(written: &str) -> Spoken {
        let all: Value = serde_json::from_str(written).unwrap_or(Value::Null);
        let list = |name: &str| all[name].as_array().cloned().unwrap_or_default();
        let clean = |v: &Value| v.as_str().map(crate::text::strip_controls);
        let people: Vec<String> = list("people").iter().filter_map(clean).collect();
        let word = |w: &Value| {
            let at = |n: usize| w[n].as_i64().map(|parts| parts as f32 / PARTS);
            Some(Word {
                text: clean(&w[0])?,
                start: at(1)?,
                end: at(2)?,
                who: w[3]
                    .as_u64()
                    .map(|n| n as usize)
                    .filter(|n| *n < people.len()),
                sound: w[4].as_i64() == Some(1),
            })
        };
        let words: Option<Vec<Word>> = list("words").iter().map(word).collect();
        let joins = list("joins");
        let joins = joins.iter().filter_map(Value::as_u64);
        Spoken {
            words: words.unwrap_or_default(),
            people,
            joins: joins.map(|at| at as usize).collect(),
        }
    }

    /// When each word of these paragraphs is said, for those that are here:
    /// not who's speaking, which is put in front of some of them.
    pub fn starts(&self, blocks: &[Block]) -> Vec<Vec<Option<f32>>> {
        let mut said = self.words.iter().peekable();
        // A run of words that has one time can only say when the first is. How
        // many of it are still to come.
        let mut run = 0;
        let mut of = |text: &str| {
            text.split_whitespace()
                .map(|word| {
                    if run > 0 {
                        run -= 1;
                        return None;
                    }
                    let first = |w: &&Word| w.text.split_whitespace().next() == Some(word);
                    let w = said.next_if(first)?;
                    run = w.text.split_whitespace().count() - 1;
                    Some(w.start)
                })
                .collect::<Vec<_>>()
        };
        blocks
            .iter()
            .map(|b| match b {
                Block::Heading(_) => Vec::new(),
                Block::Para { text, .. } => of(text),
            })
            .collect()
    }

    /// As subtitles, in the form that every player and editor reads (.srt).
    pub fn subtitles(&self) -> Option<String> {
        let mut out = String::new();
        for (n, lines) in (1..).zip(self.cues()) {
            let (first, last) = (lines.first()?, lines.last()?);
            let mut text = lines.iter().map(|w| w.text.trim()).collect::<Vec<_>>();
            // Who it is, as they start to speak.
            let name = lines[0].who.filter(|_| self.people.len() > 1);
            let name = name.filter(|who| self.starts_turn(first, *who));
            let name = name.map(|who| format!("{}:", self.people[who]));
            if let Some(name) = &name {
                text.insert(0, name);
            }
            let text = textwrap::fill(&text.join(" "), ACROSS);
            out.push_str(&format!(
                "{n}\n{} --> {}\n{text}\n\n",
                stamp(first.start),
                stamp(last.end.max(first.start + SHORTEST))
            ));
        }
        (!out.is_empty()).then_some(out)
    }

    /// Whether someone else spoke before this word.
    fn starts_turn(&self, word: &Word, who: usize) -> bool {
        let at = self.words.iter().position(|w| std::ptr::eq(w, word));
        let before = at.and_then(|at| at.checked_sub(1));
        before.is_none_or(|b| self.words[b].who != Some(who))
    }

    /// The words of each subtitle: no more than two lines or a few seconds, and
    /// a new one for a new sentence, a pause, someone else or another file.
    fn cues(&self) -> Vec<Vec<&Word>> {
        let mut all: Vec<Vec<&Word>> = Vec::new();
        // Another file has begun since the last word.
        let mut another = false;
        for (at, word) in self.words.iter().enumerate() {
            another |= self.joins.contains(&at);
            if word.text.trim().is_empty() {
                continue;
            }
            let fits = !std::mem::take(&mut another)
                && all.last().is_some_and(|cue| {
                    let (first, last) = (cue[0], cue[cue.len() - 1]);
                    let long: usize = cue.iter().map(|w| w.text.chars().count() + 1).sum();
                    let over = crate::text::ends_sentence(&last.text) && long > ACROSS / 2;
                    last.who == word.who
                        && word.start - last.end < PAUSE
                        && word.end - first.start <= LONGEST
                        && long + word.text.chars().count() <= ACROSS * 2 - 4
                        && !over
                });
            match all.last_mut().filter(|_| fits) {
                Some(cue) => cue.push(word),
                None => all.push(vec![word]),
            }
        }
        all
    }
}

/// Letters in a line of a subtitle, and seconds that one's there for: as is
/// usual for reading them.
const ACROSS: usize = 42;
const LONGEST: f32 = 6.0;
const SHORTEST: f32 = 0.7;
/// A gap in the talking that ends one.
const PAUSE: f32 = 1.0;

/// "01:02:03,450".
fn stamp(secs: f32) -> String {
    let ms = (f64::from(secs.max(0.0)) * 1000.0).round() as u64;
    let (h, m, s) = (ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60);
    format!("{h:02}:{m:02}:{s:02},{:03}", ms % 1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(text: &str, start: f32, who: Option<usize>) -> Word {
        Word {
            text: text.into(),
            start,
            end: start + 0.3,
            who,
            sound: false,
        }
    }

    fn two_people() -> Spoken {
        let mut said = Spoken {
            words: vec![
                word("Is", 0.5, Some(0)),
                word("it", 0.9, Some(0)),
                word("on?", 1.2, Some(0)),
                word("Running.", 2.0, Some(1)),
                word("(laughter)", 9.0, Some(1)),
            ],
            people: vec!["Speaker 1".into(), "Elinor".into()],
            joins: Vec::new(),
        };
        said.words[4].sound = true;
        said
    }

    #[test]
    fn it_is_read_back_as_it_was_written() {
        let said = two_people();
        let written = said.written();
        assert!(written.contains(r#"["Is",50,80,0]"#), "{written}");
        assert!(
            written.contains(r#"["(laughter)",900,930,1,1]"#),
            "{written}"
        );
        assert_eq!(Spoken::read(&written), said);
        let mut alone = Spoken::of(&[Timed {
            start: 1.0,
            end: 2.0,
            text: "Hello there.".into(),
            turn: false,
            words: vec![(1.0, 1.4), (1.5, 2.0)],
        }]);
        assert_eq!(Spoken::read(&alone.written()), alone);
        assert_eq!(alone.words.len(), 2);
        // Nothing is made up of what isn't there, or isn't right.
        alone.words.clear();
        assert!(Spoken::read(&alone.written()).is_empty());
        for odd in [
            "",
            "nonsense",
            "[]",
            r#"{"words":[["a"]]}"#,
            r#"{"words":[[1,2,3]]}"#,
        ] {
            assert!(Spoken::read(odd).is_empty(), "{odd}");
        }
        // Someone who isn't there isn't said to have spoken.
        let odd = Spoken::read(r#"{"people":[],"words":[["a",1,2,7]]}"#);
        assert_eq!(odd.words[0].who, None);
    }

    /// An hour of talking takes about a quarter of a megabyte.
    #[test]
    fn an_hour_of_it_is_small() {
        let words = (0..9000).map(|n| word("something", n as f32 * 0.4, Some(n % 3)));
        let said = Spoken {
            words: words.collect(),
            people: vec!["Speaker 1".into(), "Speaker 2".into(), "Elinor".into()],
            joins: Vec::new(),
        };
        let size = said.written().len();
        assert!(size < 300_000, "{size}");
    }

    #[test]
    fn subtitles_say_who_as_they_start_and_break_where_talking_does() {
        let srt = two_people().subtitles().unwrap();
        let want = "1\n00:00:00,500 --> 00:00:01,500\nSpeaker 1: Is it on?\n\n\
                    2\n00:00:02,000 --> 00:00:02,700\nElinor: Running.\n\n\
                    3\n00:00:09,000 --> 00:00:09,700\n(laughter)\n\n";
        assert_eq!(srt, want);
        assert_eq!(Spoken::default().subtitles(), None);
        // A long sentence is several, none too long to read.
        let long = (0..60).map(|n| word("words", n as f32 * 0.31, None));
        let said = Spoken {
            words: long.collect(),
            ..Spoken::default()
        };
        let cues = said.cues();
        assert_eq!(cues.iter().map(Vec::len).sum::<usize>(), 60);
        for cue in &cues {
            assert!(cue[cue.len() - 1].end - cue[0].start <= LONGEST);
        }
        for line in said.subtitles().unwrap().lines() {
            assert!(line.len() <= ACROSS, "{line}");
        }
        assert_eq!(stamp(3723.45), "01:02:03,450");
    }

    #[test]
    fn several_files_run_on_and_only_names_are_the_same_person() {
        let (a, b) = (two_people(), two_people());
        let whole = Spoken::together(&[(0.0, &a), (60.0, &b)]).unwrap();
        assert_eq!(whole.people, ["Speaker 1", "Elinor", "Speaker 1"]);
        assert_eq!(whole.words[5].start, 60.5);
        assert_eq!(whole.words[5].who, Some(2));
        assert_eq!(whole.words[8].who, Some(1));
        // One that isn't known would leave a hole.
        assert_eq!(
            Spoken::together(&[(0.0, &a), (60.0, &Spoken::default())]),
            None
        );
    }

    #[test]
    fn each_word_of_a_paragraph_has_its_time_but_not_who_is_speaking() {
        let para = |text: &str| Block::Para {
            start: 0.0,
            text: text.into(),
        };
        let blocks = [
            Block::Heading("Beach day".into()),
            para("Speaker 1: Is it on?"),
            para("Elinor: Running. (laughter)"),
        ];
        let starts = two_people().starts(&blocks);
        assert_eq!(starts[0], []);
        assert_eq!(starts[1], [None, None, Some(0.5), Some(0.9), Some(1.2)]);
        assert_eq!(starts[2], [None, Some(2.0), Some(9.0)]);
        // One with only a time for all of it doesn't lose those after it.
        let said = Spoken {
            words: vec![
                word("Is", 0.5, None),
                word("it on now?", 1.0, None),
                word("Running.", 4.0, None),
            ],
            ..Spoken::default()
        };
        assert_eq!(
            said.starts(&[para("Is it on"), para("now? Running.")]),
            [vec![Some(0.5), Some(1.0), None], vec![None, Some(4.0)]]
        );
    }

    /// The last of one file and the first of the next were said at different
    /// times, however close they are once they're joined.
    #[test]
    fn a_subtitle_never_runs_from_one_file_into_the_next() {
        let one = |text: &str| Spoken {
            words: vec![word(text, 0.2, None)],
            ..Spoken::default()
        };
        let both = Spoken::together(&[(0.0, &one("castle")), (0.8, &one("A"))]).unwrap();
        for both in [Spoken::read(&both.written()), both] {
            let subtitles = both.subtitles().unwrap();
            assert!(!subtitles.contains("castle A"), "{subtitles}");
            assert!(subtitles.contains("castle") && subtitles.contains("\n2\n"));
        }
        // One that isn't joined says nothing about it.
        assert!(!one("castle").written().contains("joins"));
    }
}
