//! Videos on sites other than YouTube: Facebook, Instagram, TikTok, X,
//! Reddit, and a file on a page yt-dlp only looks
//! through. Their own captions as the sites have them (SRT and WebVTT), an
//! automatic transcript, listening when there's neither, what's said when a
//! site won't play a video, and what History knows each by. Run for real,
//! with a stand-in yt-dlp that answers as yt-dlp 2026.12.12 does.
#![cfg(unix)]

mod common;

use std::path::Path;
use std::process::{Command, Output, Stdio};

use common::assert_nothing_in;
use common::run::{ENTER, ESC, Run};
use rusqlite::Connection;
use tempfile::TempDir;

/// What it does goes by the link it's given, then by the video's title in the
/// saved lookup. Every time it runs is noted in $HOME/asked, and every time
/// the audio is asked for in $HOME/audio. The audio never arrives, so a run
/// that gets as far as listening ends there.
const YT_DLP: &str = r##"#!/bin/sh
echo "$*" >> "$HOME/asked"
case " $* " in
*" --version "*) echo 2026.12.12; exit ;;
*" -J "*)
  case " $* " in
  *slowlookup*) echo "$$" > "$HOME/pids"; exec sleep 60 ;;
  *tiktok.com/@nasa/video/999*)
    echo "ERROR: [TikTok] 999999999999: Unable to extract universal data for rehydration from HTTPS://www.TikTok.com/@nasa/video/999999999999 (tiktok.com/@nasa/video/999999999999); please report this issue on  https://github.com/yt-dlp/yt-dlp/issues" >&2
    exit 1 ;;
  *tiktok.com/@nasa/live*) echo '{"id":"nasa","extractor_key":"TikTokLive","webpage_url":"https://www.tiktok.com/@nasa/live","title":"Live now","live_status":"is_live"}' ;;
  *tiktok.com/@slow*) echo '{"id":"7000000000000000001","extractor_key":"TikTok","webpage_url":"https://www.tiktok.com/@slow/video/7000000000000000001","title":"Slow on TikTok","uploader":"slow","duration":30,"subtitles":{"eng-US":[]}}' ;;
  *tiktok.com*) echo '{"id":"7106594312292453675","extractor_key":"TikTok","webpage_url":"https://www.tiktok.com/@nasa/video/7106594312292453675","title":"Rockets on TikTok","uploader":"nasa","duration":30,"subtitles":{"eng-US":[]}}' ;;
  *facebook.com*|*fb.watch*) echo '{"id":"1234567890123456","extractor_key":"Facebook","webpage_url":"https://www.facebook.com/watch/?v=1234567890123456","title":"Rockets on Facebook","uploader":"NASA","duration":45,"automatic_captions":{"en_US":[]}}' ;;
  *x.com/NASA/status/999*) echo '{"_type":"playlist","id":"999","extractor_key":"Twitter","title":"Two videos","entries":[]}' ;;
  *x.com/*|*twitter.com/*) echo '{"id":"1234567890123456789","extractor_key":"Twitter","webpage_url":"https://x.com/NASA/status/1234567890123456789","title":"Rockets on X","uploader":"NASA","duration":20,"language":"en"}' ;;
  *instagram.com*)
    echo "ERROR: [instagram] C1a2B3c4D5e: Requested content is not available, rate-limit reached or login required. Use --cookies-from-browser or --cookies for the authentication. See  https://github.com/yt-dlp/yt-dlp/wiki/FAQ#how-do-i-pass-cookies-to-yt-dlp  for how to manually pass cookies" >&2
    exit 1 ;;
  *reddit.com/r/nasa/comments/2fghij*) echo '{"id":"2fghij","extractor_key":"Reddit","webpage_url":"https://www.reddit.com/r/nasa/comments/2fghij/rockets/","title":"Rockets on Reddit","uploader":"NASA","duration":60,"language":"en","subtitles":{"en":[]}}' ;;
  *reddit.com*) echo "ERROR: [Reddit] 1abcde: This post has been removed" >&2; exit 1 ;;
  *example.com/embeds-vimeo*) echo '{"id":76979871,"extractor_key":"Vimeo","webpage_url":"https://vimeo.com/76979871","title":"Rockets on Vimeo","duration":60,"language":"en","subtitles":{"en":[]}}' ;;
  *example.com/private-twitch*) echo "ERROR: [twitch:vod] v1234567890: This video is only available for subscribers" >&2; exit 1 ;;
  *example.com/video.mp4*) echo '{"id":"video","extractor_key":"Generic","webpage_url":"https://example.com/video.mp4","title":"video","duration":10}' ;;
  *example.com/*) echo "ERROR: Unsupported URL: https://example.com/page" >&2; exit 1 ;;
  esac
  exit ;;
esac
out=
while [ $# -gt 0 ]; do
  case $1 in
  -o) out=$2 ;;
  --load-info-json) about=$2 ;;
  esac
  shift
done
dir=$(dirname "$out")
case "$out $(cat "$about")" in
*/captions.*"Rockets on TikTok"*)
  printf '1\n00:00:00,000 --> 00:00:02,000\nHello from TikTok.\n\n2\n00:00:02,000 --> 00:00:04,000\n<i>It works.</i>\n' > "$dir/captions.eng-US.srt" ;;
*/captions.*"Rockets on Reddit"*)
  printf 'WEBVTT\n\n00:00.000 --> 00:02.000 align:start\nHello from Reddit.\n' > "$dir/captions.en.vtt" ;;
*/auto.*"Rockets on Facebook"*)
  printf '1\n00:00:00,000 --> 00:00:03,000\nHello from Facebook. This is its automatic transcript, with full stops. It has enough words to count as punctuated, so it is used.\n' > "$dir/auto.en_US.srt" ;;
*/captions.*"Slow on TikTok"*)
  echo part > "$dir/captions.part"
  echo "$$" > "$HOME/pids"
  exec sleep 60 ;;
*)
  echo asked >> "$HOME/audio"
  echo "ERROR: unable to download video data: HTTP Error 500: Internal Server Error" >&2
  exit 1 ;;
esac
"##;

const TIKTOK: &str = "https://www.tiktok.com/@nasa/video/7106594312292453675";
const TIKTOK_SHORT: &str = "https://vm.tiktok.com/ZMabcdefg/";
const TIKTOK_SHARED: &str =
    "https://www.tiktok.com/@nasa/video/7106594312292453675?is_from_webapp=1&sender_device=pc";
const REDDIT: &str = "https://www.reddit.com/r/nasa/comments/2fghij/rockets/";

/// A run of `transclip --print --text-only --no-copy` and `args`, piped, with
/// the speech model there already.
struct Ran {
    out: Output,
    home: TempDir,
}

fn run(args: &[&str]) -> Ran {
    let home = tempfile::tempdir().unwrap();
    let out = run_in(home.path(), args);
    Ran { out, home }
}

fn run_in(home: &Path, args: &[&str]) -> Output {
    let bin = tempfile::tempdir().unwrap();
    common::stand_in(bin.path(), "yt-dlp", YT_DLP);
    common::stand_in(bin.path(), "ffmpeg", common::FFMPEG);
    let temp = tempfile::tempdir().unwrap();
    common::pretend_model(home);
    let mut command = Command::new(env!("CARGO_BIN_EXE_transclip"));
    command
        .args(["--print", "--text-only", "--no-copy"])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    common::surroundings(&mut command, bin.path(), home, temp.path());
    let out = command.output().unwrap();
    assert_nothing_in(temp.path());
    out
}

/// What Transclip said on standard error, without the speech library's own
/// line on some processors.
fn said(out: &Output) -> String {
    std::str::from_utf8(&out.stderr)
        .unwrap()
        .split_inclusive('\n')
        .filter(|line| !line.starts_with("onnxruntime cpuid_info warning"))
        .collect()
}

impl Ran {
    fn stdout(&self) -> &str {
        std::str::from_utf8(&self.out.stdout).unwrap()
    }

    fn said(&self) -> String {
        said(&self.out)
    }

    fn asked(&self) -> String {
        std::fs::read_to_string(self.home.path().join("asked")).unwrap_or_default()
    }
}

/// TikTok's are SRT, named in three letters; Reddit's are WebVTT. Short and
/// shared links are to the same video.
#[test]
fn each_sites_own_captions_are_used_as_the_site_has_them() {
    for link in [TIKTOK, TIKTOK_SHORT, TIKTOK_SHARED] {
        let ran = run(&[link]);
        assert_eq!(ran.out.status.code(), Some(0), "{link}: {}", ran.said());
        assert_eq!(ran.stdout(), "Hello from TikTok. It works.\n", "{link}");
        assert_eq!(
            ran.said(),
            "✓ Rockets on TikTok\n✓ Using the video's own captions (eng-US)\n"
        );
        assert!(
            ran.asked().contains("--sub-format vtt/srt/best"),
            "{}",
            ran.asked()
        );
        assert!(!ran.asked().contains("json3"));
    }
    let ran = run(&[REDDIT]);
    assert_eq!(ran.out.status.code(), Some(0), "{}", ran.said());
    assert_eq!(ran.stdout(), "Hello from Reddit.\n");
    assert_eq!(
        ran.said(),
        "✓ Rockets on Reddit\n✓ Using the video's own captions (en)\n"
    );
}

/// Facebook names its languages as places do ("en_US").
#[test]
fn another_sites_automatic_transcript_is_used_and_named() {
    let ran = run(&["https://fb.watch/aBcDeFgHiJ/"]);
    assert_eq!(ran.out.status.code(), Some(0), "{}", ran.said());
    assert!(
        ran.stdout().starts_with("Hello from Facebook."),
        "{}",
        ran.stdout()
    );
    assert_eq!(
        ran.said(),
        "✓ Rockets on Facebook\n\
         • No usable captions with the video\n\
         ✓ Using Facebook's automatic transcript\n"
    );
}

/// No captions and no automatic transcript: it's listened to, with the
/// smallest stream that has sound in it.
#[test]
fn a_video_with_no_words_of_its_own_is_listened_to() {
    let ran = run(&["https://x.com/NASA/status/1234567890123456789?s=46"]);
    assert_eq!(ran.out.status.code(), Some(1));
    let said = ran.said();
    assert!(
        said.starts_with(
            "✓ Rockets on X\n\
             • No usable captions with the video\n\
             • No automatic transcript either, transcribing on this Mac\n"
        ),
        "{said}"
    );
    assert!(said.contains("Couldn't download the audio"), "{said}");
    let audio = ran.asked();
    let audio = audio.lines().find(|l| l.contains("ba/b")).unwrap();
    assert!(
        audio.contains("-S lang,acodec:opus,+abr,+res,+size"),
        "{audio}"
    );
}

/// Transclip doesn't get videos from Vimeo, Dailymotion or Twitch, by
/// choice: their links are refused before yt-dlp is asked at all.
#[test]
fn links_to_vimeo_dailymotion_and_twitch_are_refused() {
    for (link, site) in [
        ("https://vimeo.com/76979871", "Vimeo"),
        ("vimeo.com/76979871", "Vimeo"),
        ("https://www.dailymotion.com/video/x8abcde", "Dailymotion"),
        ("https://dai.ly/x8abcde", "Dailymotion"),
        ("https://www.twitch.tv/videos/1234567890", "Twitch"),
        ("https://clips.twitch.tv/SomeClipName-abc123", "Twitch"),
    ] {
        let ran = run(&[link]);
        assert_eq!(ran.out.status.code(), Some(1), "{link}");
        assert_eq!(
            ran.said(),
            format!("✗ Transclip doesn't get videos from {site}.\n"),
            "{link}"
        );
        assert_eq!(ran.asked(), "", "{link}");
    }
}

/// Nor a video on one of them that another link leads to: refused once it's
/// been looked up, with nothing downloaded.
#[test]
fn another_link_to_a_refused_sites_video_is_refused_too() {
    for (link, site) in [
        ("https://example.com/embeds-vimeo", "Vimeo"),
        ("https://example.com/private-twitch", "Twitch"),
    ] {
        let ran = run(&[link]);
        assert_eq!(ran.out.status.code(), Some(1), "{link}");
        assert_eq!(
            ran.said(),
            format!("✗ Transclip doesn't get videos from {site}.\n"),
            "{link}"
        );
        assert_eq!(ran.asked().lines().count(), 1, "{}", ran.asked());
    }
}

/// A page yt-dlp only looked through says nothing of its language: that's
/// said, naming no site.
#[test]
fn a_file_on_a_page_is_listened_to_too() {
    let ran = run(&["https://example.com/video.mp4"]);
    let said = ran.said();
    assert!(
        said.contains("! The site doesn't say what language this video is in."),
        "{said}"
    );
    assert_eq!(
        std::fs::read_to_string(ran.home.path().join("audio")).unwrap(),
        "asked\n"
    );
}

/// In one plain line, with no word of a bug, nor of handing over your
/// browser's sign-in.
#[test]
fn a_site_that_will_not_play_a_video_is_said_plainly() {
    for (link, answer) in [
        (
            "https://www.instagram.com/reel/C1a2B3c4D5e/?igsh=abc",
            "Instagram only shows that video to people who are signed in, and Transclip doesn't sign in.",
        ),
        (
            "https://www.reddit.com/r/space/comments/1abcde/a_title/",
            "That video has been removed, or isn't there.",
        ),
        (
            "https://example.com/page",
            "Transclip can't find a video at that link.",
        ),
        (
            "https://x.com/NASA/status/999",
            "That link is a playlist. Give me a link to a single video.",
        ),
        (
            "https://www.tiktok.com/@nasa/live",
            "That's a live stream. Try again once it has finished.",
        ),
    ] {
        let ran = run(&[link]);
        assert_eq!(ran.out.status.code(), Some(1), "{link}");
        assert_eq!(ran.said(), format!("✗ {answer}\n"), "{link}");
        assert_eq!(ran.stdout(), "");
    }
}

/// What isn't a link isn't handed to yt-dlp to read as it likes.
#[test]
fn only_links_are_handed_to_yt_dlp() {
    for given in ["ytsearch:bridges", "file:///etc/passwd", "bridges"] {
        let ran = run(&[given]);
        assert_eq!(ran.out.status.code(), Some(1), "{given}");
        assert_eq!(
            ran.said(),
            "✗ There's no video link in that. Paste a link to one video.\n",
            "{given}"
        );
        assert_eq!(ran.asked(), "", "{given}");
    }
    // A link to a site Transclip names, written without "https://", is one.
    let ran = run(&["reddit.com/r/nasa/comments/2fghij/rockets/"]);
    assert_eq!(ran.out.status.code(), Some(0), "{}", ran.said());
    assert!(
        ran.asked()
            .contains("-- https://reddit.com/r/nasa/comments/2fghij/rockets/"),
        "{}",
        ran.asked()
    );
}

/// The report leaves out another site's video id and link as it does
/// YouTube's.
#[test]
fn the_report_leaves_out_another_sites_video() {
    let ran = run(&["https://www.tiktok.com/@nasa/video/999999999999"]);
    assert_eq!(ran.out.status.code(), Some(1));
    assert!(
        ran.said()
            .contains("[TikTok] 999999999999: Unable to extract")
    );
    let report = run_in(ran.home.path(), &["--report"]);
    let report = String::from_utf8(report.stdout).unwrap();
    assert!(
        report.contains("[TikTok] (id): Unable to extract"),
        "{report}"
    );
    assert!(report.contains("from (link) ((link));"), "{report}");
    assert!(!report.contains("999999999999"), "{report}");
    assert!(!report.to_lowercase().contains("tiktok.com"), "{report}");
}

/// Kept in History by yt-dlp's name for it, however it's linked to, and by
/// the address yt-dlp gives, apart from any other site's.
#[test]
fn history_knows_each_video_by_what_yt_dlp_calls_it() {
    let mut run = Run::new();
    common::stand_in(run.bin.path(), "yt-dlp", YT_DLP);
    run.begin(&[], &[]);
    run.welcome("1");
    run.send(ESC);
    run.ends();
    for link in [TIKTOK_SHORT, TIKTOK_SHARED, REDDIT] {
        let out = run_in(run.home.path(), &[link]);
        assert_eq!(out.status.code(), Some(0), "{link}: {}", said(&out));
        // What's written for scripts says nothing of it.
        assert!(!said(&out).contains("istory"), "{}", said(&out));
    }
    let db = Connection::open(history(&run)).unwrap();
    let mut rows = db
        .prepare("SELECT video_id, link FROM transcripts ORDER BY id")
        .unwrap();
    let rows: Vec<(String, String)> = rows
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let tiktok = ("tiktok 7106594312292453675".to_string(), TIKTOK.to_string());
    let reddit = ("reddit 2fghij".to_string(), REDDIT.to_string());
    assert_eq!(rows, [tiktok.clone(), tiktok, reddit]);

    // Recent has each video once, with where it's from.
    run.begin(&[], &[]);
    run.shows("Rockets on Reddit · Reddit");
    run.shows("Rockets on TikTok · TikTok");
    let now = common::screen(&run.written).join("\n");
    assert_eq!(now.matches("Rockets on TikTok").count(), 1, "{now}");
}

/// Where it's kept, on either system these run on.
fn history(run: &Run) -> std::path::PathBuf {
    let home = run.home.path();
    let folder = if cfg!(target_os = "macos") {
        home.join("Library/Application Support/transclip")
    } else {
        home.join("transclip")
    };
    folder.join("transclip.db")
}

impl Run {
    /// Paste a link and go.
    fn go(&mut self, link: &str) {
        self.paste(link);
        self.shows(link);
        self.send(ENTER);
    }

    /// How many times a site has been asked about a video.
    fn lookups(&self) -> usize {
        self.asked().lines().filter(|l| l.contains(" -J ")).count()
    }
}

/// On the home screen: the site is named while it's worked on and once it's
/// done. Pasting a video you have, however it's linked to, asks once it's
/// been looked up, and that lookup is all the asking there is.
#[test]
fn a_video_you_have_on_another_site_is_asked_about_once_looked_up() {
    let mut run = Run::new();
    common::stand_in(run.bin.path(), "yt-dlp", YT_DLP);
    run.begin(&[], &[]);
    run.welcome("1");
    run.go(TIKTOK_SHORT);
    run.shows("TikTok · nasa · 0:30");
    run.shows("TikTok's automatic transcript");
    run.shows("Hello from TikTok. It works.");
    run.shows("Esc  Back");
    run.send(ESC);
    run.home_again();
    run.shows("Rockets on TikTok · TikTok");
    assert_eq!(run.lookups(), 1);

    run.go(TIKTOK_SHARED);
    run.shows("You already have this one:");
    run.shows("3  Again, TikTok's automatic transcript");
    run.shows("fetched from TikTok");
    assert_eq!(run.lookups(), 2);
    // Again, the video's own captions: the lookup is used again.
    run.send("4");
    run.shows("Hello from TikTok. It works.");
    run.shows("Esc  Back");
    assert_eq!(run.lookups(), 2);
    run.send(ESC);
    run.shows("All 2 transcripts in History");
    let now = common::screen(&run.written).join("\n");
    assert_eq!(now.matches("Rockets on TikTok").count(), 1, "{now}");

    // 1 opens the saved one, with no more asking.
    run.go(TIKTOK);
    run.shows("You already have 2 of this one:");
    run.send(ENTER);
    run.shows("From your history: ");
    assert_eq!(run.lookups(), 3);
    run.send("q");
    assert_eq!(run.ends().0, Some(0));
    run.nothing_left(&[]);
}

/// `transclip <link>` asks too, once the video has been looked up, and the
/// lookup is all the asking there is.
#[test]
fn a_link_on_the_command_line_to_one_you_have_asks_once_looked_up() {
    let mut run = Run::new();
    common::stand_in(run.bin.path(), "yt-dlp", YT_DLP);
    run.begin(&[], &[]);
    run.welcome("1");
    run.send(ESC);
    run.ends();
    run.begin(&[], &[TIKTOK]);
    run.shows("Hello from TikTok. It works.");
    run.send("q");
    assert_eq!(run.ends().0, Some(0));
    assert_eq!(run.lookups(), 1);
    run.begin(&[], &[TIKTOK_SHORT]);
    run.shows("You already have this one:");
    assert_eq!(run.lookups(), 2);
    run.send("1");
    run.shows("From your history: ");
    run.send("q");
    assert_eq!(run.ends().0, Some(0));
    assert_eq!(run.lookups(), 2);
    run.nothing_left(&[]);
}

/// q while it's looked up first stops everything, as it does once the work
/// has begun.
#[test]
fn q_while_another_sites_video_is_looked_up_stops_everything() {
    let mut run = Run::new();
    common::stand_in(run.bin.path(), "yt-dlp", YT_DLP);
    run.begin(&[], &[]);
    run.welcome("1");
    run.go("https://www.reddit.com/r/slowlookup/comments/3klmno/");
    let pids = run.pids();
    run.shows("Looking up the video");
    run.send("q");
    let (code, written) = run.ends();
    assert_eq!(code, Some(130));
    common::run::restored(&written);
    run.nothing_left(&pids);
    let after = &written[written.rfind("\x1b[?1049l").unwrap()..];
    assert!(after.contains("Stopped."), "{after:?}");
}

/// Esc while another site's video is worked on: nothing is kept, and nothing
/// is left running or behind.
#[test]
fn esc_stops_another_sites_video() {
    let mut run = Run::new();
    common::stand_in(run.bin.path(), "yt-dlp", YT_DLP);
    run.begin(&[], &[]);
    run.welcome("2");
    run.go("https://www.tiktok.com/@slow/video/7000000000000000001");
    let pids = run.started();
    run.send(ESC);
    run.shows("Stopped. Nothing was kept from that video.");
    run.nothing_left(&pids);
    run.send(ESC);
    assert_eq!(run.ends().0, Some(0));
}

/// The same while it's looked up, before it can be told whether it's had.
#[test]
fn esc_stops_another_sites_video_while_it_is_looked_up() {
    let mut run = Run::new();
    common::stand_in(run.bin.path(), "yt-dlp", YT_DLP);
    run.begin(&[], &[]);
    run.welcome("1");
    run.go("https://www.reddit.com/r/slowlookup/comments/3klmno/");
    let pids = run.pids();
    run.shows("Looking up the video");
    run.send(ESC);
    run.shows("Stopped. Nothing was kept from that video.");
    run.nothing_left(&pids);
    run.send(ESC);
    assert_eq!(run.ends().0, Some(0));
}
