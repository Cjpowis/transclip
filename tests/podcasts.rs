//! Podcasts' own transcripts, from an episode's link to the screen: whole runs
//! with stand-ins for yt-dlp, curl and the system's tools, and a made-up
//! podcast. Real episodes are tried separately.
#![cfg(unix)]

mod common;

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use common::run::{ENTER, ESC, Run};
use common::{Web, assert_nothing_in};
use rusqlite::Connection;
use tempfile::TempDir;

const LINK: &str = "https://podcasts.apple.com/gb/podcast/x/id77?i=9000000000012";
/// Where the stream of an episode with video is, and the list of its sound.
const STREAM: &str = "https://play.site.com/12/main.m3u8?token=SECRETCODE";
const PIECES: &str = "https://play.site.com/12/sound.m3u8?token=SECRETCODE";
const LOOKUP: &str = "https://itunes.apple.com/lookup?id=77&country=gb";
const FEED: &str = "https://feeds.site.com/harbour?token=SECRETCODE";
const VTT: &str = "https://files.site.com/12.vtt?token=SECRETCODE";
const SRT: &str = "https://files.site.com/12.srt";

/// One episode, whose sound never arrives: a run that gets as far as
/// transcribing it ends there.
const YT_DLP: &str = r#"#!/bin/sh
echo "$*" >> "$HOME/asked"
case " $* " in
*" --version "*) date +%Y.%m.%d; exit ;;
*" -J "*) if [ -e "$HOME/instead" ]; then exec 3>&1; exec > "$HOME/answer"; fi; echo '{"id":"9000000000012","extractor_key":"ApplePodcasts","webpage_url":"https://podcasts.apple.com/gb/podcast/x/id77?i=9000000000012","title":"12: The Lighthouse Keeper","series":"Harbour Lights Radio","duration":600,"timestamp":1797321600,"url":"https://audio.site.com/12.mp3","format_id":"0","vcodec":"none"}'
  if [ -e "$HOME/instead" ]; then sed -f "$HOME/instead" "$HOME/answer" >&3; fi
  exit ;;
esac
echo asked >> "$HOME/audio"
echo "ERROR: unable to download video data: HTTP Error 500: Internal Server Error" >&2
exit 1
"#;

/// Two people talking, up to `minutes`.
fn captions(minutes: usize) -> String {
    let mut file = String::from("WEBVTT\n");
    for i in 0..minutes * 6 {
        let at = |s: usize| format!("{:02}:{:02}.000", s / 60, s % 60);
        let who = if i % 12 < 6 { "Maya Reed" } else { "Speaker 2" };
        file += &format!(
            "\n{} --> {}\n<v {who}>Words number {i}, about the light and the wall and the sea and the lamp and the long stairs.\n",
            at(i * 10),
            at(i * 10 + 10)
        );
    }
    file
}

/// A feed in `language`, with `listed` for the episode.
fn feed(language: &str, listed: &str) -> String {
    format!(
        r#"<rss xmlns:podcast="https://podcastindex.org/namespace/1.0"><channel>
        <title>Harbour Lights Radio</title>{language}
        <item><title>13: The Storm</title><pubDate>Tue, 22 Dec 2026 08:00:00 GMT</pubDate>
        <enclosure url="https://audio.site.com/13.mp3"/></item>
        <item><title>12: The Lighthouse Keeper</title>
        <pubDate>Tue, 15 Dec 2026 08:00:00 GMT</pubDate>
        <enclosure url="https://count.site.com/r/audio.site.com/12.mp3"/>{listed}</item>
        </channel></rss>"#
    )
}

/// Where Transclip keeps its own things, in the home folder.
const APP: &str = if cfg!(target_os = "macos") {
    "Library/Application Support/transclip"
} else {
    "transclip"
};

const ENGLISH: &str = "<language>en</language>";

fn listed(address: &str, kind: &str) -> String {
    format!(r#"<podcast:transcript url="{address}" type="{kind}"/>"#)
}

/// Apple says where the feed is, and it lists `listed`.
fn publish(web: &Web, language: &str, listed: &str) {
    web.put(
        LOOKUP,
        &format!(r#"{{"resultCount":1,"results":[{{"feedUrl":"{FEED}"}}]}}"#),
    );
    web.put(FEED, &feed(language, listed));
}

/// A good transcript, all the way to the screen.
fn publish_a_good_one(web: &Web) {
    publish(web, ENGLISH, &listed(VTT, "text/vtt"));
    web.put(VTT, &captions(10));
}

/// The episode has video: a stream, with a picture and `minutes` long.
fn show_video(web: &Web, minutes: usize) {
    let from = "https://audio.site.com/12.mp3";
    std::fs::write(web.home.join("instead"), format!("s|{from}|{STREAM}|g")).unwrap();
    web.put(
        STREAM,
        "#EXTM3U\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",NAME=\"One\",URI=\"sound.m3u8?token=SECRETCODE\"\n\
         #EXT-X-STREAM-INF:BANDWIDTH=2000000,RESOLUTION=1280x720,AUDIO=\"a\"\nvideo.m3u8\n",
    );
    let pieces = "#EXTINF:10,\nx.ts\n".repeat(minutes * 6);
    web.put(PIECES, &format!("#EXTM3U\n{pieces}#EXT-X-ENDLIST\n"));
}

/// What's listed for the episode, with its video on YouTube.
fn with_youtube(listed: &str) -> String {
    format!(
        r#"{listed}<podcast:alternateEnclosure type="video/youtube"><podcast:source uri="https://www.youtube.com/watch?v=abc123XYZ_0"/></podcast:alternateEnclosure>"#
    )
}

struct Ran {
    code: Option<i32>,
    printed: String,
    said: String,
    home: TempDir,
}

/// A piped run on the episode, after `set_up`, with these variables too.
fn run_with(args: &[&str], env: &[(&str, &str)], set_up: impl FnOnce(&Web)) -> Ran {
    let (bin, home, temp) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
    );
    stand_ins(bin.path());
    common::pretend_model(home.path());
    set_up(&Web { home: home.path() });
    let mut command = Command::new(env!("CARGO_BIN_EXE_transclip"));
    command
        .args(["--print", "--no-copy"])
        .args(args)
        .arg(LINK)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    common::surroundings(&mut command, bin.path(), home.path(), temp.path());
    let out = command.envs(env.iter().copied()).output().unwrap();
    assert_nothing_in(temp.path());
    let ran = Ran {
        code: out.status.code(),
        printed: String::from_utf8(out.stdout).unwrap(),
        said: String::from_utf8(out.stderr)
            .unwrap()
            .split_inclusive('\n')
            .filter(|line| !line.starts_with("onnxruntime cpuid_info warning"))
            .collect(),
        home,
    };
    ran.has_no_code();
    ran
}

fn run(args: &[&str], set_up: impl FnOnce(&Web)) -> Ran {
    run_with(args, &[], set_up)
}

fn stand_ins(bin: &Path) {
    common::stand_in(bin, "yt-dlp", YT_DLP);
    common::stand_in(bin, "ffmpeg", common::FFMPEG);
    common::stand_in(bin, "curl", common::WEB);
}

impl Ran {
    fn read(&self, file: &str) -> String {
        std::fs::read_to_string(self.home.path().join(file)).unwrap_or_default()
    }

    fn web(&self) -> Web<'_> {
        Web {
            home: self.home.path(),
        }
    }

    /// Whether it went on to transcribe the sound itself.
    fn transcribed(&self) -> bool {
        !self.read("audio").is_empty()
    }

    /// An address can have a code in it that lets anyone in.
    fn has_no_code(&self) {
        let kept: String = [
            "Library/Caches/transclip/last-error",
            "transclip/last-error",
        ]
        .iter()
        .map(|file| self.read(file))
        .collect();
        for (place, text) in [
            ("on screen", &self.said),
            ("printed", &self.printed),
            ("last-error", &kept),
            ("yt-dlp's arguments", &self.read("asked")),
        ] {
            assert!(!text.contains("SECRETCODE"), "{place}: {text}");
        }
    }
}

#[test]
fn a_podcasts_own_transcript_is_used_and_nothing_is_downloaded() {
    let ran = run(&[], publish_a_good_one);
    assert_eq!(ran.code, Some(0), "{}", ran.said);
    assert_eq!(
        ran.said,
        "✓ 12: The Lighthouse Keeper\n✓ Using the publisher's transcript (en)\n"
    );
    let printed = &ran.printed;
    assert!(
        printed.starts_with(&format!(
            "12: The Lighthouse Keeper\n{LINK}\n\nMaya Reed: Words number 0,"
        )),
        "{printed}"
    );
    assert!(
        printed.contains("\n\nSpeaker 2: Words number 6,"),
        "{printed}"
    );
    assert!(printed.contains("Words number 59,"), "{printed}");
    assert!(!ran.transcribed());
    assert_eq!(ran.web().asked(), [LOOKUP, FEED, VTT]);
}

#[test]
fn each_reason_is_said_and_then_it_is_transcribed_locally() {
    let vtt = listed(VTT, "text/vtt");
    type SetUp<'a> = Box<dyn FnOnce(&Web) + 'a>;
    let with = |file: String| -> SetUp {
        let vtt = vtt.clone();
        Box::new(move |web| {
            publish(web, ENGLISH, &vtt);
            web.put(VTT, &file);
        })
    };
    let cases: [(&str, SetUp); 14] = [
        (
            "• Publisher's transcript: none. This podcast doesn't list one for this episode.",
            Box::new(|web| publish(web, ENGLISH, "")),
        ),
        (
            "! Publisher's transcript: other format. It's only published in a format Transclip can't use yet.",
            Box::new(|web| {
                publish(
                    web,
                    ENGLISH,
                    &listed("https://files.site.com/12", "text/html"),
                )
            }),
        ),
        (
            "! Publisher's transcript: empty. The podcast's transcript is empty.",
            with(String::new()),
        ),
        (
            "! Publisher's transcript: unreadable. What the podcast links to isn't text that can be read.",
            with("\u{1}\u{2}x".repeat(100)),
        ),
        (
            "! Publisher's transcript: incomplete. It stops at 8:00 of 10:00, so it wasn't used.",
            with(captions(8)),
        ),
        (
            "! Publisher's transcript: wrong times. Its times don't fit the episode, so it wasn't used.",
            with(captions(12)),
        ),
        (
            "! Publisher's transcript: a summary. It's too short to be the whole episode, so it wasn't used.",
            with("WEBVTT\n\n00:00.000 --> 09:59.000\nA talk about a lighthouse.\n".into()),
        ),
        (
            "! Publisher's transcript: not in feed. This episode isn't in the podcast's public feed.",
            Box::new(|web| {
                publish(web, ENGLISH, "");
                let whole = feed(ENGLISH, "");
                let (before, _) = whole.split_once("<item><title>12:").unwrap();
                web.put(FEED, &format!("{before}</channel></rss>"));
            }),
        ),
        (
            "! Publisher's transcript: no clear match. Transclip couldn't be sure which episode in the feed this is.",
            Box::new(|web| {
                publish(web, ENGLISH, "");
                let renamed = feed(ENGLISH, "").replace("12: The Lighthouse Keeper", "A Light");
                web.put(FEED, &renamed.replace("12.mp3", "a-light.mp3"));
            }),
        ),
        (
            "! Publisher's transcript: incomplete. It only starts at 2:00, so it wasn't used.",
            with(
                captions(10)
                    .split_once("\n\n02:00.000")
                    .map(|(_, end)| format!("WEBVTT\n\n02:00.000{end}"))
                    .unwrap(),
            ),
        ),
        (
            "! Publisher's transcript: couldn't check. The podcast's feed couldn't be read, so there may still be one.",
            Box::new(|web| {
                publish(web, ENGLISH, "");
                web.says(FEED, "404 ");
            }),
        ),
        (
            "! Publisher's transcript: couldn't check. Apple doesn't say where this podcast's feed is.",
            Box::new(|web| web.put(LOOKUP, r#"{"resultCount":0,"results":[]}"#)),
        ),
        (
            "! Publisher's transcript: couldn't fetch. The transcript couldn't be downloaded.",
            Box::new(|web| {
                publish(web, ENGLISH, &listed(VTT, "text/vtt"));
                web.says(VTT, "404 ");
            }),
        ),
        (
            "! Publisher's transcript: couldn't check. The podcast's feed couldn't be read, so there may still be one.",
            Box::new(|web| {
                publish(web, ENGLISH, "");
                web.says(FEED, "302 https://192.168.1.1/feed");
            }),
        ),
    ];
    for (line, set_up) in cases {
        let ran = run(&[], set_up);
        assert_eq!(ran.code, Some(1), "{line}\n{}", ran.said);
        let mut said = ran.said.lines();
        assert_eq!(said.next(), Some("✓ 12: The Lighthouse Keeper"));
        assert_eq!(said.next(), Some(line), "{}", ran.said);
        assert!(ran.transcribed(), "{line}");
    }
    // With a proxy set, nobody is asked anything.
    let proxy = [("https_proxy", "http://127.0.0.1:9")];
    let ran = run_with(&[], &proxy, publish_a_good_one);
    assert!(
        ran.said.contains("! Publisher's transcript: couldn't check. A proxy is set, so Transclip can't check that the feed is safe to open.\n"),
        "{}",
        ran.said
    );
    assert!(ran.transcribed());
    assert!(ran.web().asked().is_empty());
}

#[test]
fn a_second_format_can_do_when_the_first_does_not() {
    let ran = run(&[], |web| {
        let both = listed(VTT, "text/vtt") + &listed(SRT, "application/x-subrip");
        publish(web, ENGLISH, &both);
        web.put(VTT, &captions(3));
        web.put(SRT, &captions(10).replace("WEBVTT\n", ""));
    });
    assert_eq!(ran.code, Some(0), "{}", ran.said);
    assert_eq!(ran.web().asked(), [LOOKUP, FEED, VTT, SRT]);
}

/// Neither Apple's lookup nor the podcast's server.
#[test]
fn forced_local_transcription_asks_nobody_new() {
    let ran = run(&["-t"], publish_a_good_one);
    assert!(ran.transcribed(), "{}", ran.said);
    assert!(ran.web().asked().is_empty(), "{:?}", ran.web().asked());
    assert!(!ran.said.contains("ublisher"), "{}", ran.said);
    // And so when Options says to, which only the full screen goes by.
    let mut run = on_screen(|web| {
        publish_a_good_one(web);
        let options = web.home.join(APP).join("options");
        std::fs::create_dir_all(options.parent().unwrap()).unwrap();
        std::fs::write(options, "words_from = here\n").unwrap();
    });
    run.begin(&[], &[LINK]);
    run.ends();
    assert!(run.home.path().join("audio").exists());
    let web = Web {
        home: run.home.path(),
    };
    assert!(web.asked().is_empty(), "{:?}", web.asked());
}

/// A link needn't say which show it's from. Then nobody can be asked, and that
/// isn't Apple not knowing.
#[test]
fn a_link_without_its_show_and_a_length_of_nothing_are_no_trouble() {
    let without = |web: &Web, from: &str, to: &str| {
        publish_a_good_one(web);
        std::fs::write(web.home.join("instead"), format!("s|{from}|{to}|g")).unwrap();
    };
    let ran = run(&[], |web| without(web, "/id77", ""));
    let line = "! Publisher's transcript: couldn't check. The podcast's feed couldn't be read, so there may still be one.\n";
    assert!(ran.said.contains(line), "{}", ran.said);
    assert!(ran.web().asked().is_empty());
    // Some say it's 0 long when they don't know.
    let mut run = on_screen(|web| without(web, "\"duration\":600", "\"duration\":0"));
    run.begin(&[], &[LINK]);
    run.shows("Published by the podcast. Runs to 10:00. ");
    run.send("q");
    assert_eq!(run.ends().0, Some(0));
}

/// The feed says what language it's in, which Apple Podcasts doesn't.
#[test]
fn the_podcasts_language_is_warned_about_only_when_it_is_not_english() {
    let unknown = "! Apple Podcasts doesn't say what language this episode is in.";
    let german = "! The podcast says it's in 'de', and the speech model on ";
    for (language, warned) in [
        (ENGLISH, None),
        ("<language>en-GB</language>", None),
        ("<language>de</language>", Some(german)),
        ("", Some(unknown)),
    ] {
        let ran = run(&[], |web| publish(web, language, ""));
        assert!(ran.transcribed(), "{language}: {}", ran.said);
        for warning in [unknown, german] {
            let there = ran.said.contains(warning);
            assert_eq!(there, warned == Some(warning), "{language}: {}", ran.said);
        }
    }
    // Its own transcript is fine in any language.
    let ran = run(&[], |web| {
        publish(web, "<language>de</language>", &listed(VTT, "text/vtt"));
        web.put(VTT, &captions(10));
    });
    assert_eq!(ran.code, Some(0));
    assert!(
        ran.said
            .ends_with("✓ Using the publisher's transcript (de)\n")
    );
}

/// A terminal of its own, with the podcast there.
fn on_screen(set_up: impl FnOnce(&Web)) -> Run {
    let run = Run::new();
    stand_ins(run.bin.path());
    common::pretend_model(run.home.path());
    set_up(&Web {
        home: run.home.path(),
    });
    run
}

/// The same, but the sound takes for ever to come.
fn slow_audio() -> String {
    let fails = "echo \"ERROR: unable to download video data";
    let slow = format!("echo \"$$\" > \"$HOME/pids\"; exec sleep 60; {fails}");
    YT_DLP.replace(fails, &slow)
}

fn now(run: &Run) -> String {
    common::screen(&run.written).join("\n")
}

/// What was asked for in a run on the screen, in order.
fn asked(run: &Run) -> Vec<String> {
    let web = Web {
        home: run.home.path(),
    };
    web.asked()
}

/// Every file of Transclip's own, as text.
fn everything_kept(folder: &Path) -> String {
    let mut all = String::new();
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        all += &match path.is_dir() {
            true => everything_kept(&path),
            false => String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned(),
        };
    }
    all
}

#[test]
fn an_episodes_video_is_found_and_its_link_copied() {
    use base64::Engine;
    let mut run = on_screen(|web| {
        publish(web, ENGLISH, &with_youtube(&listed(VTT, "text/vtt")));
        web.put(VTT, &captions(10));
        show_video(web, 10);
    });
    run.over_ssh = true;
    run.begin(&[], &[]);
    run.welcome("1");
    run.go(LINK);
    run.shows("Video available");
    let mut addresses = asked(&run);
    addresses.sort();
    let mut all = [LOOKUP, FEED, VTT, STREAM, PIECES];
    all.sort();
    assert_eq!(addresses, all);
    run.send("v");
    run.shows("Copy a link, or tap it if your terminal opens links.");
    let s = now(&run);
    for want in [
        " VIDEO ",
        "Apple Podcasts  ✓ full length",
        LINK,
        "YouTube  not checked",
        "https://youtu.be/abc123XYZ_0",
    ] {
        assert!(s.contains(want), "missing {want:?} in:\n{s}");
    }
    // Over SSH, by the terminal.
    let copy = |link: &str| {
        let link = base64::engine::general_purpose::STANDARD.encode(link);
        format!("\x1b]52;c;{link}\x07")
    };
    run.send(ENTER);
    run.shows("✓ Link copied to your clipboard");
    run.send("\x1b[B");
    run.shows("▌  YouTube");
    // Which isn't the one that was copied.
    assert!(!now(&run).contains("Link copied"), "{}", now(&run));
    // Turning the wheel here doesn't move the transcript behind.
    for _ in 0..5 {
        run.send("\x1b[<65;10;10M");
    }
    run.send(ENTER);
    let (apple, youtube) = (copy(LINK), copy("https://youtu.be/abc123XYZ_0"));
    run.until("both copied", |run, _| {
        let written = String::from_utf8_lossy(&run.written).into_owned();
        written.contains(&apple) && written.contains(&youtube)
    });
    // Back to the transcript, which isn't what's on the clipboard now.
    run.send("v");
    run.shows("Link copied. Press c to copy the transcript");
    run.shows("Maya Reed: Words number 0,");
    run.shows(" 0% ");
    run.send(ESC);
    run.home_again();
    run.send(ESC);
    let (code, written) = run.ends();
    assert_eq!(code, Some(0));
    // Nothing of it is kept, or left in the terminal.
    let kept = everything_kept(&run.home.path().join(APP));
    assert!(kept.contains("The Lighthouse Keeper"));
    for private in ["play.site.com", "SECRETCODE", "abc123XYZ_0"] {
        assert!(!kept.contains(private), "{private}");
        let after = written.rsplit("\x1b[?1049l").next().unwrap();
        assert!(!after.contains(private), "{after}");
    }
    assert!(!written.contains("SECRETCODE") && !written.contains("play.site.com"));
}

/// The pieces are listed by where the stream was found in the end.
#[test]
fn a_stream_that_has_moved_is_still_looked_at() {
    let moved = "https://hls.site.com/new/main.m3u8";
    let pieces = "https://hls.site.com/new/sound.m3u8";
    let mut run = on_screen(|web| {
        publish(web, ENGLISH, &listed(VTT, "text/vtt"));
        web.put(VTT, &captions(10));
        show_video(web, 10);
        let copy = |from: &str, to: &str| {
            let name = |at: &str| at.strip_prefix("https://").unwrap().replace('/', "%");
            let from = web.home.join("web").join(name(from));
            web.put(
                to,
                &std::fs::read_to_string(from)
                    .unwrap()
                    .replace("?token=SECRETCODE", ""),
            );
        };
        copy(STREAM, moved);
        copy(PIECES, pieces);
        web.says(STREAM, &format!("302 {moved}"));
        web.says(PIECES, "404 ");
    });
    run.begin(&[], &[LINK]);
    run.shows("Video available");
    let addresses = asked(&run);
    assert!(addresses.contains(&pieces.to_string()), "{addresses:?}");
    run.send("q");
    run.ends();
}

/// The stream's own site is where the sound comes from in any case.
#[test]
fn forced_local_transcription_still_looks_for_apples_video_and_asks_nobody_else() {
    let mut run = on_screen(|web| {
        publish_a_good_one(web);
        show_video(web, 10);
    });
    common::stand_in(run.bin.path(), "yt-dlp", &slow_audio());
    run.begin(&[], &["-t", LINK]);
    let pids = run.pids();
    run.until("the video looked at", |run, _| asked(run).len() == 2);
    assert_eq!(asked(&run), [STREAM, PIECES]);
    run.send("q");
    run.ends();
    run.nothing_left(&pids);
    assert_eq!(asked(&run), [STREAM, PIECES]);
}

/// The transcript comes first, and the video when it's found, if it is.
#[test]
fn a_slow_video_server_holds_nothing_up() {
    let mut run = on_screen(|web| {
        publish(web, ENGLISH, &with_youtube(&listed(VTT, "text/vtt")));
        web.put(VTT, &captions(10));
        show_video(web, 10);
        web.moment(STREAM, 3);
    });
    run.begin(&[], &[LINK]);
    run.shows("Runs to 10:00 of 10:00.");
    run.shows("Video listed by the podcast");
    run.send("v");
    run.shows("▌  YouTube");
    assert!(!now(&run).contains("full length"), "{}", now(&run));
    // Found while they're shown: the one chosen is still the one chosen.
    run.shows("✓ full length");
    run.shows("▌  YouTube");
    run.send("v");
    run.shows("Video available");
    run.send("q");
    assert_eq!(run.ends().0, Some(0));
}

/// What's left in the terminal says what's on the clipboard now.
#[test]
fn a_copied_link_is_what_is_said_to_be_on_the_clipboard() {
    for (keys, says, not) in [
        ("", "Copied to clipboard: 1,", "link"),
        ("v\r", "Copied to clipboard: the link to its video", "words"),
        ("v\rvc", "Copied to clipboard: 1,", "link"),
    ] {
        let mut run = on_screen(|web| {
            publish_a_good_one(web);
            show_video(web, 10);
        });
        run.copies = true;
        run.over_ssh = true;
        run.begin(&[], &[LINK]);
        run.shows("Video available");
        for key in keys.chars() {
            run.send(&key.to_string());
            std::thread::sleep(Duration::from_millis(250));
        }
        if !keys.is_empty() {
            let shown = match keys.ends_with('c') {
                true => "Copied again",
                false => "Link copied to",
            };
            run.shows(shown);
        }
        run.send("q");
        let (code, written) = run.ends();
        assert_eq!(code, Some(0));
        let left = written.rsplit("\x1b[?1049l").next().unwrap();
        let line = left.lines().find(|l| l.contains("Copied to clipboard"));
        let line = line.unwrap_or_else(|| panic!("{keys:?}: {left}"));
        assert!(
            line.contains(says) && !line.contains(not),
            "{keys:?}: {left}"
        );
    }
}

/// With the video still being looked for beside the sound's download.
#[test]
fn stopping_is_as_quick_while_a_video_is_looked_for() {
    let mut run = on_screen(|web| {
        publish_a_good_one(web);
        show_video(web, 10);
        web.hangs(STREAM);
    });
    common::stand_in(run.bin.path(), "yt-dlp", &slow_audio());
    run.begin(&[], &["-t"]);
    run.welcome("2");
    for turn in 0..12 {
        run.send("\x15");
        run.go(LINK);
        run.shows("Downloading audio");
        std::thread::sleep(Duration::from_millis(turn * 17));
        let asked = Instant::now();
        run.send(ESC);
        run.shows("Stopped. Nothing was kept from that episode.");
        let took = asked.elapsed();
        assert!(took < Duration::from_millis(800), "turn {turn}: {took:?}");
        common::assert_nothing_in(run.temp.path());
    }
    run.send("q");
}

/// A download that fails is said at once, whatever the video's server does.
#[test]
fn a_failed_download_does_not_wait_for_the_video() {
    let mut run = on_screen(|web| {
        publish_a_good_one(web);
        show_video(web, 10);
        web.hangs(STREAM);
    });
    let started = Instant::now();
    run.begin(&[], &["-t", LINK]);
    let (code, written) = run.ends();
    assert_eq!(code, Some(1), "{written}");
    assert!(written.contains("Couldn't download the audio"), "{written}");
    assert!(started.elapsed() < Duration::from_secs(4));
    let pids = std::fs::read_to_string(run.home.path().join("pids")).unwrap_or_default();
    let pids: Vec<i32> = pids
        .split_whitespace()
        .filter_map(|p| p.parse().ok())
        .collect();
    run.nothing_left(&pids);
}

/// Left before it's found, nothing goes on.
#[test]
fn leaving_ends_the_looking_for_a_video() {
    for leave in ["q", ESC] {
        let mut run = on_screen(|web| {
            publish_a_good_one(web);
            show_video(web, 10);
            web.hangs(STREAM);
        });
        run.begin(&[], &[]);
        run.welcome("2");
        run.go(LINK);
        let pids = run.pids();
        run.shows("Runs to 10:00 of 10:00.");
        let asked = Instant::now();
        run.send(leave);
        if leave == ESC {
            run.home_again();
            run.nothing_left(&pids);
            run.send(ESC);
        }
        assert_eq!(run.ends().0, Some(0));
        run.nothing_left(&pids);
        assert!(asked.elapsed() < Duration::from_secs(3));
    }
}

/// Nor once Transclip has ended. A shell that goes on after it is what most
/// people start it from: without one, the system ends what's left by itself.
#[test]
fn nothing_is_left_looking_for_a_video_in_a_shell() {
    let mut run = on_screen(|web| {
        publish_a_good_one(web);
        show_video(web, 10);
        web.hangs(STREAM);
    });
    let shell = r#""$0" "$@"; echo > "$HOME/ended"; exec sleep 30"#;
    run.begin(&["/bin/sh", "-c", shell], &[LINK]);
    let pids = run.pids();
    run.shows("Runs to 10:00 of 10:00.");
    run.send("q");
    let ended = run.home.path().join("ended");
    run.until("it's ended", |_, _| ended.exists());
    for pid in pids {
        assert!(!common::running(pid), "{pid} still runs");
    }
}

/// Nor a trailer, nor one that isn't a stream of video at all.
#[test]
fn a_podcast_without_a_whole_video_says_nothing_of_one() {
    for (what, minutes) in [("no stream", None), ("a trailer", Some(1))] {
        let mut run = on_screen(|web| {
            publish(web, ENGLISH, &listed(VTT, "text/vtt"));
            web.put(VTT, &captions(10));
            if let Some(minutes) = minutes {
                show_video(web, minutes);
            }
        });
        run.begin(&[], &[LINK]);
        run.shows("Runs to 10:00 of 10:00.");
        let wanted = if minutes.is_some() { 2 } else { 0 };
        let of_video = |run: &Run| {
            let all = asked(run);
            all.iter().filter(|a| a.contains("play.site.com")).count()
        };
        run.until(what, |run, _| of_video(run) == wanted);
        std::thread::sleep(Duration::from_millis(700));
        assert_eq!(of_video(&run), wanted, "{what}");
        run.send("v");
        std::thread::sleep(Duration::from_millis(300));
        run.shows("Runs to 10:00 of 10:00.");
        assert!(!now(&run).contains("Video"), "{what}: {}", now(&run));
        run.send("q");
        assert_eq!(run.ends().0, Some(0));
    }
}

/// Where nobody could see it, it isn't looked for.
#[test]
fn printing_asks_for_no_video_and_says_nothing_of_it() {
    let ran = run(&[], |web| {
        publish(web, ENGLISH, &with_youtube(&listed(VTT, "text/vtt")));
        web.put(VTT, &captions(10));
        show_video(web, 10);
    });
    assert_eq!(ran.code, Some(0), "{}", ran.said);
    assert_eq!(ran.web().asked(), [LOOKUP, FEED, VTT]);
    assert_eq!(
        ran.said,
        "✓ 12: The Lighthouse Keeper\n✓ Using the publisher's transcript (en)\n"
    );
    assert!(!ran.printed.contains("youtu"), "{}", ran.printed);
}

#[test]
fn stopping_works_during_each_request() {
    for (what, hangs) in [
        ("Apple's lookup", LOOKUP),
        ("the feed", FEED),
        ("the transcript", VTT),
    ] {
        let mut run = on_screen(|web| {
            publish_a_good_one(web);
            web.hangs(hangs);
        });
        run.begin(&[], &[]);
        run.welcome("2");
        run.go(LINK);
        let pids = run.pids();
        run.shows("The publisher's transcript");
        run.shows("checking…");
        let asked = Instant::now();
        run.send(ESC);
        run.shows("Stopped. Nothing was kept from that episode.");
        assert!(asked.elapsed() < Duration::from_secs(2), "{what}");
        run.nothing_left(&pids);
        run.send(ESC);
        assert_eq!(run.ends().0, Some(0), "{what}");
    }
}

#[test]
fn how_it_went_is_shown_on_the_screen() {
    let mut run = on_screen(publish_a_good_one);
    run.begin(&[], &[LINK]);
    run.shows("TRANSCRIPTION TAKEN FROM");
    let s = now(&run);
    for want in [
        "EPISODE",
        "Apple Podcasts · Harbour Lights Radio · 10:00",
        "1 ✓ The publisher's transcript (en)",
        "Published by the podcast. Runs to 10:00 of 10:00.",
        "2 – Transcribe locally with Parakeet",
        "not needed",
        "Maya Reed: Words number 0,",
    ] {
        assert!(s.contains(want), "missing {want:?} in:\n{s}");
    }
    for not in ["captions", "automatic", "Model:"] {
        assert!(!s.contains(not), "{not:?} in:\n{s}");
    }
    run.send("q");
    let (code, written) = run.ends();
    assert_eq!(code, Some(0));
    let after = "Transcription taken from the publisher's transcript (en)";
    assert!(written.contains(after), "{written}");

    // And when it can't be used, why, while the rest goes on.
    let mut run = on_screen(|web| {
        publish(web, ENGLISH, &listed(VTT, "text/vtt"));
        web.put(VTT, &captions(8));
    });
    common::stand_in(run.bin.path(), "yt-dlp", &slow_audio());
    run.begin(&[], &[LINK]);
    let pids = run.pids();
    run.shows("Downloading audio");
    let s = now(&run);
    for want in [
        "1 ✗ The publisher's transcript",
        "incomplete",
        "It stops at 8:00 of 10:00, so it wasn't used.",
        "Transcribing locally with Parakeet",
    ] {
        assert!(s.contains(want), "missing {want:?} in:\n{s}");
    }
    run.send("q");
    run.ends();
    run.nothing_left(&pids);

    // With -t nobody has looked, so it isn't said that there's none.
    let mut run = on_screen(publish_a_good_one);
    common::stand_in(run.bin.path(), "yt-dlp", &slow_audio());
    run.begin(&[], &["-t", LINK]);
    let pids = run.pids();
    run.shows("Downloading audio");
    let s = now(&run);
    let row = s
        .lines()
        .find(|l| l.contains("1 ✗ The publisher's transcript"))
        .unwrap();
    assert!(row.contains("skipped"), "{s}");
    assert!(!s.contains("It stops at"), "{s}");
    run.send("q");
    run.ends();
    run.nothing_left(&pids);
}

/// One transcribed here, of a podcast that says it's in German.
#[test]
fn one_opened_from_history_says_it_is_not_in_english() {
    let mut run = on_screen(|_| {});
    run.begin(&[], &[]);
    run.welcome("1");
    run.send(ESC);
    run.ends();
    let db = Connection::open(run.home.path().join(APP).join("transclip.db")).unwrap();
    db.execute(
        "INSERT INTO transcripts (video_id, link, title, transcribed_at, source, model,
                                  words, transclip_version, body, video_language)
         VALUES ('applepodcasts 9000000000012', ?1, '12: The Lighthouse Keeper',
                 '2026-12-20T12:00:00Z', 'this_computer', 'parakeet-unified-en-0.6b-int8',
                 2, '0.7.0', ?2, 'de')",
        [LINK, r#"[{"para":{"start":0.0,"text":"Old words."}}]"#],
    )
    .unwrap();
    run.begin(&[], &[]);
    run.home_again();
    run.go(LINK);
    run.shows("You already have this one:");
    run.send("1");
    run.shows("The podcast says it's in 'de'; the model only understands English");
    run.send("q");
    run.ends();
}

/// Kept as captions are, which every Transclip with a History can read.
#[test]
fn it_is_kept_and_can_be_done_again_either_way() {
    let mut run = on_screen(publish_a_good_one);
    run.begin(&[], &[]);
    run.welcome("1");
    run.go(LINK);
    run.shows("Runs to 10:00 of 10:00.");
    run.send(ESC);
    run.home_again();
    let db = Connection::open(run.home.path().join(APP).join("transclip.db")).unwrap();
    let kept: (String, Option<String>, Option<String>, String, i64) = db
        .query_row(
            "SELECT source, language, video_language, had_nothing,
               (SELECT user_version FROM pragma_user_version) FROM transcripts",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .unwrap();
    assert_eq!(
        kept,
        (
            "captions".into(),
            Some("en".into()),
            Some("en".into()),
            String::new(),
            1
        )
    );

    run.go(LINK);
    run.shows("You already have this one:");
    run.shows("Last time: the publisher's transcript, ");
    run.shows("2  Again, locally with Parakeet");
    run.shows("3  Again, the publisher's transcript");
    let s = now(&run);
    assert!(!s.contains("captions") && !s.contains("automatic"), "{s}");
    // Asked for by name, nothing else will do.
    let web = Web {
        home: run.home.path(),
    };
    web.says(VTT, "404 ");
    run.send("3");
    run.shows("Couldn't use the publisher's transcript. The transcript couldn't be downloaded.");
    // The saved one opens, and says where it's from. The link's still there.
    run.send(ENTER);
    run.shows("You already have this one:");
    run.send(ENTER);
    run.shows("From your history");
    run.shows("The publisher's transcript (en)");
    run.send("q");
    assert_eq!(run.ends().0, Some(0));
}

/// `--print` says only how the words were found; the words are the same.
#[test]
fn a_transcript_with_no_language_is_shown_and_kept_without_one() {
    let mut run = on_screen(|web| {
        publish(web, "", &listed(VTT, "text/vtt"));
        web.put(VTT, &captions(10));
    });
    run.begin(&[], &[]);
    run.welcome("1");
    run.go(LINK);
    run.shows("1 ✓ The publisher's transcript");
    let s = now(&run);
    assert!(!s.contains("()") && !s.contains("transcript ("), "{s}");
    run.send(ESC);
    run.home_again();
    run.go(LINK);
    run.shows("You already have this one:");
    run.send("1");
    run.shows("From your history");
    let s = now(&run);
    assert!(s.contains("The publisher's transcript"), "{s}");
    assert!(!s.contains("()"), "{s}");
    run.send("q");
    run.ends();
}
