//! Turning timed snippets into readable paragraphs, plus small formatters.

use serde::{Deserialize, Serialize};

/// A piece of text with its position in the video, in seconds.
#[derive(Clone, Debug, Default)]
pub struct Timed {
    pub start: f32,
    pub end: f32,
    pub text: String,
    /// Someone else starts speaking here, where that's known.
    pub turn: bool,
    /// When each of its words starts and ends, where that's known.
    pub words: Vec<(f32, f32)>,
}

/// About how fast people talk.
const WORDS_A_SECOND: f32 = 2.5;

/// The words of several files in one, in their order: each file's name is a
/// heading, and the times run on from one to the next. `length` is how long
/// each is, in seconds, if that's known.
pub fn together(files: &[(String, Option<f64>, Vec<Block>)]) -> Vec<Block> {
    let mut all = Vec::new();
    for ((name, _, blocks), from) in files.iter().zip(starts(files)) {
        all.push(Block::Heading(name.clone()));
        all.extend(blocks.iter().map(|block| match block {
            Block::Heading(words) => Block::Heading(words.clone()),
            Block::Para { start, text } => Block::Para {
                start: (from + f64::from(*start)) as f32,
                text: text.clone(),
            },
        }));
    }
    all
}

/// How many seconds in each of them starts, one after another.
pub fn starts(files: &[(String, Option<f64>, Vec<Block>)]) -> Vec<f64> {
    let mut from = 0.0_f64;
    let mut all = Vec::new();
    for (_, length, blocks) in files {
        all.push(from);
        // When the last thing's said, and about when that's over.
        let (mut last, mut over) = (0.0_f32, 0.0_f32);
        for block in blocks {
            if let Block::Para { start, text } = block {
                let said = text.split_whitespace().count() as f32 / WORDS_A_SECOND;
                (last, over) = (last.max(*start), over.max(*start + said));
            }
        }
        // With no length, the next can't start before the last thing said.
        from += length.unwrap_or(f64::from(over)).max(f64::from(last));
    }
    all
}

/// Drop control characters (terminal escape codes and the like) from text
/// that came from the internet, so it can't drive the terminal when printed.
/// Newlines and tabs stay; other control characters that separate words
/// (carriage returns, form feeds) become spaces.
pub fn strip_controls(s: &str) -> String {
    s.chars()
        .filter_map(|c| match c {
            '\n' | '\t' => Some(c),
            c if c.is_control() && c.is_whitespace() => Some(' '),
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect()
}

/// Leave out the terminal's colour codes ("\x1b[32m").
pub fn strip_colours(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find("\x1b[") {
        out.push_str(&rest[..at]);
        let code = &rest[at + 2..];
        // It ends at its first letter.
        let end = code.find(|c: char| c.is_ascii_alphabetic());
        rest = end.map_or("", |end| &code[end + 1..]);
    }
    out + rest
}

/// Whether `s` ends where a sentence does, closing quotes and brackets aside.
pub fn ends_sentence(s: &str) -> bool {
    without_closing(s).ends_with(['.', '?', '!', '…', '。', '？', '！'])
}

/// `s` without the closing quotes and brackets it ends with.
fn without_closing(s: &str) -> &str {
    s.trim_end_matches(|c: char| c.is_whitespace() || "\"'”’)]»」』".contains(c))
}

/// A chapter of the video: where it starts, in seconds, and its title.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Chapter {
    pub start: f32,
    pub title: String,
}

/// A piece of the finished transcript. As JSON, in the history:
/// {"heading":"Intro"} or {"para":{"start":1.8,"text":"…"}}.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Block {
    /// A chapter's title.
    Heading(String),
    /// A paragraph, and where in the video it starts, in seconds.
    Para { start: f32, text: String },
}

impl Block {
    /// Its words, without the time they start.
    pub fn words(&self) -> &str {
        match self {
            Block::Heading(words) | Block::Para { text: words, .. } => words,
        }
    }
}

/// Captions often start a moment before the chapter mark they belong to.
const LEAD: f32 = 0.5;

/// A pause this long, in seconds, breaks even in the middle of a sentence.
const LONG_PAUSE: f32 = 3.0;

/// Paragraphs, with a heading where each chapter starts, or at the nearest
/// sentence end to that (`chapter_start`). Paragraphs never run across a
/// chapter break. Chapters are only used when there are two or more, and a
/// chapter with no speech gets no heading.
pub fn blocks(items: &[Timed], chapters: &[Chapter]) -> Vec<Block> {
    let chapters: &[Chapter] = if chapters.len() >= 2 { chapters } else { &[] };
    // One that ends as it starts has nothing in it.
    let ends = chapters.iter().skip(1).map(|c| c.start);
    let chapters: Vec<&Chapter> = chapters
        .iter()
        .zip(ends.chain([f32::INFINITY]))
        .filter(|(c, end)| c.start < *end)
        .map(|(c, _)| c)
        .collect();
    let mut items = items.to_vec();
    // A caption can stay up long after it's been said.
    for n in 1..items.len() {
        let next = items[n].start;
        let it = &mut items[n - 1];
        it.end = it.end.min(next).max(it.start);
    }
    let full_stops = has_full_stops(&items);
    // Where the chapter starting at `t`, with the next one at `next`, starts
    // in `items`, once one of them is split there if need be.
    let until = |items: &mut Vec<Timed>, from: usize, t: f32, next: f32| {
        let (at, byte) = chapter_start(&items[from..], t, next, full_stops);
        let at = from + at;
        if byte == 0 {
            return at;
        }
        let (first, second) = split(&items[at], byte);
        items.splice(at..=at, [first, second]);
        at + 1
    };
    let paras = |slice: &[Timed]| {
        paragraphs(slice)
            .into_iter()
            .map(|(start, text)| Block::Para { start, text })
            .collect::<Vec<_>>()
    };

    // Anything before the first chapter (rare) comes first, untitled.
    let start = |n: usize| chapters.get(n).map_or(f32::INFINITY, |c| c.start);
    let mut i = until(&mut items, 0, start(0), start(1));
    let mut out = paras(&items[..i]);
    for (n, ch) in chapters.iter().enumerate() {
        let end = until(&mut items, i, start(n + 1), start(n + 2));
        let body = paras(&items[i..end]);
        if !body.is_empty() {
            out.push(Block::Heading(ch.title.clone()));
            out.extend(body);
        }
        i = end;
    }
    out
}

/// Whether full stops are used, about as often as sentences end. Some captions
/// (of songs, say, or in Korean or Japanese) do without, and then there's no
/// telling where a sentence ends.
fn has_full_stops(items: &[Timed]) -> bool {
    let (mut stops, mut chars) = (0, 0);
    for it in items {
        chars += it.text.chars().count();
        stops += it.text.matches('。').count();
        stops += it
            .text
            .split_whitespace()
            .map(without_closing)
            .filter(|w| w.ends_with('.') && !w.ends_with(".."))
            .count();
    }
    stops > 0 && stops * 300 >= chars
}

/// Where a chapter starts in `items`, so that its heading doesn't come in the
/// middle of a sentence: the nearest sentence end to its mark, `t`, or the
/// first item after its mark if there's none near enough, or no telling
/// (`full_stops`). It's never at the start of `items` or past the next
/// chapter's mark (`next`) unless that first item is, which would leave a
/// chapter without its words. An item, and how far into its text.
fn chapter_start(items: &[Timed], t: f32, next: f32, full_stops: bool) -> (usize, usize) {
    /// Further than this, in seconds, isn't near enough.
    const NEAR: f32 = 10.0;
    /// How much further away a place only guessed at counts as being.
    const GUESS: f32 = 1.0;

    let at = items
        .iter()
        .position(|it| it.start >= t - LEAD)
        .unwrap_or(items.len());
    // Before it all, after it all, or not a time.
    let over = items.last().is_none_or(|last| t >= last.end);
    if at == 0 || (at == items.len() && over) || !t.is_finite() || !full_stops {
        return (at, 0);
    }
    let mut best = ((at, 0), NEAR);
    // A sentence ends somewhere in the quiet `from` one time `to` another.
    let mut consider =
        |place: (usize, usize), from: f32, to: f32, more, ends: &dyn Fn() -> bool| {
            let far = (from - t).max(t - to).max(0.0) + more;
            let in_time = to < next - LEAD || (from <= t && place.0 <= at);
            if far < best.1 && in_time && ends() {
                best = (place, far);
            }
        };
    for (k, it) in items.iter().enumerate() {
        if let Some(last) = k.checked_sub(1).map(|k| &items[k]) {
            // A long pause will do too, if the mark is in it.
            let pause = it.start - last.end >= LONG_PAUSE
                && (last.end - LEAD..=it.start + LEAD).contains(&t);
            consider((k, 0), last.end, it.start, 0.0, &|| {
                pause || sentence_break(&last.text, &it.text)
            });
        }
        if it.end < t - NEAR || it.start > t + NEAR {
            continue;
        }
        let spaces = it.text.match_indices(' ').map(|(n, _)| n + 1);
        // Chinese and Japanese have none.
        let stops = it.text.match_indices(['。', '？', '！']);
        let stops = stops.map(|(n, stop)| n + stop.len()).filter(|n| {
            it.text[*n..].starts_with(|c: char| c.is_alphanumeric() || "「『“《（".contains(c))
        });
        for byte in spaces.chain(stops) {
            let time = part_way(it, byte);
            consider((k, byte), time, time, GUESS, &|| {
                sentence_break(&it.text[..byte], &it.text[byte..])
            });
        }
    }
    best.0
}

/// When the text from `byte` on is said, going by how much comes before it.
fn part_way(it: &Timed, byte: usize) -> f32 {
    let share = byte as f32 / it.text.len().max(1) as f32;
    it.start + (it.end - it.start) * share
}

/// The two parts of an item, with any space between them left out.
fn split(it: &Timed, byte: usize) -> (Timed, Timed) {
    let middle = part_way(it, byte);
    let part = |start, end, text: &str, turn| Timed {
        start,
        end,
        text: text.trim().to_string(),
        turn,
        words: Vec::new(),
    };
    (
        part(it.start, middle, &it.text[..byte], it.turn),
        part(middle, it.end, &it.text[byte..], false),
    )
}

/// Whether `s` is a note of a sound, as in captions: "(Laughter)", "[Music]".
/// YouTube's "[ __ ]", for a word it leaves out, isn't.
pub fn is_note(s: &str) -> bool {
    let inside = s
        .strip_prefix(['(', '['])
        .and_then(|s| s.strip_suffix([')', ']']));
    inside.is_some_and(|s| s.contains(char::is_alphabetic) && !s.contains([')', ']']))
}

/// Whether a sentence ends between `before` and `after`. Cautious: "U.S.",
/// "Dr.", "Well…" and a full stop before a small letter don't end one.
fn sentence_break(before: &str, after: &str) -> bool {
    const SHORT: [&str; 24] = [
        "Mr.", "Mrs.", "Ms.", "Dr.", "Prof.", "St.", "Jr.", "Sr.", "vs.", "No.", "Capt.", "Col.",
        "Gen.", "Lt.", "Sgt.", "Gov.", "Sen.", "Rep.", "Rev.", "Mt.", "Inc.", "Ltd.", "Co.",
        "Corp.",
    ];
    let (before, after) = (before.trim_end(), after.trim_start());
    if after.starts_with(char::is_lowercase) {
        return false;
    }
    if is_note(before) {
        return true;
    }
    let end = without_closing(before);
    if !ends_sentence(before) || end.ends_with('…') || end.ends_with("..") {
        return false;
    }
    let word = before.rsplit(char::is_whitespace).next().unwrap_or(before);
    let name = word.trim_start_matches(|c: char| !c.is_alphanumeric());
    let initials = name.ends_with('.')
        && (name.chars().count() <= 2 && name.starts_with(char::is_alphabetic)
            || name.trim_end_matches('.').contains('.')
            || SHORT.contains(&name));
    !initials
}

/// Join snippets into paragraphs, breaking where someone else starts to speak,
/// at pauses, and at sentence ends once a paragraph gets long. Each comes with
/// where it starts, in seconds.
pub fn paragraphs(items: &[Timed]) -> Vec<(f32, String)> {
    const PAUSE: f32 = 1.5;
    const SOFT_MAX: usize = 600;
    const HARD_MAX: usize = 1200;

    let mut paras = Vec::new();
    let mut cur = String::new();
    let mut cur_start = 0.0;
    let mut last_end: Option<f32> = None;

    for it in items {
        let t = it.text.trim();
        if t.is_empty() {
            continue;
        }
        if !cur.is_empty() {
            let gap = last_end.map_or(0.0, |e| it.start - e);
            let sentence_done = cur.ends_with(['.', '?', '!', '…', '"', ')', ']']);
            let brk = it.turn
                || gap >= LONG_PAUSE
                || (sentence_done && (gap >= PAUSE || cur.len() >= SOFT_MAX))
                || cur.len() >= HARD_MAX;
            if brk {
                paras.push((cur_start, std::mem::take(&mut cur)));
            } else {
                cur.push(' ');
            }
        }
        if cur.is_empty() {
            cur_start = it.start;
        }
        cur.push_str(t);
        last_end = Some(it.end);
    }
    if !cur.is_empty() {
        paras.push((cur_start, cur));
    }
    paras
}

/// 75.0 -> "1:15", 3725.0 -> "1:02:05"
pub fn clock(secs: f64) -> String {
    let s = secs.max(0.0).round() as u64;
    let (h, m, s) = (s / 3600, (s % 3600) / 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// "today" -> "Today"
pub fn capital(s: &str) -> String {
    let mut letters = s.chars();
    letters.next().map_or(String::new(), |c| {
        c.to_uppercase().collect::<String>() + letters.as_str()
    })
}

/// 12345 -> "12,345"
pub fn thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_of_several_run_on_with_each_name_over_them() {
        let para = |start, text: &str| Block::Para {
            start,
            text: text.into(),
        };
        let all = together(&[
            (
                "One".into(),
                Some(60.0),
                vec![para(1.5, "a"), para(30.0, "b")],
            ),
            (
                "Two".into(),
                None,
                vec![
                    Block::Heading("Intro".into()),
                    para(0.0, "c"),
                    para(12.0, "d and on for ten words that take four seconds"),
                ],
            ),
            // Shorter than what's said in it, which can't be.
            ("Three".into(), Some(2.0), vec![para(5.0, "e")]),
            ("Four".into(), Some(9.0), vec![para(1.0, "f")]),
        ]);
        let said: Vec<(&str, Option<f32>)> = all
            .iter()
            .map(|b| match b {
                Block::Heading(h) => (h.as_str(), None),
                Block::Para { start, text } => (text.as_str(), Some(*start)),
            })
            .collect();
        assert_eq!(
            said,
            [
                ("One", None),
                ("a", Some(1.5)),
                ("b", Some(30.0)),
                ("Two", None),
                ("Intro", None),
                ("c", Some(60.0)),
                ("d and on for ten words that take four seconds", Some(72.0),),
                ("Three", None),
                ("e", Some(81.0)),
                ("Four", None),
                ("f", Some(82.0)),
            ]
        );
        assert!(together(&[]).is_empty());
    }

    #[test]
    fn colours_are_left_out_and_nothing_else() {
        assert_eq!(
            strip_colours("\x1b[31m✗\x1b[0m No\n\x1b[38;2;120;140;160m  [12:40] x\x1b[0m"),
            "✗ No\n  [12:40] x"
        );
        assert_eq!(strip_colours("plain [0m text"), "plain [0m text");
        assert_eq!(strip_colours("cut short\x1b[3"), "cut short");
    }

    #[test]
    fn strips_escape_codes_but_keeps_text() {
        assert_eq!(
            strip_controls("a\x1b]52;c;aGk=\x07b\tc\nd\u{9b}2Je"),
            "a]52;c;aGk=b\tc\nd2Je"
        );
        assert_eq!(strip_controls("Café ♪ “quotes”"), "Café ♪ “quotes”");
        assert_eq!(strip_controls("Hello\rthere\x0cnow"), "Hello there now");
    }

    fn t(start: f32, end: f32, text: &str) -> Timed {
        Timed {
            start,
            end,
            text: text.to_string(),
            ..Timed::default()
        }
    }

    #[test]
    fn joins_close_snippets_and_breaks_on_pause() {
        let items = [
            t(0.0, 1.0, "Hello there."),
            t(1.0, 2.0, "How are you?"),
            t(4.0, 5.0, "New topic."),
        ];
        assert_eq!(
            paragraphs(&items),
            vec![
                (0.0, "Hello there. How are you?".to_string()),
                (4.0, "New topic.".to_string())
            ]
        );
    }

    fn chapter(start: f32, title: &str) -> Chapter {
        Chapter {
            start,
            title: title.into(),
        }
    }

    /// Headings and paragraphs as plain strings, for comparing.
    fn shape(blocks: &[Block]) -> Vec<String> {
        blocks
            .iter()
            .map(|b| match b {
                Block::Heading(h) => format!("# {h}"),
                Block::Para { start, text } => format!("{start}: {text}"),
            })
            .collect()
    }

    #[test]
    fn puts_headings_where_chapters_start_and_breaks_paragraphs_there() {
        let items = [
            t(0.0, 1.0, "Welcome"),
            t(1.0, 2.0, "to the show"),
            // Starts a moment before the 2 s mark, so it belongs to chapter 2.
            t(1.8, 3.0, "First point"),
            t(3.0, 4.0, "goes on"),
            t(10.0, 11.0, "Second point."),
        ];
        let chapters = [
            chapter(0.0, "Intro"),
            chapter(2.0, "Point one"),
            chapter(6.0, "Nothing said here"),
            chapter(9.0, "Point two"),
        ];
        assert_eq!(
            shape(&blocks(&items, &chapters)),
            vec![
                "# Intro",
                "0: Welcome to the show",
                "# Point one",
                "1.8: First point goes on",
                "# Point two",
                "10: Second point.",
            ]
        );
    }

    #[test]
    fn a_single_chapter_or_none_means_no_headings() {
        let items = [t(0.0, 1.0, "Just talk.")];
        assert_eq!(shape(&blocks(&items, &[])), vec!["0: Just talk."]);
        assert_eq!(
            shape(&blocks(&items, &[chapter(0.0, "Only one")])),
            vec!["0: Just talk."]
        );
    }

    #[test]
    fn speech_before_the_first_chapter_comes_first_untitled() {
        let items = [t(0.0, 1.0, "Cold open."), t(5.0, 6.0, "Main bit.")];
        let chapters = [chapter(4.0, "Main"), chapter(20.0, "End")];
        assert_eq!(
            shape(&blocks(&items, &chapters)),
            vec!["0: Cold open.", "# Main", "5: Main bit."]
        );
    }

    #[test]
    fn long_pause_breaks_even_mid_sentence() {
        let items = [
            t(0.0, 1.0, "no punctuation here"),
            t(5.0, 6.0, "still none"),
        ];
        assert_eq!(paragraphs(&items).len(), 2);
    }

    #[test]
    fn formats() {
        assert_eq!(clock(75.0), "1:15");
        assert_eq!(clock(3725.0), "1:02:05");
        assert_eq!(thousands(12345), "12,345");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1_000_000), "1,000,000");
    }

    fn chapters(of: &[(f32, &str)]) -> Vec<Chapter> {
        of.iter()
            .map(|(start, title)| Chapter {
                start: *start,
                title: title.to_string(),
            })
            .collect()
    }

    /// The blocks as lines: "## Title", or a paragraph.
    fn lines(items: &[Timed], of: &[(f32, &str)]) -> Vec<String> {
        blocks(items, &chapters(of))
            .into_iter()
            .map(|b| match b {
                Block::Heading(h) => format!("## {h}"),
                Block::Para { text, .. } => text,
            })
            .collect()
    }

    #[test]
    fn a_heading_waits_for_the_sentence_to_end_or_comes_before_it() {
        // As the speech model wrote it: a piece of audio ended part-way.
        let items = [
            t(0.0, 24.0, "Python is easy to learn."),
            t(
                24.5,
                29.0,
                "It's used to build server-side applications, like",
            ),
            t(29.6, 36.0, "Web apps with the Django framework."),
            t(36.5, 40.0, "Many students choose it."),
        ];
        assert_eq!(
            lines(&items, &[(0.0, "Intro"), (30.0, "Why Python")]),
            [
                "## Intro",
                "Python is easy to learn.",
                "## Why Python",
                "It's used to build server-side applications, like Web apps with the Django framework. Many students choose it.",
            ]
        );
        // Nearer its end than its start.
        assert_eq!(
            lines(&items, &[(0.0, "Intro"), (34.0, "Why Python")])[2..],
            ["## Why Python", "Many students choose it."]
        );
    }

    #[test]
    fn a_heading_can_come_inside_a_caption() {
        let items = [
            t(128.0, 131.0, "It comes down"),
            t(131.0, 134.0, "right here. Now that we know our"),
            t(134.0, 138.0, "spacecraft, let's talk about the mission."),
        ];
        assert_eq!(
            lines(&items, &[(0.0, "The Rocket"), (134.0, "The Mission")]),
            [
                "## The Rocket",
                "It comes down right here.",
                "## The Mission",
                "Now that we know our spacecraft, let's talk about the mission.",
            ]
        );
    }

    /// Chinese and Japanese have no spaces between sentences.
    #[test]
    fn a_heading_can_come_inside_a_caption_without_spaces() {
        for (one, two) in [
            ("第一句。", "第二句。"),
            ("準備はいい？", "「始めます」。"),
            ("すごい！！", "次です。"),
            // What's quoted can be in the middle of a sentence.
            ("「そうか。」と言った。", "次です。"),
        ] {
            let items = [
                t(0.0, 30.0, &format!("{one}{two}")),
                t(30.0, 60.0, "第三句。"),
            ];
            assert_eq!(
                lines(&items, &[(0.0, "A"), (15.0, "B")]),
                [
                    "## A".to_string(),
                    one.to_string(),
                    "## B".to_string(),
                    format!("{two} 第三句。"),
                ]
            );
        }
    }

    #[test]
    fn a_heading_stays_at_its_mark_with_no_sentence_end_near() {
        let items = [
            t(0.0, 4.0, "so this goes on and on"),
            t(4.0, 8.0, "with no full stops at all"),
            t(8.0, 12.0, "in the u.s. or anywhere else"),
        ];
        assert_eq!(
            lines(&items, &[(0.0, "One"), (8.0, "Two")]),
            [
                "## One",
                "so this goes on and on with no full stops at all",
                "## Two",
                "in the u.s. or anywhere else",
            ]
        );
    }

    #[test]
    fn a_heading_never_leaves_a_chapter_without_its_words() {
        // The only sentence end is past the next chapter, or at the start.
        let items = [
            t(0.0, 3.0, "One thing and"),
            t(3.0, 6.0, "another and"),
            t(6.0, 9.0, "a third. Then"),
            t(9.0, 12.0, "more."),
        ];
        let got = lines(&items, &[(0.0, "A"), (3.0, "B"), (6.0, "C")]);
        assert_eq!(
            got.iter().filter(|l| l.starts_with("##")).count(),
            3,
            "{got:?}"
        );
    }

    /// What's said just before a chapter's mark is taken as its own (`LEAD`),
    /// and may be all it has.
    #[test]
    fn a_heading_never_leaves_its_only_words_to_the_chapter_before() {
        let items = [
            t(0.0, 4.7, "That's all about the engine."),
            t(4.75, 5.0, "Gearbox."),
            t(10.0, 13.0, "And now the wheels."),
        ];
        let of = [(0.0, "Engine"), (5.0, "Gearbox"), (10.0, "Wheels")];
        assert_eq!(
            lines(&items, &of),
            [
                "## Engine",
                "That's all about the engine.",
                "## Gearbox",
                "Gearbox.",
                "## Wheels",
                "And now the wheels.",
            ]
        );
    }

    /// A chapter's mark can come a moment into its first sentence.
    #[test]
    fn a_heading_goes_to_the_nearest_sentence_even_one_begun_before_its_mark() {
        let items = [
            t(0.0, 9.8, "That's all about the engine."),
            t(10.0, 27.5, "The second part is the gearbox, and so on."),
            t(27.8, 31.0, "Let's open one up."),
        ];
        assert_eq!(
            lines(&items, &[(0.0, "The engine"), (11.0, "The gearbox")]),
            [
                "## The engine",
                "That's all about the engine.",
                "## The gearbox",
                "The second part is the gearbox, and so on. Let's open one up.",
            ]
        );
        // Even if it's the last.
        assert_eq!(
            lines(&items[..2], &[(0.0, "The engine"), (11.0, "The gearbox")])[2],
            "## The gearbox"
        );
        // Not one far off.
        let items = [
            t(
                0.0,
                30.0,
                "One. Two that goes on and on, with no end to it.",
            ),
            t(30.0, 60.0, "Three which goes on and on as well,"),
            t(60.0, 90.0, "and never seems to get anywhere at all. Four."),
        ];
        assert_eq!(
            lines(&items, &[(0.0, "A"), (45.0, "B")])[2..],
            ["## B", "and never seems to get anywhere at all. Four."]
        );
    }

    /// As songs' often do, and Korean and Japanese ones. Nothing then says
    /// where a sentence ends, and the odd question doesn't either.
    #[test]
    fn a_heading_stays_at_its_mark_in_captions_without_full_stops() {
        for says in [
            [
                "Put the water on",
                "Ready?",
                "Add the pasta and some salt",
                "Drain it after ten minutes",
                "For the sauce, chop an onion",
                "Fry it slowly",
            ],
            [
                "안녕하세요 여러분",
                "준비됐나요?",
                "첫 번째는 파스타입니다",
                "십 분 동안 삶아 주세요",
                "두 번째는 소스입니다",
                "아주 쉽습니다",
            ],
        ] {
            let items: Vec<Timed> = says
                .iter()
                .enumerate()
                .map(|(n, says)| t(n as f32 * 3.0, n as f32 * 3.0 + 3.0, says))
                .collect();
            assert_eq!(
                lines(&items, &[(0.0, "The pasta"), (12.0, "The sauce")]),
                [
                    "## The pasta".to_string(),
                    says[..4].join(" "),
                    "## The sauce".to_string(),
                    says[4..].join(" "),
                ]
            );
        }
    }

    #[test]
    fn knows_whether_full_stops_are_used() {
        for (uses, says) in [
            (true, "It is. We saw it, and it was 3.5 miles away."),
            (true, "好。是的，我知道。"),
            (true, "He said \"I know.\" So I did too"),
            (false, "Ready? Put it on! So... here we go…"),
            (false, "about 3.5 miles from example.com to here"),
            (false, ""),
        ] {
            assert_eq!(has_full_stops(&[t(0.0, 1.0, says)]), uses, "{says}");
        }
        // One or two in all that's said are no use.
        let long = format!("{}So that was that.", "and on and on it goes ".repeat(20));
        assert!(!has_full_stops(&[t(0.0, 1.0, &long)]));
    }

    /// A caption can stay up while others come and go, or until the next one
    /// is half way through, as YouTube's automatic ones do.
    #[test]
    fn a_caption_still_up_is_not_still_being_said() {
        let mut items = vec![t(0.0, 300.0, "Subtitles by Anna. Enjoy the video.")];
        items.extend((0..100).map(|n| {
            let at = 2.0 + n as f32 * 3.0;
            t(at, at + 3.0, &format!("This is line {n}."))
        }));
        let got = blocks(&items, &chapters(&[(0.0, "Intro"), (164.0, "Half way")]));
        let half = got
            .iter()
            .position(|b| matches!(b, Block::Heading(h) if h == "Half way"))
            .unwrap();
        let Block::Para { start, text } = &got[half + 1] else {
            panic!("a heading after a heading");
        };
        assert_eq!(*start, 164.0);
        assert!(text.starts_with("This is line 54."), "{text}");

        let items = [
            t(100.0, 105.0, "this is how it ends. Right. Now we"),
            t(102.4, 107.4, "move to the second part. It is"),
            t(105.0, 110.0, "about boats. Boats float."),
        ];
        assert_eq!(
            lines(&items, &[(100.0, "One"), (102.4, "Two")]),
            [
                "## One",
                "this is how it ends. Right.",
                "## Two",
                "Now we move to the second part. It is about boats. Boats float.",
            ]
        );
    }

    #[test]
    fn a_chapter_with_nothing_said_takes_no_words_from_the_one_before() {
        for come in ["So come with me", "So come with me."] {
            let items = [
                t(0.0, 4.0, "Welcome back. Today we are going to"),
                t(4.0, 11.0, &format!("look at the garden. {come}")),
                t(40.0, 44.0, "And here we are in the kitchen."),
            ];
            assert_eq!(
                lines(
                    &items,
                    &[(0.0, "Intro"), (12.0, "Drone footage"), (39.8, "Kitchen")]
                ),
                [
                    "## Intro".to_string(),
                    format!("Welcome back. Today we are going to look at the garden. {come}"),
                    "## Kitchen".to_string(),
                    "And here we are in the kitchen.".to_string(),
                ]
            );
        }
    }

    #[test]
    fn a_pause_for_thought_is_no_place_for_a_heading() {
        let items = [
            t(0.0, 6.0, "So there we were. And then I"),
            t(10.0, 13.0, "Alice, saw it."),
            t(13.0, 16.0, "It was big."),
        ];
        // Near it, but not in it.
        assert_eq!(
            lines(&items, &[(0.0, "A"), (11.5, "B")]),
            [
                "## A",
                "So there we were. And then I",
                "Alice, saw it.",
                "## B",
                "It was big.",
            ]
        );
    }

    #[test]
    fn of_two_chapters_at_once_the_last_has_the_words() {
        let items = [
            t(0.0, 9.0, "The start."),
            t(9.0, 13.0, "Still the start, a little late."),
            t(13.0, 20.0, "And the end."),
        ];
        assert_eq!(
            lines(&items, &[(0.0, "A"), (12.0, "B"), (12.0, "C")]),
            [
                "## A",
                "The start. Still the start, a little late.",
                "## C",
                "And the end.",
            ]
        );
    }

    /// How far into an item a sentence starts is only a guess, so a sentence
    /// that starts where an item does is taken over one that's as near.
    #[test]
    fn a_known_time_is_taken_over_a_guess() {
        let items = [
            t(0.0, 96.0, "So that was that."),
            t(96.0, 100.2, "It was quite a long story. Really."),
            t(101.5, 104.0, "Now for something new."),
        ];
        assert_eq!(
            lines(&items, &[(0.0, "A"), (99.4, "B")])[2..],
            ["## B", "Now for something new."]
        );
    }

    #[test]
    fn knows_where_sentences_end() {
        for (before, after) in [
            ("It works.", "Then it"),
            ("Does it?\"", "Yes"),
            ("(Laughter)", "And so"),
            ("[Music]", "안녕하세요"),
            ("in 1999.", "2000 came"),
            ("好。", "是"),
        ] {
            assert!(sentence_break(before, after), "{before} | {after}");
        }
        for (before, after) in [
            ("in the U.S.", "Senate"),
            ("with Dr.", "Who"),
            ("J.", "Smith"),
            ("like", "Web apps"),
            ("so that's it.", "and then"),
            ("a thing (like this)", "And"),
            // A note of a sound that interrupts, a word bleeped out, and a
            // line that only starts and ends in brackets.
            ("(Laughter)", "and so"),
            ("[ __ ]", "I said"),
            ("(Laughter) that's the thing (you know)", "And so"),
            ("with Capt.", "Kirk"),
            ("up Mt.", "Fuji"),
            ("made by Apple Inc.", "It"),
            ("Well…", "I think"),
            ("Well...", "I think"),
        ] {
            assert!(!sentence_break(before, after), "{before} | {after}");
        }
    }

    /// Whatever the captions and chapters, every word comes out, once and in
    /// order, and only headings are added.
    #[test]
    fn no_word_is_lost_added_or_moved() {
        let mut seed = 7u32;
        let mut random = |n: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) % n
        };
        let bits = [
            "so",
            "that",
            "that",
            "is it.",
            "Is it?",
            "U.S.",
            "No.",
            "no",
            "3.5",
            "(Laughter)",
            "really… really",
            "\"Yes.\"",
            "é",
            "—",
            "And then. But",
        ];
        for _ in 0..400 {
            let mut at = 0.0;
            let items: Vec<Timed> = (0..random(30))
                .map(|_| {
                    let text: Vec<&str> =
                        (0..random(6)).map(|_| bits[random(15) as usize]).collect();
                    let start = at;
                    at += random(40) as f32 / 10.0;
                    t(start, at, &text.join(" "))
                })
                .collect();
            let of: Vec<(f32, &str)> = (0..random(6))
                .map(|_| (random(60) as f32, "Title"))
                .collect();
            let want: Vec<&str> = items
                .iter()
                .flat_map(|i| i.text.split_whitespace())
                .collect();
            let got = lines(&items, &of);
            let got: Vec<&str> = got
                .iter()
                .filter(|l| !l.starts_with("## "))
                .flat_map(|l| l.split_whitespace())
                .collect();
            assert_eq!(got, want);
        }
    }
}
