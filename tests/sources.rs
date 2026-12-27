//! Which of the three places the words come from, and what's said about it,
//! when YouTube's captions or automatic transcript fail to arrive, and when
//! YouTube doesn't say what language a video is in. Run for real, piped, with
//! a stand-in yt-dlp.
#![cfg(unix)]

mod common;

use std::process::{Command, Output, Stdio};

use common::assert_nothing_in;
use common::run::{ENTER, ESC, Run};
use tempfile::TempDir;

/// What it does goes by the video's id, then by its title in the saved
/// lookup. Every time it's run is noted in $HOME/asked, and how many times
/// captions, the automatic transcript and the audio were asked for in
/// $HOME/captions, $HOME/auto and $HOME/audio. The audio never arrives, so a
/// run that gets as far as listening ends there.
const YT_DLP: &str = r##"#!/bin/sh
echo "$*" >> "$HOME/asked"
case " $* " in
*" --version "*) echo 2026.01.01; exit ;;
*" -J "*)
  case " $* " in
  *capsflaky__*) echo '{"id":"capsflaky__","title":"Flaky captions","duration":60,"language":"en","subtitles":{"en":[]}}' ;;
  *capsdown___*) echo '{"id":"capsdown___","title":"Captions down","duration":60,"language":"en","subtitles":{"en":[]},"automatic_captions":{"en-orig":[]}}' ;;
  *caps429____*) echo '{"id":"caps429____","title":"Captions refused","duration":60,"language":"en","subtitles":{"en":[]}}' ;;
  *autoflaky__*) echo '{"id":"autoflaky__","title":"Flaky transcript","duration":60,"language":"en","automatic_captions":{"en-orig":[]}}' ;;
  *nolanguage_*) echo '{"id":"nolanguage_","title":"No language","duration":60}' ;;
  *englishonly*) echo '{"id":"englishonly","title":"English only","duration":60,"language":"en"}' ;;
  *capshangs2_*) echo '{"id":"capshangs2_","title":"Hangs the second time","duration":60,"language":"en","subtitles":{"en":[]},"automatic_captions":{"en-orig":[]}}' ;;
  *capsvttonly*) echo '{"id":"capsvttonly","title":"Only vtt","duration":60,"language":"en","subtitles":{"en":[]},"automatic_captions":{"en-orig":[]}}' ;;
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
title=$(cat "$about")
# How many times it has been asked for, this time included. Written beside
# the count and moved over it, so a test reading it as it changes never finds
# it empty.
tries() { n=$(($(cat "$HOME/$1" 2> /dev/null || echo 0) + 1)); echo $n > "$HOME/$1.new"; mv "$HOME/$1.new" "$HOME/$1"; echo $n; }
case "$out" in
*/captions.*)
  n=$(tries captions)
  case $title in
  *"Flaky captions"*)
    [ "$n" -gt 1 ] || { echo "ERROR: Unable to download video subtitles for 'en': <urlopen error timed out>" >&2; exit 1; } ;;
  *"Captions down"*)
    echo "ERROR: Unable to download video subtitles for 'en': <urlopen error timed out>" >&2; exit 1 ;;
  *"Captions refused"*)
    echo "ERROR: Unable to download video subtitles for 'en': HTTP Error 429: Too Many Requests" >&2; exit 1 ;;
  *"Hangs the second time"*)
    [ "$n" -gt 1 ] || { echo "ERROR: Unable to download video subtitles for 'en': <urlopen error timed out>" >&2; exit 1; }
    echo $$ > "$HOME/pids"; exec sleep 60 ;;
  *"Only vtt"*)
    echo 'WEBVTT' > "$dir/captions.en.vtt"; exit ;;
  esac
  echo '{"events":[{"tStartMs":0,"dDurationMs":900,"segs":[{"utf8":"Hello from the captions."}]}]}' > "$dir/captions.en.json3" ;;
*/auto.*)
  n=$(tries auto)
  case $title in
  *"Flaky transcript"*)
    [ "$n" -gt 1 ] || { echo "ERROR: Unable to download video subtitles for 'en-orig': HTTP Error 503: Service Unavailable" >&2; exit 1; } ;;
  esac
  echo '{"events":[{"tStartMs":0,"dDurationMs":900,"segs":[{"utf8":"Hello from the automatic transcript. It has full stops, so it is used. This is the third sentence of it, and that is all there is."}]}]}' > "$dir/auto.en-orig.json3" ;;
*)
  tries audio > /dev/null
  echo "ERROR: unable to download video data: HTTP Error 500: Internal Server Error" >&2
  exit 1 ;;
esac
"##;

const AUTO: &str = "Hello from the automatic transcript. It has full stops, so it is used. This is the third sentence of it, and that is all there is.\n";

const UNKNOWN_LANGUAGE: &str = "! YouTube doesn't say what language this video is in. The speech model on this Mac only understands English, so if the video isn't in English the transcript won't make sense\n";

/// A run of `transclip --print --text-only --no-copy` and `args`, piped, with
/// the speech model there already.
struct Ran {
    out: Output,
    home: TempDir,
}

fn run(args: &[&str]) -> Ran {
    let bin = tempfile::tempdir().unwrap();
    common::stand_in(bin.path(), "yt-dlp", YT_DLP);
    common::stand_in(bin.path(), "ffmpeg", common::FFMPEG);
    let home = tempfile::tempdir().unwrap();
    let temp = tempfile::tempdir().unwrap();
    common::pretend_model(home.path());
    let mut command = Command::new(env!("CARGO_BIN_EXE_transclip"));
    command
        .args(["--print", "--text-only", "--no-copy"])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    common::surroundings(&mut command, bin.path(), home.path(), temp.path());
    let out = command.output().unwrap();
    assert_nothing_in(temp.path());
    Ran { out, home }
}

/// How many times `what` (captions, auto or audio) was asked for, by a run
/// with `home`.
fn tries(home: &std::path::Path, what: &str) -> u32 {
    std::fs::read_to_string(home.join(what)).map_or(0, |n| n.trim().parse().unwrap())
}

impl Ran {
    fn tries(&self, what: &str) -> u32 {
        tries(self.home.path(), what)
    }

    fn stdout(&self) -> &str {
        std::str::from_utf8(&self.out.stdout).unwrap()
    }

    /// What Transclip said on standard error, without the speech library's
    /// own line on some processors.
    fn said(&self) -> String {
        std::str::from_utf8(&self.out.stderr)
            .unwrap()
            .split_inclusive('\n')
            .filter(|line| !line.starts_with("onnxruntime cpuid_info warning"))
            .collect()
    }
}

fn link(id: &str) -> String {
    format!("https://www.youtube.com/watch?v={id}")
}

/// A fetch that fails once is tried again, and then the captions are used.
#[test]
fn captions_that_fail_to_arrive_once_are_asked_for_again() {
    let ran = run(&[&link("capsflaky__")]);
    assert_eq!(ran.out.status.code(), Some(0), "{}", ran.said());
    assert_eq!(ran.stdout(), "Hello from the captions.\n");
    assert_eq!(
        ran.said(),
        "✓ Flaky captions\n\
         • Couldn't fetch the captions, trying once more\n\
         ✓ Using the video's own captions (en)\n"
    );
    assert_eq!(ran.tries("captions"), 2);
    assert_eq!(ran.tries("auto"), 0);
}

/// Twice is all: then the automatic transcript, and it says why.
#[test]
fn captions_that_fail_twice_fall_back_and_say_so() {
    let ran = run(&[&link("capsdown___")]);
    assert_eq!(ran.out.status.code(), Some(0), "{}", ran.said());
    assert_eq!(ran.stdout(), AUTO);
    assert_eq!(
        ran.said(),
        "✓ Captions down\n\
         • Couldn't fetch the captions, trying once more\n\
         ! Couldn't use the captions (Unable to download video subtitles for 'en': <urlopen error timed out>)\n\
         ✓ Using YouTube's automatic transcript\n"
    );
    assert_eq!(ran.tries("captions"), 2);
    assert_eq!(ran.tries("auto"), 1);
}

/// After a 429, asking again would only keep the limit going.
#[test]
fn captions_refused_for_coming_too_often_are_not_asked_for_again() {
    let ran = run(&[&link("caps429____")]);
    let said = ran.said();
    assert_eq!(ran.tries("captions"), 1, "{said}");
    assert!(!said.contains("trying once more"), "{said}");
    assert!(
        said.contains("! YouTube says captions were asked for too often (HTTP 429)"),
        "{said}"
    );
    // So it listens, and the stand-in's audio never arrives.
    assert_eq!(ran.tries("audio"), 1, "{said}");
    assert_eq!(ran.out.status.code(), Some(1), "{said}");
}

/// The automatic transcript is asked for again too.
#[test]
fn an_automatic_transcript_that_fails_to_arrive_once_is_asked_for_again() {
    let ran = run(&[&link("autoflaky__")]);
    assert_eq!(ran.out.status.code(), Some(0), "{}", ran.said());
    assert_eq!(ran.stdout(), AUTO);
    assert_eq!(
        ran.said(),
        "✓ Flaky transcript\n\
         • No usable captions with the video\n\
         • Couldn't fetch YouTube's automatic transcript, trying once more\n\
         ✓ Using YouTube's automatic transcript\n"
    );
    assert_eq!(ran.tries("auto"), 2);
    assert_eq!(ran.tries("audio"), 0);
}

/// The English-only model makes nonsense of another language, and with no
/// automatic transcript YouTube usually doesn't say which it is. So it says
/// so, before it starts listening.
#[test]
fn listening_to_a_video_in_an_unknown_language_is_warned_about_first() {
    let link = link("nolanguage_");
    for args in [&[][..], &["-t"]] {
        let ran = run(&[args, &[link.as_str()]].concat());
        let said = ran.said();
        assert_eq!(
            said.matches(UNKNOWN_LANGUAGE).count(),
            1,
            "{args:?}: {said}"
        );
        let lines: Vec<&str> = said.split_inclusive('\n').collect();
        let warned = lines.iter().position(|l| *l == UNKNOWN_LANGUAGE).unwrap();
        let failed = lines.iter().position(|l| l.starts_with('✗')).unwrap();
        assert!(warned < failed, "{args:?}: {said}");
        assert_eq!(ran.tries("audio"), 1, "{args:?}: {said}");
    }
}

/// On the full screen the transcript screen gives the warning, so it isn't
/// written over the screen while it works, nor said again once it closes.
/// (The stand-in's audio never arrives, so here it closes on that.)
#[test]
fn the_full_screen_leaves_the_unknown_language_warning_to_the_transcript_screen() {
    let mut run = Run::new();
    common::stand_in(run.bin.path(), "yt-dlp", YT_DLP);
    common::pretend_model(run.home.path());
    run.begin(&[], &[&link("nolanguage_")]);
    let (code, written) = run.ends();
    assert_eq!(tries(run.home.path(), "audio"), 1, "{written}");
    assert_eq!(code, Some(1), "{written}");
    assert!(!written.contains("YouTube doesn't say"), "{written}");
}

/// Opened again from History, one made by listening says so too, but only
/// when YouTube gave no language for its video.
#[test]
fn one_opened_from_history_is_warned_about_only_if_its_language_is_unknown() {
    let warning = "! YouTube didn't say the language; the model only understands English";
    for (language, warned) in [(None, true), (Some("en"), false)] {
        let mut run = Run::keeping(&[]);
        run.paste(common::QUICK);
        run.shows(common::QUICK);
        run.send(ENTER);
        run.shows("Hello there.");
        run.send(ESC);
        run.home_again();
        // As if it had been made by listening.
        let kept = if cfg!(target_os = "macos") {
            run.home
                .path()
                .join("Library/Application Support/transclip")
        } else {
            run.home.path().join("transclip")
        };
        rusqlite::Connection::open(kept.join("transclip.db"))
            .unwrap()
            .execute(
                "UPDATE transcripts SET source = 'this_computer', video_language = ?1",
                [language],
            )
            .unwrap();
        run.paste(common::QUICK);
        run.shows(common::QUICK);
        run.send(ENTER);
        run.shows("You already have this one:");
        run.send("1");
        run.shows("From your history");
        run.shows("Transcribed locally by Parakeet");
        let now = common::screen(&run.written).join("\n");
        assert_eq!(now.contains(warning), warned, "{language:?}:\n{now}");
        run.send("q");
        run.ends();
    }
}

/// Not when YouTube says it's English.
#[test]
fn listening_to_an_english_video_is_not_warned_about() {
    let link = link("englishonly");
    for args in [&[][..], &["-t"]] {
        let ran = run(&[args, &[link.as_str()]].concat());
        let said = ran.said();
        assert_eq!(ran.tries("audio"), 1, "{args:?}: {said}");
        assert!(!said.contains("language"), "{args:?}: {said}");
    }
}

/// yt-dlp worked but saved no json3 file (it fell back to another format):
/// asking again would only get the same answer, and count towards a 429.
#[test]
fn captions_that_arrive_in_the_wrong_format_are_not_asked_for_again() {
    let ran = run(&[&link("capsvttonly")]);
    assert_eq!(ran.out.status.code(), Some(0), "{}", ran.said());
    assert_eq!(ran.stdout(), AUTO);
    assert_eq!(
        ran.said(),
        "✓ Only vtt\n\
         ! Couldn't use the captions (no json3 captions were saved)\n\
         ✓ Using YouTube's automatic transcript\n"
    );
    assert_eq!(ran.tries("captions"), 1);
}

/// Esc while it waits to ask again stops it there: no second request, and
/// nothing left behind. From the home screen, where the program carries on
/// after Esc (started with a link, Esc ends the program).
#[test]
fn stopping_while_it_waits_to_ask_again_asks_no_more() {
    let mut run = Run::new();
    common::stand_in(run.bin.path(), "yt-dlp", YT_DLP);
    run.begin(&[], &[]);
    run.welcome("2");
    run.paste(&link("capsdown___"));
    run.send(ENTER);
    run.until("the first try failing", |r, _| {
        tries(r.home.path(), "captions") == 1
    });
    run.send(ESC);
    run.shows("Stopped. Nothing was kept from that video.");
    // Longer than the wait was, in case it carries on regardless.
    std::thread::sleep(std::time::Duration::from_secs(4));
    assert_eq!(tries(run.home.path(), "captions"), 1);
    assert_eq!(tries(run.home.path(), "auto"), 0);
    run.nothing_left(&[]);
    run.send(ESC);
    assert_eq!(run.ends().0, Some(0));
}

/// Stopped while it asks for the captions the second time, a run keeps and
/// shows nothing: no transcript printed, nothing copied or saved, nothing in
/// the history, and nothing more asked of YouTube. (The audit's B1, at the
/// second try.)
#[test]
fn stopped_during_the_second_try_it_keeps_and_shows_nothing() {
    // A history kept, and the stand-ins in place.
    let mut run = Run::keeping(&[]);
    run.send(ESC);
    run.ends();
    common::stand_in(run.bin.path(), "yt-dlp", YT_DLP);
    let saves = tempfile::tempdir().unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_transclip"));
    command
        .args(["--print", "--save"])
        .arg(saves.path())
        .arg(link("capshangs2_"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    common::surroundings(
        &mut command,
        run.bin.path(),
        run.home.path(),
        run.temp.path(),
    );
    let mut program = command.spawn().unwrap();
    let home = run.home.path();
    let start = std::time::Instant::now();
    while !(tries(home, "captions") == 2 && home.join("pids").exists()) {
        assert!(
            start.elapsed().as_secs() < 20,
            "never got to the second try"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    // As Ctrl-C does.
    unsafe { libc::kill(program.id() as i32, libc::SIGINT) };
    let start = std::time::Instant::now();
    let status = loop {
        if let Some(status) = program.try_wait().unwrap() {
            break status;
        }
        assert!(start.elapsed().as_secs() < 10, "didn't end");
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    let mut printed = String::new();
    std::io::Read::read_to_string(&mut program.stdout.take().unwrap(), &mut printed).unwrap();
    let db = home.join(if cfg!(target_os = "macos") {
        "Library/Application Support/transclip/transclip.db"
    } else {
        "transclip/transclip.db"
    });
    let kept: i64 = rusqlite::Connection::open(db)
        .unwrap()
        .query_row("SELECT count(*) FROM transcripts", [], |r| r.get(0))
        .unwrap();
    // Every way it could show, so a failure names them all.
    let mut shown = Vec::new();
    if status.code() != Some(130) {
        shown.push(format!("ended {:?}, not 130", status.code()));
    }
    if !printed.is_empty() {
        shown.push(format!("printed {} bytes", printed.len()));
    }
    if home.join("pbcopy").exists() {
        shown.push("copied".to_string());
    }
    if !common::files_in(saves.path()).is_empty() {
        shown.push("saved to a file".to_string());
    }
    if kept != 0 {
        shown.push(format!("{kept} kept in the history"));
    }
    if tries(home, "captions") != 2 || tries(home, "auto") != 0 {
        shown.push("asked YouTube for more".to_string());
    }
    assert!(shown.is_empty(), "after Ctrl-C it {}", shown.join(", "));
    assert_nothing_in(run.temp.path());
}
