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
    let home = tempfile::tempdir().unwrap();
    common::pretend_model(home.path());
    set_up(&Web { home: home.path() });
    run_in(home, args, env)
}

/// The same, with what's in `home` already.
fn run_in(home: TempDir, args: &[&str], env: &[(&str, &str)]) -> Ran {
    let (bin, temp) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    stand_ins(bin.path());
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

/// Where podcasts are remembered, in a run's home.
fn remembered(home: &Path) -> std::path::PathBuf {
    home.join(APP).join("podcasts.db")
}

/// What Options says of remembering podcasts.
fn remember(web: &Web, options: &str) {
    let folder = web.home.join(APP);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("options"), options).unwrap();
}

#[test]
fn a_second_episode_of_a_remembered_podcast_does_not_ask_apple() {
    let first = run(&[], |web| {
        remember(web, "remember_podcasts = on\n");
        publish_a_good_one(web);
    });
    assert_eq!(first.web().asked(), [LOOKUP, FEED, VTT]);
    let printed = first.printed.clone();
    let second = run_in(first.home, &[], &[]);
    assert_eq!(second.printed, printed);
    assert_eq!(second.web().asked()[3..], [FEED, VTT]);
    // Nothing of the episode, its transcript or its sound is kept with it.
    let kept = everything_kept(&second.home.path().join(APP));
    assert!(kept.contains(FEED));
    for not in ["Lighthouse Keeper", VTT, "audio.site.com"] {
        assert!(!kept.contains(not), "{not}");
    }
    // Eight days on, Apple's asked.
    let db = Connection::open(remembered(second.home.path())).unwrap();
    db.execute("UPDATE addresses SET asked_at = asked_at - 8 * 86400", [])
        .unwrap();
    drop(db);
    let third = run_in(second.home, &[], &[]);
    assert_eq!(third.web().asked()[5..], [LOOKUP, FEED, VTT]);
}

#[test]
fn without_remembering_no_file_is_made() {
    for options in ["", "remember_podcasts = off\n", "remember_podcasts = ask\n"] {
        let ran = run(&[], |web| {
            remember(web, options);
            publish_a_good_one(web);
        });
        assert_eq!(ran.web().asked(), [LOOKUP, FEED, VTT]);
        assert!(!remembered(ran.home.path()).exists());
    }
    // Nor with local transcription forced, whatever's been said.
    let ran = run(&["-t"], |web| {
        remember(web, "remember_podcasts = on\n");
        publish_a_good_one(web);
    });
    assert!(ran.transcribed());
    assert!(!remembered(ran.home.path()).exists());
}

/// Into Options, to the row called `name`.
fn to_option(run: &mut Run, name: &str) {
    run.send("o");
    run.shows("OPTIONS");
    down_to(run, name);
}

/// The episode's transcript, once it's open, and home again. How it went is on
/// the screen a moment before that, when Esc would come too soon.
fn get_it_and_go_home(run: &mut Run) {
    run.go(LINK);
    run.shows("TRANSCRIPTION TAKEN FROM");
    run.shows("Published by the podcast.");
    run.send("\x1b");
    run.home_again();
}

/// Out of Options, and what was chosen there is kept. Its preview has the home
/// screen's words in it, so it has to be gone.
fn leave_options(run: &mut Run) {
    run.send("\x1b");
    run.until("the home screen", |_, now| {
        now.contains("Paste a link") && !now.contains("─ OPTIONS ─")
    });
}

/// The row that's chosen, as it's drawn. (In Options' preview one is too.)
fn chosen(now: &str) -> String {
    let rows = now
        .lines()
        .filter(|l| l.contains("▌   ") || l.contains("▌  ›"));
    rows.collect()
}

/// Down to the row called `name`, waiting for each move to be seen: a busy Mac
/// can take a while.
fn down_to(run: &mut Run, name: &str) {
    run.until("a chosen row", |_, now| !chosen(now).is_empty());
    for _ in 0..30 {
        let before = chosen(&now(run));
        if before.contains(&format!("▌   {name}")) {
            return;
        }
        run.send("\x1b[B");
        run.until("the next row", |_, now| chosen(now) != before);
    }
    panic!("no {name}: {}", now(run));
}

/// The first time, it asks. Then what's used is there, with a page of its own,
/// where it can be turned off and forgotten.
#[test]
fn podcast_sources_opens_from_options_and_comes_back_there() {
    let mut run = on_screen(publish_a_good_one);
    run.begin(&[], &[]);
    run.welcome("2");
    to_option(&mut run, "Podcast sources");
    run.shows("Where Transclip looks for transcripts that podcasts publish");
    run.send("\r");
    run.shows("Remember the podcasts you use?");
    std::thread::sleep(common::run::SETTLE);
    run.send("1");
    run.shows("No podcasts yet.");
    run.shows("They'll be listed here as you use them.");
    run.send("\x1b");
    run.shows("▌   Podcast sources");
    leave_options(&mut run);
    get_it_and_go_home(&mut run);
    to_option(&mut run, "Podcast sources");
    run.shows("1 podcast  ⏎ Open");
    run.send("\r");
    run.shows("1 listed");
    run.shows("Harbour Lights Radio");
    run.send("\r");
    run.shows("1 of 2 episodes list one");
    run.shows("Passed its checks, today");
    // Off means Parakeet, and nobody's asked.
    down_to(&mut run, "Use its transcripts");
    run.send("\x1b[C");
    run.shows("‹  Off  ›");
    let before = asked(&run).len();
    for back in ["Turned off", "▌   Podcast sources"] {
        run.send("\x1b");
        run.shows(back);
    }
    leave_options(&mut run);
    common::stand_in(run.bin.path(), "yt-dlp", &slow_audio());
    run.go(LINK);
    run.shows("Downloading audio");
    let s = now(&run);
    for want in [
        "turned off",
        "Turned off for this podcast, in Podcast sources.",
        "Transcribing locally with Parakeet",
    ] {
        assert!(s.contains(want), "missing {want:?} in:\n{s}");
    }
    assert_eq!(asked(&run).len(), before);
    leave_options(&mut run);
    // Forgotten, it's as new.
    to_option(&mut run, "Podcast sources");
    run.send("\r");
    run.shows("PODCAST SOURCES");
    run.send("\r");
    run.shows("Use its transcripts");
    run.send("\x1b[F");
    run.send("\r");
    run.shows("Forget Harbour Lights Radio?");
    run.send("\r");
    run.shows("No podcasts yet.");
    run.send("\x03");
    run.ends();
}

/// The podcast, with an address someone has set before Apple's.
fn with_yours(web: &Web, url: &str, confirmed: bool) {
    remember(web, "remember_podcasts = on\n");
    let (bin, temp) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    stand_ins(bin.path());
    let mut command = Command::new(env!("CARGO_BIN_EXE_transclip"));
    command.args(["--print", "--no-copy", LINK]);
    common::surroundings(&mut command, bin.path(), web.home, temp.path());
    assert!(command.output().unwrap().status.success());
    let db = Connection::open(remembered(web.home)).unwrap();
    db.execute_batch("UPDATE addresses SET place = 2; UPDATE podcasts SET yours = 1;")
        .unwrap();
    db.execute(
        "INSERT INTO addresses (show, url, whose, place, confirmed, since)
         VALUES (77, ?1, 'you', 1, ?2, 0)",
        rusqlite::params![url, confirmed],
    )
    .unwrap();
    std::fs::remove_file(web.home.join("requests")).unwrap();
}

const MINE: &str = "https://mine.site.com/feed?token=SECRETCODE";

/// On screen, in what's piped, and nowhere else.
#[test]
fn which_address_was_used_is_said_and_the_address_is_not() {
    let line = "Your address didn't answer, so Apple's was used.";
    let ran = run(&[], |web| {
        publish_a_good_one(web);
        with_yours(web, MINE, false);
        web.put(MINE, "<html>Not a feed</html>");
    });
    assert_eq!(ran.code, Some(0), "{}", ran.said);
    assert!(ran.said.contains(line), "{}", ran.said);
    // In case it only came cut short, it's asked for twice.
    assert_eq!(ran.web().asked(), [MINE, MINE, FEED, VTT]);
    let mut screen = on_screen(|web| {
        publish_a_good_one(web);
        with_yours(web, MINE, false);
    });
    screen.begin(&[], &[LINK]);
    screen.shows("TRANSCRIPTION TAKEN FROM");
    screen.shows(line);
    screen.send("q");
    screen.ends();
    assert!(!String::from_utf8_lossy(&screen.written).contains("SECRETCODE"));
}

/// Anyone could have written it, so it isn't said to be the podcast's.
#[test]
fn a_transcript_from_an_address_that_is_not_confirmed_says_so() {
    const MINES: &str = "https://mine.site.com/12.vtt?token=SECRETCODE";
    let line = "From the address you set, which isn't confirmed.";
    for confirmed in [false, true] {
        let set_up = |web: &Web| {
            publish_a_good_one(web);
            with_yours(web, MINE, confirmed);
            // Apple's lists none.
            publish(web, ENGLISH, "");
            web.put(MINE, &feed(ENGLISH, &listed(MINES, "text/vtt")));
            web.put(MINES, &captions(10));
        };
        let ran = run(&[], set_up);
        assert_eq!(ran.code, Some(0), "{}", ran.said);
        assert_eq!(ran.said.contains(line), !confirmed, "{}", ran.said);
        let mut screen = on_screen(set_up);
        screen.begin(&[], &[LINK]);
        screen.shows("TRANSCRIPTION TAKEN FROM");
        let s = now(&screen);
        assert_eq!(s.contains(line), !confirmed, "{s}");
        assert_eq!(s.contains("Published by the podcast."), confirmed, "{s}");
        screen.send("q");
        screen.ends();
    }
}

/// One that never answers takes a share of the time, and not all of it.
#[test]
fn a_dead_address_leaves_time_for_the_next() {
    let mut started = Instant::now();
    let ran = run(&[], |web| {
        publish_a_good_one(web);
        with_yours(web, MINE, true);
        web.hangs(MINE);
        started = Instant::now();
    });
    let took = started.elapsed();
    assert!(ran.said.contains("so Apple's was used."), "{}", ran.said);
    assert!(took < Duration::from_secs(10), "{took:?}");
    assert!(!ran.transcribed());
}

/// To the page of the one podcast that's been used, and the row called `name`.
fn to_its_page(run: &mut Run, name: &str) {
    run.begin(&[], &[]);
    run.welcome("2");
    get_it_and_go_home(run);
    to_option(run, "Podcast sources");
    run.send("\r");
    run.shows("1 listed");
    run.send("\r");
    run.shows("Use its transcripts");
    down_to(run, name);
}

#[test]
fn a_podcast_is_tested_and_its_new_address_found() {
    let mut run = on_screen(|web| {
        remember(web, "remember_podcasts = on\n");
        publish_a_good_one(web);
    });
    to_its_page(&mut run, "Test it now");
    run.send("\r");
    run.shows("TEST FINISHED");
    run.shows("passed its checks");
    run.shows("Working. Nothing needed changing.");
    run.send("\x1b");
    run.shows("Working, checked today");
    // It moves.
    const MOVED: &str = "https://new.site.com/feed?token=SECRETCODE";
    let web = Web {
        home: run.home.path(),
    };
    web.put(
        LOOKUP,
        &format!(r#"{{"results":[{{"feedUrl":"{MOVED}"}}]}}"#),
    );
    web.put(MOVED, &feed(ENGLISH, &listed(VTT, "text/vtt")));
    run.send("\r");
    run.shows("Apple has a new address for it. Look for the address again to use it.");
    let file = remembered(run.home.path());
    let at = || -> String {
        let db = Connection::open(&file).unwrap();
        let sql = "SELECT group_concat(url, ' ') FROM addresses WHERE place IS NOT NULL";
        db.query_row(sql, [], |r| r.get(0)).unwrap()
    };
    assert_eq!(at(), FEED);
    run.send("\x1b");
    run.shows("▌   Test it now");
    run.send("\x1b[B");
    run.shows("▌   Look for the address again");
    run.send("\r");
    run.shows("Found a new address. It's used from now on.");
    assert_eq!(at(), MOVED);
    // Not the code in it.
    assert!(!String::from_utf8_lossy(&run.written).contains("SECRETCODE"));
    run.send("\x03");
    run.ends();
}

/// Where the podcast is said to be, in the order it's looked for; and where it
/// was. Yours are marked, and one that isn't confirmed.
fn order(home: &Path) -> (String, String) {
    let db = Connection::open(remembered(home)).unwrap();
    let said = |which: &str| -> String {
        let sql = format!(
            "SELECT group_concat(url || CASE whose WHEN 'you' THEN '*' ELSE '' END
                || CASE confirmed WHEN 0 THEN '?' ELSE '' END, ' ')
             FROM (SELECT * FROM addresses WHERE place IS {which} ORDER BY place, until DESC, id)"
        );
        db.query_row(&sql, [], |r| r.get::<_, Option<String>>(0))
            .unwrap()
            .unwrap_or_default()
    };
    (said("NOT NULL"), said("NULL"))
}

/// Six episodes, as its feed has them wherever it is.
fn six(name: &str, site: &str) -> String {
    let items: String = (1..=6)
        .map(|n| {
            format!(
                "<item><title>{n}</title><pubDate>{n} Dec 2026 08:00:00 GMT</pubDate>\
                 <enclosure url=\"https://{site}/{n}.mp3\"/></item>"
            )
        })
        .collect();
    let episodes = feed(ENGLISH, &listed(VTT, "text/vtt"));
    episodes
        .replace(
            "<title>Harbour Lights Radio</title>",
            &format!("<title>{name}</title>"),
        )
        .replace("</channel>", &format!("{items}</channel>"))
}

#[test]
fn an_address_is_changed_only_once_it_is_checked_and_agreed_to() {
    let mut run = on_screen(|web| {
        remember(web, "remember_podcasts = on\n");
        publish_a_good_one(web);
        web.put(FEED, &six("Harbour Lights Radio", "audio.site.com"));
        web.put(MINE, &six("Harbour Lights Radio", "audio.site.com"));
        web.put(
            "https://news.site.com/feed",
            &six("Harbour News", "news.site.com"),
        );
    });
    to_its_page(&mut run, "Feed address");
    let home = run.home.path().to_path_buf();
    let settle = || std::thread::sleep(common::run::SETTLE);
    let unchanged = (FEED.to_string(), String::new());
    run.send("\r");
    run.shows("Paste the new feed address.");
    // Somewhere at home isn't asked for anything.
    let before = asked(&run).len();
    run.paste("http://192.168.1.1/feed");
    run.send("\r");
    run.shows("Transclip only opens feeds on public websites.");
    assert_eq!(asked(&run).len(), before);
    for _ in 0.."http://192.168.1.1/feed".len() {
        run.send("\x7f");
    }
    // Another podcast's: Return doesn't take it.
    run.paste("https://news.site.com/feed");
    run.send("\r");
    run.shows("This looks like a different podcast.");
    run.shows("Harbour News");
    settle();
    run.send("\r");
    settle();
    run.shows("e  Edit it   u  Use anyway");
    assert_eq!(order(&home), unchanged);
    run.send("e");
    run.shows("Paste the new feed address.");
    // What was there makes way for the right one: its site isn't sent the code.
    run.paste(MINE);
    run.send("\r");
    run.shows("This looks like the same podcast.");
    assert!(asked(&run).contains(&MINE.to_string()));
    let to_news = |at: &String| at.starts_with("https://news.site.com");
    assert_eq!(asked(&run).iter().filter(|at| to_news(at)).count(), 1);
    settle();
    run.send("\x1b");
    run.shows("▌   Feed address");
    assert_eq!(order(&home), unchanged);
    // Its own, from an app that writes it another way.
    run.send("\r");
    run.shows("Paste the new feed address.");
    run.paste(&MINE.replace("https://", " feed://"));
    run.send("\r");
    run.shows("This looks like the same podcast.");
    let s = now(&run);
    for want in [
        "8 episodes",
        "8 of 8",
        "1 listed",
        "will show as not confirmed.",
    ] {
        assert!(s.contains(want), "missing {want:?} in:\n{s}");
    }
    settle();
    run.send("\x1b");
    run.shows("▌   Feed address");
    assert_eq!(order(&home), unchanged);
    run.send("\r");
    run.shows("Paste the new feed address.");
    run.paste(MINE);
    run.send("\r");
    run.shows("This looks like the same podcast.");
    settle();
    run.send("\r");
    run.shows("Set by you, not confirmed");
    let mine = (format!("{MINE}*? {FEED}"), String::new());
    assert_eq!(order(&home), mine);
    // An episode is looked for there first, and Apple's has the last word.
    let mut again = Command::new(env!("CARGO_BIN_EXE_transclip"));
    let temp = tempfile::tempdir().unwrap();
    again.args(["--print", "--no-copy", LINK]);
    common::surroundings(&mut again, run.bin.path(), &home, temp.path());
    let before = asked(&run).len();
    assert!(again.output().unwrap().status.success());
    assert_eq!(asked(&run)[before..], [MINE, VTT, FEED, VTT]);
    assert_eq!(order(&home), mine);
    // Apple's alone again, and then yours back, once it's been checked.
    down_to(&mut run, "Other addresses");
    run.send("\r");
    run.shows("Tried in this order");
    run.send("x");
    run.shows("It's in Earlier addresses, if you want it back.");
    assert_eq!(order(&home), (FEED.to_string(), format!("{MINE}*?")));
    run.send("\x1b");
    down_to(&mut run, "Earlier addresses");
    run.send("\r");
    run.shows("mine.site.com/feed?…");
    let before = asked(&run).len();
    run.send("\r");
    run.shows("This looks like the same podcast.");
    assert!(asked(&run)[before..].contains(&MINE.to_string()));
    settle();
    run.send("\r");
    run.shows("It's tried first from now on.");
    assert_eq!(order(&home), mine);
    run.send("\x03");
    run.ends();
}

/// From a link to it or to an episode, whatever's remembered.
#[test]
fn a_podcast_is_added_by_its_link() {
    let mut run = on_screen(|web| {
        remember(web, "remember_podcasts = off\n");
        publish_a_good_one(web);
        // Apple doesn't say where this one is.
        let bare = r#"{"results":[{"collectionName":"Bare Bones"}]}"#;
        web.put(&LOOKUP.replace("77", "78"), bare);
        web.put(MINE, &six("Bare Bones", "bare.site.com"));
    });
    let home = run.home.path().to_path_buf();
    let settle = || std::thread::sleep(common::run::SETTLE);
    run.begin(&[], &[]);
    run.welcome("2");
    to_option(&mut run, "Podcast sources");
    run.send("\r");
    run.shows("No podcasts yet.");
    run.send("a");
    run.shows("Paste the podcast's link from Apple Podcasts.");
    run.paste("https://good.com/x");
    run.send("\r");
    run.shows("That isn't a podcast's link from Apple Podcasts.");
    for _ in 0.."https://good.com/x".len() {
        run.send("\x7f");
    }
    run.paste(LINK);
    run.send("\r");
    run.shows("It stays in this list whether or not podcasts are remembered.");
    // Not until it's said yes to.
    settle();
    run.send("\x1b");
    run.shows("No podcasts yet.");
    assert!(!remembered(&home).exists());
    run.send("a");
    run.shows("Paste the podcast's link");
    run.paste(LINK);
    run.send("\r");
    run.shows("It stays in this list");
    settle();
    run.send("\r");
    run.shows("1 podcast ");
    run.shows("Harbour Lights Radio");
    assert_eq!(order(&home), (FEED.to_string(), String::new()));
    // Again, it's the page of the one there is.
    run.send("a");
    run.shows("Paste the podcast's link");
    run.paste("https://podcasts.apple.com/gb/podcast/id77");
    run.send("\r");
    run.shows("Confirmed by Apple Podcasts");
    run.shows("Not used yet");
    run.send("\x1b");
    run.shows("1 podcast ");
    // One that needs its address from you.
    run.send("a");
    run.shows("Paste the podcast's link");
    run.paste("https://podcasts.apple.com/gb/podcast/id78");
    run.send("\r");
    run.shows("Apple doesn't say where this podcast's feed is.");
    settle();
    run.send("\r");
    run.shows("Paste the new feed address.");
    run.paste(MINE);
    run.send("\r");
    run.shows("This may be the same podcast.");
    settle();
    run.send("\r");
    run.shows("2 podcasts ");
    run.shows("· set by you");
    // Each the first of its own podcast.
    assert_eq!(order(&home).0, format!("{FEED} {MINE}*?"));
    run.send("\x03");
    run.ends();
}

/// Yours stops answering, and it's yours until you say otherwise.
#[test]
fn switching_to_apples_is_offered_and_not_done() {
    let mut run = on_screen(|web| {
        publish_a_good_one(web);
        with_yours(web, MINE, false);
        web.put(MINE, "<html>Gone</html>");
        let db = Connection::open(remembered(web.home)).unwrap();
        db.execute("UPDATE addresses SET failures = 2 WHERE whose = 'you'", [])
            .unwrap();
    });
    let home = run.home.path().to_path_buf();
    let settle = || std::thread::sleep(common::run::SETTLE);
    let mine = format!("{MINE}*? {FEED}");
    run.begin(&[], &[]);
    run.welcome("2");
    to_option(&mut run, "Podcast sources");
    run.send("\r");
    run.shows("1 podcast ");
    for key in ["\x1b", "\r"] {
        run.send("\r");
        run.shows("▌   Look for the address again");
        run.shows("Apple's works.");
        run.send("\r");
        run.shows("The address you set has stopped answering.");
        run.shows("works, 1 transcript listed");
        assert_eq!(order(&home).0, mine);
        settle();
        run.send(key);
        run.shows("▌   Look for the address again");
        if key == "\x1b" {
            assert_eq!(order(&home).0, mine);
            run.send("\x1b");
            run.shows("1 podcast ");
        }
    }
    run.shows("Confirmed by Apple Podcasts");
    assert_eq!(order(&home), (FEED.to_string(), format!("{MINE}*?")));
    assert!(!String::from_utf8_lossy(&run.written).contains("SECRETCODE"));
    run.send("\x03");
    run.ends();
}

#[test]
fn a_test_stops_within_a_second() {
    let mut run = on_screen(|web| {
        remember(web, "remember_podcasts = on\n");
        publish_a_good_one(web);
    });
    to_its_page(&mut run, "Test it now");
    let web = Web {
        home: run.home.path(),
    };
    web.hangs(FEED);
    let _ = std::fs::remove_file(run.home.path().join("pids"));
    run.send("\r");
    let pids = run.pids();
    run.shows("▸ Read the feed");
    let asked = std::time::Instant::now();
    run.send("\x1b");
    run.shows("▌   Test it now");
    assert!(asked.elapsed() < std::time::Duration::from_secs(1));
    // Nothing's held against an address that wasn't given time.
    run.shows("Working, checked today");
    run.nothing_left(&pids);
    // And Ctrl-C leaves, from there too.
    let _ = std::fs::remove_file(run.home.path().join("pids"));
    run.send("\r");
    let pids = run.pids();
    run.send("\x03");
    assert_eq!(run.ends().0, Some(0));
    run.nothing_left(&pids);
}

/// What's been chosen in Options so far goes with it to Podcast sources: a "no"
/// there is a "no" there too, and what's to be forgotten is.
#[test]
fn a_no_said_in_options_holds_when_podcast_sources_is_opened() {
    let mut run = on_screen(|web| {
        remember(web, "remember_podcasts = on\n");
        publish_a_good_one(web);
    });
    run.begin(&[], &[]);
    run.welcome("2");
    get_it_and_go_home(&mut run);
    to_option(&mut run, "Remember podcasts");
    run.send("\x1b[C");
    run.shows("Forget the podcast you've used?");
    run.send("\r");
    run.shows("will be forgotten as you leave Options.");
    // Past Keep history.
    for row in ["Keep history", "Podcast sources"] {
        run.send("\x1b[A");
        run.shows(&format!("▌   {row}"));
    }
    run.send("\r");
    run.shows("No podcasts yet.");
    run.shows("Turn on Remember podcasts");
    run.send("\x1b");
    run.shows("▌   Podcast sources");
    leave_options(&mut run);
    let options = |run: &Run| {
        let kept = run.home.path().join(APP).join("options");
        std::fs::read_to_string(kept).unwrap()
    };
    let kept = options(&run);
    assert!(kept.contains("remember_podcasts = off"), "{kept}");
    let db = Connection::open(remembered(run.home.path())).unwrap();
    let left: i64 = db
        .query_row("SELECT count(*) FROM podcasts", [], |r| r.get(0))
        .unwrap();
    assert_eq!(left, 0);
    // The last thing said is what counts, on either side of that page: on, off,
    // there and back, and on again.
    to_option(&mut run, "Remember podcasts");
    run.send("\x1b[C");
    leave_options(&mut run);
    assert!(options(&run).contains("remember_podcasts = on"));
    to_option(&mut run, "Podcast sources");
    down_to(&mut run, "Remember podcasts");
    run.send("\x1b[C");
    for row in ["Keep history", "Podcast sources"] {
        run.send("\x1b[A");
        run.shows(&format!("▌   {row}"));
    }
    run.send("\r");
    run.shows("No podcasts yet.");
    assert!(options(&run).contains("remember_podcasts = off"));
    run.send("\x1b");
    run.shows("▌   Podcast sources");
    down_to(&mut run, "Remember podcasts");
    run.send("\x1b[C");
    leave_options(&mut run);
    assert!(
        options(&run).contains("remember_podcasts = on"),
        "{}",
        options(&run)
    );
    run.send("\x03");
    run.ends();
}

/// From Options, all the way: on, used, and then off and forgotten.
#[test]
fn podcasts_are_remembered_and_forgotten_from_options() {
    const RIGHT: &str = "\x1b[C";
    let to_it = |run: &mut Run| to_option(run, "Remember podcasts");
    let mut run = on_screen(publish_a_good_one);
    run.begin(&[], &[]);
    run.welcome("1");
    to_it(&mut run);
    run.send(RIGHT);
    leave_options(&mut run);
    get_it_and_go_home(&mut run);
    let file = remembered(run.home.path());
    let kept = |sql: &str| -> i64 {
        let db = Connection::open(&file).unwrap();
        db.query_row(sql, [], |r| r.get(0)).unwrap()
    };
    assert_eq!(kept("SELECT count(*) FROM podcasts"), 1);
    // It says how many, and Esc keeps them.
    to_it(&mut run);
    run.send(RIGHT);
    run.shows("Forget the podcast you've used?");
    run.send("\x1b");
    run.shows("Keep a list of the podcasts you use");
    run.send("\x1b");
    run.home_again();
    assert_eq!(kept("SELECT count(*) FROM podcasts"), 1);
    to_it(&mut run);
    run.send(RIGHT);
    run.send(RIGHT);
    run.shows("Forget the podcast you've used?");
    run.send("\r");
    run.shows("will be forgotten as you leave Options.");
    run.send("\x1b");
    run.shows("Forgot 1 podcast.");
    assert_eq!(kept("SELECT count(*) FROM podcasts"), 0);
    assert_eq!(kept("SELECT count(*) FROM addresses"), 0);
    // The history isn't part of it.
    let history = Connection::open(run.home.path().join(APP).join("transclip.db")).unwrap();
    let transcripts: i64 = history
        .query_row("SELECT count(*) FROM transcripts", [], |r| r.get(0))
        .unwrap();
    assert_eq!(transcripts, 1);
    run.send("\x03");
    run.ends();
}

/// Two of them open. One's told not to remember podcasts, and to forget them;
/// the other neither goes on nor turns it on again with its own settings.
#[test]
fn a_no_said_in_one_transclip_is_heard_in_another() {
    let mut run = on_screen(|web| {
        remember(web, "remember_podcasts = on\n");
        publish_a_good_one(web);
    });
    run.begin(&[], &[]);
    run.welcome("2");
    get_it_and_go_home(&mut run);
    // As another does it.
    let app = run.home.path().join(APP);
    let options = std::fs::read_to_string(app.join("options")).unwrap();
    assert!(options.contains("remember_podcasts = on"), "{options}");
    let options = options.replace("remember_podcasts = on", "remember_podcasts = off");
    std::fs::write(app.join("options"), options).unwrap();
    std::fs::remove_file(remembered(run.home.path())).unwrap();
    // Another episode, and another setting changed.
    get_it_and_go_home(&mut run);
    run.send("o");
    run.shows("OPTIONS");
    run.send("\x1b[C");
    leave_options(&mut run);
    let options = std::fs::read_to_string(app.join("options")).unwrap();
    assert!(options.contains("space_between = off"), "{options}");
    assert!(options.contains("remember_podcasts = off"), "{options}");
    assert!(!remembered(run.home.path()).exists());
    run.send("\x03");
    run.ends();
}

/// The settings can't be written down. That's said as well as what was done,
/// and the no is gone by here all the same.
#[test]
fn a_no_that_cannot_be_kept_is_said_and_stands() {
    let mut run = on_screen(|web| {
        remember(web, "remember_podcasts = on\n");
        publish_a_good_one(web);
    });
    run.begin(&[], &[]);
    run.welcome("2");
    get_it_and_go_home(&mut run);
    to_option(&mut run, "Remember podcasts");
    let options = run.home.path().join(APP).join("options");
    let before = std::fs::read(&options).unwrap();
    std::fs::write(&options, [&before[..], b"\nodd = \xff\n"].concat()).unwrap();
    run.send("\x1b[C");
    run.shows("Forget the podcast you've used?");
    run.send("\r");
    run.send("\x1b");
    run.shows("Couldn't keep that for next time");
    run.shows("Forgot 1 podcast.");
    // The file can be read again, and still says yes.
    std::fs::write(&options, before).unwrap();
    run.go(LINK);
    run.shows("Published by the podcast.");
    run.send("\x03");
    run.ends();
    let db = Connection::open(remembered(run.home.path())).unwrap();
    let kept: i64 = db
        .query_row("SELECT count(*) FROM podcasts", [], |r| r.get(0))
        .unwrap();
    assert_eq!(kept, 0);
}

#[test]
fn a_damaged_file_does_not_stop_a_transcript() {
    let noise = vec![b'?'; 5000];
    let ran = run(&[], |web| {
        remember(web, "remember_podcasts = on\n");
        publish_a_good_one(web);
        std::fs::write(remembered(web.home), &noise).unwrap();
    });
    assert_eq!(ran.code, Some(0), "{}", ran.said);
    assert!(ran.said.contains("Using the publisher's transcript"));
    let after = std::fs::read(remembered(ran.home.path())).unwrap();
    assert_eq!(after, noise);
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
    run.shows("TRANSCRIPTION TAKEN FROM");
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
        // That's said just before the transcript opens, too.
        run.shows("TRANSCRIPTION TAKEN FROM");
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
    run.shows("TRANSCRIPTION TAKEN FROM");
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
    run.shows("TRANSCRIPTION TAKEN FROM");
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
