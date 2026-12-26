//! What --print and piped output promise (README, "In scripts"), run for real
//! with a stand-in yt-dlp: the transcript alone on standard output, byte for
//! byte what it has always been; errors on standard error; the same numbers
//! to end with; and no colours in either when it isn't a terminal.
#![cfg(unix)]

mod common;

use std::io::Read;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use common::{QUICK, RESTRICTED, Started, YT_DLP, assert_nothing_in, running};
use tempfile::TempDir;

/// With and without --print: standard output is piped, so neither opens the
/// full screen.
const WAYS: [&[&str]; 2] = [&[], &["--print"]];

const REPORT_IT: &str = "  If this looks like a bug, run transclip --report and paste it at https://github.com/Cjpowis/transclip/issues/new\n";

/// Transclip with everything it writes piped.
struct Piped {
    command: Command,
    home: TempDir,
    temp: TempDir,
    _bin: TempDir,
}

fn piped(args: &[&str]) -> Piped {
    let bin = tempfile::tempdir().unwrap();
    common::stand_in(bin.path(), "yt-dlp", YT_DLP);
    common::stand_in(bin.path(), "ffmpeg", common::FFMPEG);
    let home = tempfile::tempdir().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_transclip"));
    command
        .arg("--no-copy")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    common::surroundings(&mut command, bin.path(), home.path(), temp.path());
    Piped {
        command,
        home,
        temp,
        _bin: bin,
    }
}

impl Piped {
    fn run(&mut self) -> Output {
        let out = self.command.output().unwrap();
        self.keeps_its_promises(&out);
        out
    }

    /// The promises that hold however it went.
    fn keeps_its_promises(&self, out: &Output) {
        for written in [&out.stdout, &out.stderr] {
            let text = String::from_utf8_lossy(written);
            assert!(!text.contains('\x1b'), "an escape code: {text:?}");
            // Bars and spinners go back to the start of the line.
            assert!(!text.contains('\r'), "something moving: {text:?}");
        }
        assert_nothing_in(self.temp.path());
    }

    fn asked(&self) -> String {
        std::fs::read_to_string(self.home.path().join("asked")).unwrap_or_default()
    }
}

fn text(bytes: &[u8]) -> &str {
    std::str::from_utf8(bytes).unwrap()
}

/// What Transclip said on standard error. On some processors the speech
/// library says one line of its own as the program starts.
fn said(out: &Output) -> String {
    text(&out.stderr)
        .split_inclusive('\n')
        .filter(|line| !line.starts_with("onnxruntime cpuid_info warning"))
        .collect()
}

/// `args` with each of the `WAYS`.
fn each_way<'a>(args: &[&'a str]) -> Vec<Vec<&'a str>> {
    WAYS.iter().map(|way| [way, args].concat()).collect()
}

/// What 0.3.0 gives, to the byte.
#[test]
fn the_transcript_is_byte_for_byte_what_it_was() {
    let whole = format!("A quick video\n{QUICK}\n\nHello there.\n");
    let says = "✓ A quick video\n✓ Using the video's own captions (en)\n";
    for (options, want) in [
        (&[][..], whole.as_str()),
        (&["--text-only"], "Hello there.\n"),
        (&["--timestamps", "--text-only"], "[0:00] Hello there.\n"),
    ] {
        for args in each_way(&[options, &[QUICK]].concat()) {
            let out = piped(&args).run();
            assert_eq!(out.status.code(), Some(0), "{args:?}");
            assert_eq!(text(&out.stdout), want, "{args:?}");
            assert_eq!(said(&out), says, "{args:?}");
        }
    }
}

/// YouTube's own reasons are said plainly, with no word of a bug.
#[test]
fn restrictions_are_one_plain_line_on_standard_error() {
    for (id, answer) in RESTRICTED {
        let link = format!("https://youtu.be/{id}");
        for args in each_way(&[&link]) {
            let out = piped(&args).run();
            assert_eq!(out.status.code(), Some(1), "{args:?}");
            assert_eq!(text(&out.stdout), "", "{args:?}");
            assert_eq!(said(&out), format!("✗ {answer}\n"), "{args:?}");
        }
    }
}

/// So are links that aren't to a video, without asking YouTube.
#[test]
fn links_that_are_not_videos_are_answered_without_asking_youtube() {
    for (link, answer) in [
        (
            "https://www.youtube.com/results?search_query=bridges",
            "That's a YouTube search page, not a video. Paste a link to one video.",
        ),
        (
            "https://www.youtube.com/hashtag/bridges",
            "That's a hashtag page, not a video. Paste a link to one video.",
        ),
        (
            "https://www.youtube.com/post/UgkxAbCdEf",
            "That's a channel post, not a video. Paste a link to one video.",
        ),
        (
            "https://www.youtube.com/",
            "That's YouTube's home page, not a video. Paste a link to one video.",
        ),
        (
            "https://www.youtube.com/playlist?list=WL",
            "That's your Watch Later list, which YouTube only shows when you're signed in.",
        ),
        (
            "https://www.youtube.com/playlist?list=LL",
            "That's your Liked videos list, which YouTube only shows when you're signed in.",
        ),
        (
            "https://www.youtube.com/playlist?list=PLx0sYbCqOb8TBPRdmBHs5Iftvv9TPboYG",
            "That link is a playlist. Give me a link to a single video.",
        ),
    ] {
        for args in each_way(&[link]) {
            let mut run = piped(&args);
            let out = run.run();
            assert_eq!(out.status.code(), Some(1), "{args:?}");
            assert_eq!(text(&out.stdout), "", "{args:?}");
            assert_eq!(said(&out), format!("✗ {answer}\n"), "{args:?}");
            assert_eq!(run.asked(), "", "{args:?}");
        }
    }
}

/// Anything else keeps yt-dlp's words, the advice about updating it, and how
/// to report it.
#[test]
fn unexpected_failures_keep_everything_they_said() {
    let advice =
        "  Your yt-dlp is from 1 Jan 2026, and YouTube changes often. Try updating it: yt-dlp -U\n";
    for (id, words, advice) in [
        ("brokenvideo", "HTTP Error 429: Too Many Requests", ""),
        (
            "forbidden__",
            "Unable to download API page: HTTP Error 403: Forbidden",
            advice,
        ),
        // YouTube refusing us, though it says "unavailable" first.
        (
            "ratelimited",
            "Video unavailable. This content isn't available, try again later. The current session has been rate-limited by YouTube for up to an hour.",
            "",
        ),
        // A reason not known here, behind words that are.
        ("newreason__", "Video unavailable. Something new", ""),
        // Not playing it to yt-dlp, though it starts as a plain answer does.
        (
            "notthisapp_",
            "This video is not available on this app",
            advice,
        ),
    ] {
        let link = format!("https://youtu.be/{id}");
        for args in each_way(&[&link]) {
            let out = piped(&args).run();
            assert_eq!(out.status.code(), Some(1), "{args:?}");
            assert_eq!(text(&out.stdout), "", "{args:?}");
            assert_eq!(
                said(&out),
                format!(
                    "✗ yt-dlp couldn't read that link: [youtube] {id}: {words}\n{advice}{REPORT_IT}"
                ),
                "{args:?}"
            );
        }
    }
}

/// YouTube can also say so later on, when it's asked again after refusing.
#[test]
fn a_restriction_found_out_later_is_said_plainly_too() {
    let mut run = piped(&["--print", "-t", "https://youtu.be/turnsprivat"]);
    common::pretend_model(run.home.path());
    let out = run.run();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(text(&out.stdout), "");
    let said = said(&out);
    assert!(said.ends_with("✗ That video is private.\n"), "{said}");
    assert!(!said.contains("--report"), "{said}");
}

/// curl draws a moving bar for the speech model, but not into a pipe. What
/// went wrong is still said.
#[test]
fn the_speech_models_download_draws_no_bar_into_a_pipe() {
    let mut run = piped(&["--print", "-t", QUICK]);
    common::stand_in(
        run._bin.path(),
        "curl",
        r#"#!/bin/sh
case " $* " in
*" --progress-bar "*) printf '\r#### 10%%' >&2 ;;
esac
echo "curl: (22) The requested URL returned error: 404" >&2
printf 404
exit 22
"#,
    );
    let out = run.run();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(text(&out.stdout), "");
    let said = said(&out);
    for want in [
        "curl: (22) The requested URL returned error: 404\n",
        "✗ Couldn't download the model file tokenizer.model\n",
        REPORT_IT,
    ] {
        assert!(said.contains(want), "missing {want:?} in {said}");
    }
}

/// Older ways of linking to a video, which have always worked.
#[test]
fn older_links_to_a_video_still_work() {
    for link in [
        "https://m.youtube.com/#/watch?v=quickvideo_",
        "https://www.youtube.com/#v=quickvideo_",
        "https://www.youtube.com/?feature=x;v=quickvideo_",
    ] {
        let out = piped(&["--print", link]).run();
        assert_eq!(out.status.code(), Some(0), "{link}");
        assert_eq!(
            text(&out.stdout),
            format!("A quick video\n{link}\n\nHello there.\n")
        );
    }
}

#[test]
fn the_other_ways_to_end_are_what_they_were() {
    // No link, and nowhere to ask for one.
    for args in each_way(&[]) {
        let out = piped(&args).run();
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert_eq!(text(&out.stdout), "", "{args:?}");
        assert_eq!(
            said(&out),
            "✗ Give me a link to a video or podcast episode\n",
            "{args:?}"
        );
    }
    // An option it doesn't know.
    let out = piped(&["--no-such-option"]).run();
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(text(&out.stdout), "");
}

/// Stopped from outside half way, whether or not what it's running stops when
/// asked to.
#[test]
fn stopped_while_piped_it_ends_with_130_and_writes_nothing_out() {
    for id in ["slowvideo__", "stubborn___"] {
        let mut run = piped(&["--print", &format!("https://youtu.be/{id}")]);
        let mut program = Started::new(&mut run.command);
        let start = Instant::now();
        let pids = run.home.path().join("pids");
        while !std::fs::read_to_string(&pids).is_ok_and(|p| p.ends_with('\n')) {
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "never started fetching"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        // SAFETY: the program started above, not yet waited for.
        unsafe { libc::kill(program.program.id() as i32, libc::SIGTERM) };
        let status = program.ends();
        let mut out = Output {
            status,
            stdout: Vec::new(),
            stderr: Vec::new(),
        };
        let pipes = (program.program.stdout.take(), program.program.stderr.take());
        pipes.0.unwrap().read_to_end(&mut out.stdout).unwrap();
        pipes.1.unwrap().read_to_end(&mut out.stderr).unwrap();
        assert_eq!(out.status.code(), Some(130), "{id}");
        assert_eq!(text(&out.stdout), "", "{id}");
        run.keeps_its_promises(&out);
        for pid in std::fs::read_to_string(&pids).unwrap().split_whitespace() {
            assert!(!running(pid.parse().unwrap()), "{id} left {pid}");
        }
    }
}
