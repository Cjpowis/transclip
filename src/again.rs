//! Pasting a video that's in the history already: what there is of it, what
//! could be done, and which of those is the sensible one.

use crate::dates::Day;
use crate::field::{Field, Look};
use crate::history::{Binned, Copy, Keeping, Place};
use crate::look::{self, ENTER};
use crate::platform::{Site, capitalised};
use crate::question::{Means, Question, bold, gap, muted, plain};
use crate::{HERE, text, transcribe};

/// What can be done about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    /// The copy to use.
    Open(i64),
    /// Another copy, which becomes the one to use.
    OpenInstead(i64),
    /// Do it again, from here and nowhere else.
    Again(Place),
    /// The same, by ElevenLabs.
    Online,
    /// Put back the one that's in the bin, and open it.
    Restore(i64),
    /// Make one as if there had never been any.
    New,
    /// The same, and wipe the old ones from the bin once it's made.
    Fresh,
}

/// What this computer can do just now.
#[derive(Clone, Copy)]
pub struct Now {
    pub model: &'static str,
    /// This Transclip's: the same model may give other words in another.
    pub version: &'static str,
    /// Whether it's here already, or has to be downloaded.
    pub has_model: bool,
    /// Whether ElevenLabs can be asked: there's a key for it.
    pub online: bool,
    /// Whether what's opened is copied.
    pub copies: bool,
    pub today: Day,
}

impl Now {
    /// `online`: whether ElevenLabs is to be offered, if there's a key for it.
    pub fn here(copies: bool, online: bool, today: Day) -> Now {
        Now {
            model: transcribe::MODEL,
            version: env!("CARGO_PKG_VERSION"),
            has_model: !transcribe::model_missing(),
            online: online && crate::scribe::has_key(),
            copies,
            today,
        }
    }
}

/// What listening on this computer would do, given the copy there is.
#[derive(Debug, PartialEq, Eq)]
enum Listening {
    /// Make a new transcript.
    New,
    /// Give the same words: the copy was made by listening, with this model,
    /// in this Transclip.
    Same,
    /// The model only understands English.
    Cannot,
    /// Not without downloading the model.
    NotYet,
}

fn listening(copy: &Copy, now: Now) -> Listening {
    let language = copy.language.as_deref().unwrap_or_default();
    let english = language.is_empty() || language == "en" || language.starts_with("en-");
    if copy.place == Place::Here
        && copy.model.as_deref() == Some(now.model)
        && copy.version.as_deref() == Some(now.version)
    {
        Listening::Same
    } else if !english {
        Listening::Cannot
    } else if !now.has_model {
        Listening::NotYet
    } else {
        Listening::New
    }
}

fn place_name(place: Place, site: &Site) -> String {
    match place {
        Place::Captions => site.own_words().into(),
        Place::Auto => site.automatic_transcript(),
        // As long as fits beside "650 MB first" on a phone.
        Place::Here => "locally with Parakeet".into(),
    }
}

/// Whether the Transclip that made a copy looked for a podcast's own
/// transcript. Those before 0.7.0 noted that there was none without looking.
fn looks_for_publishers(version: Option<&str>) -> bool {
    let mut parts = version.unwrap_or_default().split('.').map(str::parse);
    let mut next = || parts.next().and_then(|p| p.ok()).unwrap_or(0u32);
    (next(), next()) >= (0, 7)
}

/// How a copy was made.
fn made_by(copy: &Copy, site: &Site) -> String {
    match copy.place {
        Place::Here => transcribe::made_locally(copy.model.as_deref()),
        place => capitalised(&place_name(place, site)),
    }
}

/// With a small first letter, to go on from other words.
fn small(words: &str) -> String {
    let mut chars = words.chars();
    let first = chars.next().map(|c| c.to_ascii_lowercase());
    first.into_iter().chain(chars).collect()
}

/// When a copy was made, as shortly as tells it from the others: the time of
/// day today, with the day for the last week, and then the date, unless that's
/// the same for another.
fn when(copy: &Copy, copies: &[Copy], today: Day) -> String {
    let when = &copy.when;
    let day = when.day.short(today);
    match when.day.before(today) {
        0 => when.clock(),
        1..7 => format!("{day} {}", when.clock()),
        _ => {
            let alike = |c: &&Copy| c.place == copy.place && c.when.day == when.day;
            if copies.iter().filter(alike).count() > 1 {
                format!("{day} {}", when.clock())
            } else {
                day
            }
        }
    }
}

/// The question, and what each of its answers does. `copies` has the one to
/// use first, and there's at least one. `pasted` is the link, to a video on
/// `site`.
pub fn question(
    copies: &[Copy],
    pasted: &str,
    site: &Site,
    now: Now,
    back: bool,
) -> Option<(Question, Vec<Choice>)> {
    let copy = copies.first()?;
    // One made by listening here, with this model and Transclip, if there is.
    let same = copies
        .iter()
        .position(|c| listening(c, now) == Listening::Same);
    let listening = same.map_or_else(|| listening(copy, now), |_| Listening::Same);
    let several = copies.len() > 1;
    let mut answers = Vec::new();
    let mut choices = Vec::new();
    let mut add = |words: String, right: &str, choice| {
        answers.push((words, right.to_string()));
        choices.push(choice);
    };
    if several {
        for (i, c) in copies.iter().enumerate() {
            let when = when(c, copies, now.today);
            let (right, choice) = match i {
                0 => (format!("default  {when}"), Choice::Open(c.id)),
                _ => (when, Choice::OpenInstead(c.id)),
            };
            add(made_by(c, site), &right, choice);
        }
    } else {
        let open = if now.copies {
            "Open the saved one and copy it"
        } else {
            "Open the saved one"
        };
        add(open.into(), "instant", Choice::Open(copy.id));
    }
    let online =
        copy.place == Place::Here && copy.model.as_deref().and_then(crate::scribe::who).is_some();
    let looked = !site.is_podcasts() || looks_for_publishers(copy.version.as_deref());
    // Here first, as the others are tried by themselves before it.
    for &place in site.places().iter().rev() {
        let right = match (place, &listening) {
            (Place::Here, Listening::Same) if !now.has_model => "650 MB first",
            (Place::Here, Listening::NotYet) => "650 MB first",
            // A podcast is transcribed whatever language it says it's in.
            (Place::Here, Listening::Cannot) if site.is_podcasts() && !now.has_model => {
                "650 MB first"
            }
            _ if place == copy.place && !several && !online => "last time",
            (Place::Here, Listening::Cannot) => "English only",
            _ if looked && copy.had_nothing.contains(&place) => "none before",
            _ => "",
        };
        let words = format!("Again, {}", place_name(place, site));
        add(words, right, Choice::Again(place));
        if place == Place::Here && now.online {
            let right = if online && !several {
                "last time"
            } else {
                "paid"
            };
            add("Again, with ElevenLabs".into(), right, Choice::Online);
        }
    }
    let keeps_both = if several {
        "Doing it again keeps them all, the new one first."
    } else {
        "Doing it again keeps both, the new one first."
    };
    // Where each comes from. Nothing here says one is better: that hasn't
    // been shown.
    let noun = site.noun();
    let fetched = if site.is_podcasts() {
        "The publisher's transcript is fetched from the podcast.".to_string()
    } else {
        format!(
            "The video's own captions and {} are fetched from {}.",
            site.automatic_transcript(),
            site.called()
        )
    };
    let from = format!(
        "{fetched} Transcribing locally makes a new transcript from the {noun}'s sound, with NVIDIA's speech model."
    );
    let mut under = match listening {
        Listening::New => format!("{from} {keeps_both}"),
        Listening::Same => "Doing it again would give the same words.".into(),
        Listening::Cannot => {
            format!("The speech model on {HERE} only understands English. {keeps_both}")
        }
        Listening::NotYet => {
            format!("{from} The model is a download of about 650 MB first. {keeps_both}")
        }
    };
    let mut asks = if several {
        under = format!("Opening one makes it the default for this {noun}. {under}");
        vec![
            plain(format!("You already have {} of this one:", copies.len())),
            gap(),
            bold(copy.title.clone()),
        ]
    } else {
        let last_time = format!(
            "Last time: {}, {}, {} words",
            match copy.place {
                Place::Here => small(&made_by(copy, site)),
                place => place_name(place, site),
            },
            copy.when.day.written(),
            text::thousands(copy.words)
        );
        vec![
            plain("You already have this one:"),
            gap(),
            bold(copy.title.clone()),
            muted(last_time),
        ]
    };
    asks.extend([gap(), plain("What would you like?"), gap()]);
    // Opening the one to use, which is instant.
    let chosen = 0;
    let mut field = Field::new();
    field.insert(pasted);
    let question = Question {
        label: "TRANSCLIP",
        top: Vec::new(),
        field: Some(Box::new(move |width| {
            let look = Look {
                label: "",
                placeholder: "",
                key: Some(ENTER),
                glow: Default::default(),
                focus: None,
                ..Look::default()
            };
            let mut lines = field.lines(width, &look).to_vec();
            lines.push(Default::default());
            lines
        })),
        asks,
        answers,
        means: Vec::new(),
        under: vec![gap(), muted(under)],
        chosen: Some(chosen),
        back,
        drawn: std::cell::Cell::new((0, usize::MAX)),
        settle: std::time::Duration::ZERO,
    };
    Some((question, choices))
}

/// Ask what to do about a video whose transcript was deleted and is in the bin:
/// put it back, or make a new one and either leave the old one or wipe it.
pub fn in_the_bin(
    old: &Binned,
    keeping: &Keeping,
    today: Day,
    back: bool,
) -> (Question, Vec<Choice>) {
    let since = match old.when.day.before(today) {
        ..=0 => "today".to_string(),
        1 => "yesterday".into(),
        _ => old.when.day.day_and_month(),
    };
    let goes = match keeping.goes(old.when.day).map(|day| -day.before(today)) {
        None => "Leaves the old one in the bin".to_string(),
        Some(..=1) => "Leaves the old one in the bin. It goes in a day".into(),
        Some(n) => format!("Leaves the old one in the bin. It goes in {n} days"),
    };
    let means = [
        (
            "Avoids the wait for a new transcript".to_string(),
            look::waits(),
        ),
        (goes, look::BROWN),
        ("Deletes the old one from the bin".into(), look::RED),
    ];
    let question = Question {
        label: "YOU'VE HAD THIS ONE",
        top: Vec::new(),
        field: None,
        asks: vec![
            gap(),
            bold(old.title.clone()),
            muted(format!("In the bin since {since}")),
            gap(),
        ],
        answers: ["Restore it (instant)", "Make a new one", "Get a fresh one"]
            .map(|words| (words.to_string(), String::new()))
            .into(),
        means: means
            .into_iter()
            .map(|(words, colour)| Means {
                answer: look::GO,
                words,
                colour,
            })
            .collect(),
        under: vec![gap()],
        chosen: Some(0),
        back,
        drawn: std::cell::Cell::new((0, usize::MAX)),
        settle: std::time::Duration::ZERO,
    };
    let choices = vec![Choice::Restore(old.id), Choice::New, Choice::Fresh];
    (question, choices)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dates::When;
    use crate::question::tests::frame;

    #[test]
    fn one_in_the_bin_can_come_back_or_be_made_again() {
        let day = |day| Day { day, ..NOW.today };
        let old = Binned {
            id: 7,
            title: "Ten things about gravel".into(),
            words: 2104,
            when: When {
                day: day(22),
                hour: 9,
                minute: 0,
            },
            site: crate::platform::Site::Known(crate::platform::Platform::YouTube),
            own: None,
        };
        let (question, choices) = in_the_bin(&old, &Keeping::default(), NOW.today, true);
        assert_eq!(choices, [Choice::Restore(7), Choice::New, Choice::Fresh]);
        let shown = frame(&question, 59, 24).join("\n");
        for line in [
            "YOU'VE HAD THIS ONE",
            "In the bin since yesterday",
            "1  Restore it (instant)",
            "Avoids the wait for a new transcript",
            "Leaves the old one in the bin. It goes in 29 days",
            "Deletes the old one from the bin",
        ] {
            assert!(shown.contains(line), "{line}\n{shown}");
        }
        // Too short for those lines: the answers are all still there.
        let short = frame(&question, 59, 7).join("\n");
        assert!(short.contains("Get a fresh one"), "{short}");
        assert!(!short.contains("Avoids"), "{short}");
        for (w, h) in [(12, 5), (24, 40), (59, 4), (120, 60)] {
            frame(&question, w, h);
        }
    }

    const NOW: Now = Now {
        model: transcribe::MODEL,
        version: "0.3.0",
        has_model: true,
        online: false,
        copies: true,
        today: Day {
            year: 2026,
            month: 11,
            day: 23,
        },
    };

    fn copy(id: i64, place: Place, when: &str) -> Copy {
        Copy {
            id,
            title: "How bridges hold themselves up".into(),
            place,
            model: (place == Place::Here).then(|| transcribe::MODEL.into()),
            version: Some(NOW.version.into()),
            language: Some("en".into()),
            words: 2277,
            when: When::read(when).unwrap(),
            had_nothing: match place {
                Place::Auto => vec![Place::Captions],
                _ => vec![],
            },
        }
    }

    fn one(place: Place) -> Copy {
        copy(7, place, "2026-11-23 15:02")
    }

    fn ask(copies: &[Copy], now: Now) -> (Question, Vec<Choice>) {
        let youtube = Site::Known(crate::platform::Platform::YouTube);
        question(copies, "https://youtu.be/abc123XYZ_0", &youtube, now, true).unwrap()
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn one_from_youtube_is_opened_and_can_be_done_again_here() {
        let want = [
            "╭─ TRANSCLIP ─────────────────────────────────────────────╮",
            "│ ╭─────────────────────────────────────────────────────╮ │",
            "│ │ https://youtu.be/abc123XYZ_0                      ⏎ │ │",
            "│ ╰─────────────────────────────────────────────────────╯ │",
            "│                                                         │",
            "│ You already have this one:                              │",
            "│                                                         │",
            "│ How bridges hold themselves up                          │",
            "│ Last time: YouTube's automatic transcript, Mon 23rd     │",
            "│ November 2026, 2,277 words                              │",
            "│                                                         │",
            "│ What would you like?                                    │",
            "│                                                         │",
            "│   1  Open the saved one and copy it            instant  │",
            "│   2  Again, locally with Parakeet                       │",
            "│   3  Again, YouTube's automatic transcript   last time  │",
            "│   4  Again, the video's own captions       none before  │",
            "│                                                         │",
            "│ The video's own captions and YouTube's automatic        │",
            "│ transcript are fetched from YouTube. Transcribing       │",
            "│ locally makes a new transcript from the video's sound,  │",
            "│ with NVIDIA's speech model. Doing it again keeps both,  │",
            "│ the new one first.                                      │",
            "╰─ ↑↓  Choose   ⏎  Go   1-4  Pick   Esc  Back   q  Quit ──╯",
        ];
        let (question, choices) = ask(&[one(Place::Auto)], NOW);
        assert_eq!(frame(&question, 59, 40), want);
        // Opening, which is instant.
        assert_eq!(question.chosen, Some(0));
        assert_eq!(
            choices,
            [
                Choice::Open(7),
                Choice::Again(Place::Here),
                Choice::Again(Place::Auto),
                Choice::Again(Place::Captions)
            ]
        );
        // And for the video's own captions.
        assert_eq!(ask(&[one(Place::Captions)], NOW).0.chosen, Some(0));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn one_made_here_with_the_same_model_is_opened() {
        let (question, _) = ask(&[one(Place::Here)], NOW);
        assert_eq!(question.chosen, Some(0));
        let want = [
            "│ Last time: transcribed locally by Parakeet, Mon 23rd    │",
            "│ November 2026, 2,277 words                              │",
            "│                                                         │",
            "│ What would you like?                                    │",
            "│                                                         │",
            "│   1  Open the saved one and copy it            instant  │",
            "│   2  Again, locally with Parakeet            last time  │",
            "│   3  Again, YouTube's automatic transcript              │",
            "│   4  Again, the video's own captions                    │",
            "│                                                         │",
            "│ Doing it again would give the same words.               │",
            "╰─ ↑↓  Choose   ⏎  Go   1-4  Pick   Esc  Back   q  Quit ──╯",
        ];
        assert_eq!(frame(&question, 59, 40)[8..], want);
        // With an older model, listening again makes a new one. Opening is
        // still the one highlighted.
        let older = Copy {
            model: Some("an-older-model".into()),
            ..one(Place::Here)
        };
        let (question, _) = ask(&[older], NOW);
        assert_eq!(question.chosen, Some(0));
        assert_eq!(question.answers[1].1, "last time");
        let all = frame(&question, 100, 40).join(" ");
        assert!(all.contains("a new transcript"), "{all}");
        assert!(
            all.contains("transcribed locally by an-older-model"),
            "{all}"
        );
        // The same model in another Transclip, which may make other words.
        let other = Copy {
            version: Some("0.2.9".into()),
            ..one(Place::Here)
        };
        let all = frame(&ask(&[other], NOW).0, 100, 40).join(" ");
        assert!(all.contains("a new transcript"), "{all}");
        assert!(!all.contains("same words"), "{all}");
    }

    #[test]
    fn the_model_that_made_it_may_have_been_deleted_since() {
        let no_model = Now {
            has_model: false,
            online: false,
            ..NOW
        };
        let (question, _) = ask(&[one(Place::Here)], no_model);
        assert_eq!(question.chosen, Some(0));
        assert_eq!(question.answers[1].1, "650 MB first");
        // Made here by another Transclip: still a download first.
        let other = Copy {
            version: Some("0.2.9".into()),
            ..one(Place::Here)
        };
        assert_eq!(ask(&[other], no_model).0.answers[1].1, "650 MB first");
    }

    fn ask_of_an_episode(copies: &[Copy]) -> (Question, Vec<Choice>) {
        ask_of_an_episode_now(copies, NOW)
    }

    fn ask_of_an_episode_now(copies: &[Copy], now: Now) -> (Question, Vec<Choice>) {
        let podcasts = Site::Known(crate::platform::Platform::ApplePodcasts);
        let link = "https://podcasts.apple.com/gb/podcast/x/id77?i=12";
        question(copies, link, &podcasts, now, true).unwrap()
    }

    #[test]
    fn an_episode_can_be_done_again_either_way() {
        let (question, choices) = ask_of_an_episode(&[one(Place::Captions)]);
        assert_eq!(
            question.answers[1..],
            [
                ("Again, locally with Parakeet".into(), String::new()),
                (
                    "Again, the publisher's transcript".into(),
                    "last time".into()
                ),
            ]
        );
        assert_eq!(
            choices[1..],
            [Choice::Again(Place::Here), Choice::Again(Place::Captions)]
        );
        let all = frame(&question, 59, 40).join("\n");
        assert!(
            all.contains("Last time: the publisher's transcript, "),
            "{all}"
        );
        assert!(
            all.contains("The publisher's transcript is fetched from the"),
            "{all}"
        );
        for not in ["captions", "automatic", "The video's"] {
            assert!(!all.contains(not), "{not}: {all}");
        }
        // One in another language is still transcribed, after the download.
        let german = Copy {
            language: Some("de".into()),
            ..one(Place::Captions)
        };
        for (has_model, right) in [(true, "English only"), (false, "650 MB first")] {
            let now = Now { has_model, ..NOW };
            let (question, _) = ask_of_an_episode_now(std::slice::from_ref(&german), now);
            assert_eq!(question.answers[1].1, right);
        }
        // With several, each says which it is.
        let copies = [
            one(Place::Captions),
            copy(8, Place::Here, "2026-11-21 10:00"),
        ];
        let (question, _) = ask_of_an_episode(&copies);
        assert_eq!(question.answers[0].0, "The publisher's transcript");
        assert_eq!(question.answers[1].0, "Transcribed locally by Parakeet");
    }

    /// Before 0.7.0 podcasts were noted as having no captions, though nobody
    /// had looked.
    #[test]
    fn a_podcast_is_only_said_to_have_had_none_when_it_was_looked_for() {
        for (version, right) in [
            (Some("0.6.0"), ""),
            (Some("0.6.1"), ""),
            (Some("0.7.0"), "none before"),
            (Some("0.10.2"), "none before"),
            (Some("1.0.0"), "none before"),
            (Some("nonsense"), ""),
            (None, ""),
        ] {
            let copy = Copy {
                version: version.map(str::to_string),
                had_nothing: vec![Place::Captions, Place::Auto],
                ..one(Place::Here)
            };
            let (question, _) = ask_of_an_episode(std::slice::from_ref(&copy));
            assert_eq!(question.answers[2].1, right, "{version:?}");
            // A video always was looked at.
            assert_eq!(ask(&[copy], NOW).0.answers[3].1, "none before");
        }
    }

    /// Nobody knows every video's language. The model is tried then.
    #[test]
    fn a_video_whose_language_is_not_known_can_be_listened_to() {
        let copy = Copy {
            language: None,
            ..one(Place::Captions)
        };
        let (question, _) = ask(&[copy], NOW);
        assert_eq!(question.answers[1].1, "");
        assert!(
            frame(&question, 100, 40)
                .join(" ")
                .contains("a new transcript")
        );
    }

    /// What listening would do is said, and nothing says it, or anything, is
    /// better: that hasn't been shown.
    #[test]
    fn what_listening_would_do_is_said_and_none_is_called_better() {
        let no_model = Now {
            has_model: false,
            online: false,
            ..NOW
        };
        let french = Copy {
            language: Some("fr".into()),
            ..one(Place::Captions)
        };
        let british = Copy {
            language: Some("en-GB".into()),
            ..one(Place::Captions)
        };
        for (copy, now, right, why) in [
            (one(Place::Auto), no_model, "650 MB first", "about 650 MB"),
            (french, NOW, "English only", "only understands English"),
            (british, NOW, "", "a new transcript"),
        ] {
            let (question, _) = ask(&[copy], now);
            assert_eq!(question.chosen, Some(0), "{right}");
            assert_eq!(question.answers[1].1, right);
            let all = frame(&question, 100, 40).join(" ");
            assert!(all.contains(why), "{all}");
            for claim in ["best", "accurate", "better"] {
                assert!(!all.contains(claim), "{claim}: {all}");
            }
        }
        // Nor where one was made here, or with several.
        let several = [one(Place::Here), one(Place::Auto), one(Place::Captions)];
        for copies in [&several[..1], &several[1..], &several[..]] {
            let all = frame(&ask(copies, NOW).0, 100, 40).join(" ");
            for claim in ["best", "accurate", "better"] {
                assert!(!all.contains(claim), "{claim}: {all}");
            }
        }
    }

    /// With the longest there can be beside it.
    #[test]
    fn doing_it_again_here_is_never_cut_short_on_a_phone() {
        let no_model = Now {
            has_model: false,
            online: false,
            ..NOW
        };
        let rows = frame(&ask(&[one(Place::Here)], no_model).0, 59, 40);
        let row = rows.iter().find(|r| r.contains("650 MB first"));
        let row = row.unwrap_or_else(|| panic!("{rows:#?}"));
        assert!(row.contains("2  Again, locally with Parakeet "), "{row}");
    }

    #[test]
    fn nothing_is_copied_with_no_copy() {
        let now = Now {
            copies: false,
            ..NOW
        };
        let (question, _) = ask(&[one(Place::Auto)], now);
        assert_eq!(question.answers[0].0, "Open the saved one");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn several_copies_are_each_there_to_open() {
        let copies = [
            copy(9, Place::Auto, "2026-11-23 15:02"),
            copy(8, Place::Here, "2026-11-21 10:00"),
            copy(7, Place::Captions, "2026-09-23 10:00"),
        ];
        let (question, choices) = ask(&copies, NOW);
        let want = [
            "│ You already have 3 of this one:                         │",
            "│                                                         │",
            "│ How bridges hold themselves up                          │",
            "│                                                         │",
            "│ What would you like?                                    │",
            "│                                                         │",
            "│   1  YouTube's automatic transcript     default  15:02  │",
            "│   2  Transcribed locally by Parakeet         Sat 10:00  │",
            "│   3  The video's own captions                   23 Sep  │",
            "│   4  Again, locally with Parakeet                       │",
            "│   5  Again, YouTube's automatic transcript              │",
            "│   6  Again, the video's own captions       none before  │",
            "│                                                         │",
            "│ Opening one makes it the default for this video. Doing  │",
            "│ it again would give the same words.                     │",
            "╰─ ↑↓  Choose   ⏎  Go   1-6  Pick   Esc  Back   q  Quit ──╯",
        ];
        assert_eq!(frame(&question, 59, 40)[5..], want);
        // The default is highlighted, and opening another makes it the default.
        assert_eq!(question.chosen, Some(0));
        assert_eq!(choices[0], Choice::Open(9));
        assert_eq!(choices[1], Choice::OpenInstead(8));
        assert_eq!(choices[3], Choice::Again(Place::Here));
        // None of them made here: listening is there, with nothing claimed.
        let (question, _) = ask(&[copies[0].clone(), copies[2].clone()], NOW);
        assert_eq!(question.chosen, Some(0));
        assert_eq!(question.answers[2].1, "");
        assert!(
            frame(&question, 100, 40)
                .join(" ")
                .contains("a new transcript")
        );
    }

    #[test]
    fn copies_made_the_same_way_can_be_told_apart() {
        for day in ["2026-11-23", "2026-11-21", "2026-09-23"] {
            let copies: Vec<Copy> = (0..3)
                .map(|i| copy(i, Place::Auto, &format!("{day} 1{i}:02")))
                .collect();
            let (question, _) = ask(&copies, NOW);
            let rows = frame(&question, 59, 40);
            for i in 0..3 {
                let time = format!(" 1{i}:02 ");
                assert!(rows.iter().any(|r| r.contains(&time)), "{rows:#?}");
            }
        }
    }

    #[test]
    fn there_is_always_something_to_choose_on_a_short_screen() {
        let copies: Vec<Copy> = (0..9)
            .map(|i| copy(i, Place::Auto, "2026-11-23 15:02"))
            .collect();
        for n in [1, 2, 9] {
            let (mut question, _) = ask(&copies[..n], NOW);
            for h in 3..40 {
                for chosen in 0..question.answers.len() {
                    question.chosen = Some(chosen);
                    let rows = frame(&question, 59, h);
                    let number = format!(" {}  ", chosen + 1);
                    assert!(
                        rows.iter().any(|r| r.contains(&number)),
                        "{n} copies, {h} rows, {chosen} chosen: {rows:#?}"
                    );
                    assert!(rows.last().unwrap().contains("Quit"));
                }
            }
        }
    }
}
