//! What Transclip does with the programs it starts (yt-dlp, ffmpeg, curl):
//! nothing after a stop (audit B1), never in the folder you're in (B3), their
//! error text without control codes (C1), and ffmpeg's absence said before
//! the long downloads (C13). Run for real, with stand-ins.
#![cfg(unix)]

mod common;

use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use common::run::{ESC, Run};
use common::{assert_nothing_in, running};
use tempfile::TempDir;

/// What it does goes by the video's id (its title, in the downloads). Each
/// time it runs is noted in $HOME/asked, and the folder it runs in in
/// $HOME/cwd. "slowcaption" and "finishesnow" have captions and an
/// automatic transcript. The captions of the first take for ever (until
/// stopped); those of the second arrive after this program has been told to
/// stop. "onlyaudio__" has neither, so it needs the speech model and ffmpeg.
const YT_DLP: &str = r#"#!/bin/sh
echo "$*" >> "$HOME/asked"
pwd -P >> "$HOME/cwd"
case " $* " in
*" --version "*) echo 2026.01.01; exit ;;
*" -J "*)
  case " $* " in
  *escapecode*)
    printf 'ERROR: [generic] Unable to download webpage: HTTP Error 404: Not\033]0;SET BY THE SERVER\007 Found\033[2J\n' >&2
    exit 1 ;;
  *slowcaption*) echo '{"id":"slowcaption","title":"A slow one","duration":60,"language":"en","subtitles":{"en":[]},"automatic_captions":{"en-orig":[]}}' ;;
  *finishesnow*) echo '{"id":"finishesnow","title":"Finishes anyway","duration":60,"language":"en","subtitles":{"en":[]},"automatic_captions":{"en-orig":[]}}' ;;
  *onlyaudio__*) echo '{"id":"onlyaudio__","title":"Only audio","duration":60,"language":"en"}' ;;
  *interrupted*) echo '{"id":"interrupted","title":"Interrupted","duration":60,"language":"en","subtitles":{"en":[]},"automatic_captions":{"en-orig":[]}}' ;;
  *failsplain_*) echo '{"id":"failsplain_","title":"Fails plainly","duration":60,"language":"en","subtitles":{"en":[]},"automatic_captions":{"en-orig":[]}}' ;;
  *diesfirst__*) echo '{"id":"diesfirst__","title":"Dies first","duration":60,"language":"en","subtitles":{"en":[]},"automatic_captions":{"en-orig":[]}}' ;;
  *bigcaptions*) echo '{"id":"bigcaptions","title":"Big captions","duration":60,"language":"en","subtitles":{"en":[]}}' ;;
  *) echo '{"id":"quickvideo_","title":"A quick video","duration":60,"language":"en","subtitles":{"en":[]}}' ;;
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
words() { echo "{\"events\":[{\"tStartMs\":0,\"dDurationMs\":900,\"segs\":[{\"utf8\":\"$1\"}]}]}"; }
case "$out $(cat "$about")" in
*/auto.*)
  words "This is the automatic transcript of the video. It has enough words in it, with full stops, to be used as it is here." > "$dir/auto.en-orig.json3" ;;
*/captions.*"A slow one"*) echo "$$" > "$HOME/pids"; exec sleep 60 ;;
*/captions.*"Interrupted"*)
  ( sleep 0.3; kill -TERM "$PPID" ) < /dev/null > /dev/null 2>&1 &
  echo "ERROR: Interrupted by user" >&2
  exit 1 ;;
*/captions.*"Fails plainly"*)
  echo "ERROR: Unable to download video subtitles for 'en': HTTP Error 404: Not Found" >&2
  exit 1 ;;
*/captions.*"Dies first"*)
  ( sleep 0.3; kill -TERM "$PPID" ) < /dev/null > /dev/null 2>&1 &
  kill -INT $$ ;;
*/captions.*"Big captions"*)
  words "$(yes 'Hello there.' | head -n 10000 | tr '\n' ' ')" > "$dir/captions.en.json3" ;;
*/captions.*"Finishes anyway"*)
  trap '' INT TERM HUP
  kill -TERM "$PPID"
  sleep 0.25
  words "From the captions." > "$dir/captions.en.json3" ;;
*/captions.*) words "Hello there." > "$dir/captions.en.json3"; : > "$HOME/captions_at" ;;
*/audio.*) echo asked >> "$HOME/audio"; exit 1 ;;
esac
"#;

/// Notes each copy in $HOME/pbcopy, leaving this computer's clipboard alone.
const PBCOPY: &str = "#!/bin/sh\ncat >> \"$HOME/pbcopy\"\n";

/// Transclip with its output piped, copying on unless `--no-copy` is given.
/// In a session of its own (see `run_until`), with no terminal, so a copy
/// can't reach the terminal the tests are run from.
struct Piped {
    command: Command,
    home: TempDir,
    temp: TempDir,
    bin: TempDir,
}

fn piped(args: &[&str]) -> Piped {
    let bin = tempfile::tempdir().unwrap();
    common::stand_in(bin.path(), "yt-dlp", YT_DLP);
    common::stand_in(bin.path(), "pbcopy", PBCOPY);
    let home = tempfile::tempdir().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_transclip"));
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    common::surroundings(&mut command, bin.path(), home.path(), temp.path());
    Piped {
        command,
        home,
        temp,
        bin,
    }
}

impl Piped {
    fn file(&self, name: &str) -> String {
        std::fs::read_to_string(self.home.path().join(name)).unwrap_or_default()
    }

    /// Run it, sending SIGTERM once `ready` says so (if it does), and read
    /// what it wrote.
    fn run_until(&mut self, ready: impl Fn(&Path) -> bool) -> Output {
        // A session of its own has no terminal, and is a group of its own,
        // which `Ends` stops whatever happens to the test.
        no_terminal(&mut self.command);
        let mut program = Ends(self.command.spawn().unwrap());
        let child = &mut program.0;
        let start = Instant::now();
        let mut sent = false;
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if !sent && ready(self.home.path()) {
                // SAFETY: the program started above, not yet waited for.
                unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
                sent = true;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "didn't end");
            std::thread::sleep(Duration::from_millis(20));
        };
        // Nothing it started is still running once it has ended.
        for pid in self.file("pids").split_whitespace() {
            assert!(!running(pid.parse().unwrap()), "{pid} still runs");
        }
        // SAFETY: the group named after the program, which has ended.
        unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
        let mut out = Output {
            status,
            stdout: Vec::new(),
            stderr: Vec::new(),
        };
        child
            .stdout
            .take()
            .unwrap()
            .read_to_end(&mut out.stdout)
            .unwrap();
        child
            .stderr
            .take()
            .unwrap()
            .read_to_end(&mut out.stderr)
            .unwrap();
        out
    }

    fn run(&mut self) -> Output {
        self.run_until(|_| false)
    }
}

/// A session of its own: no terminal, so a copy can't reach the one the tests
/// are run from, and a group of its own, which `Ends` can stop.
fn no_terminal(command: &mut Command) {
    // SAFETY: only an async-signal-safe call, between fork and exec.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

/// What a program writes, read on a thread of its own, so a test waiting for
/// it gives up after a while instead of waiting for ever (CodeRabbit, on
/// #32). Giving up ends the test, and `Ends` the program.
struct Reader {
    chunks: std::sync::mpsc::Receiver<Vec<u8>>,
    got: std::cell::RefCell<Vec<u8>>,
}

impl Reader {
    fn new(mut from: impl Read + Send + 'static) -> Reader {
        let (send, chunks) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut chunk = [0u8; 4096];
            while let Ok(n @ 1..) = from.read(&mut chunk) {
                if send.send(chunk[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        Reader {
            chunks,
            got: Default::default(),
        }
    }

    /// Wait until `words` have been written.
    fn until(&self, words: &str, limit: Duration) {
        let end = Instant::now() + limit;
        while !String::from_utf8_lossy(&self.got.borrow()).contains(words) {
            match self
                .chunks
                .recv_timeout(end.saturating_duration_since(Instant::now()))
            {
                Ok(chunk) => self.got.borrow_mut().extend(chunk),
                Err(e) => panic!("never wrote {words:?} ({e})"),
            }
        }
    }

    /// All of it, once the program has closed it.
    fn to_end(&self, limit: Duration) -> Vec<u8> {
        let end = Instant::now() + limit;
        loop {
            match self
                .chunks
                .recv_timeout(end.saturating_duration_since(Instant::now()))
            {
                Ok(chunk) => self.got.borrow_mut().extend(chunk),
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    return self.got.borrow().clone();
                }
                Err(e) => panic!("still writing ({e})"),
            }
        }
    }
}

/// Wait for a program to end, but not for ever.
fn ends_within(child: &mut std::process::Child, limit: Duration) -> std::process::ExitStatus {
    let end = Instant::now() + limit;
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        assert!(Instant::now() < end, "didn't end");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A program started by `run_until`: it and all it started are ended when
/// this goes, however the test ends.
struct Ends(std::process::Child);

impl Drop for Ends {
    fn drop(&mut self) {
        // SAFETY: the group is named after the program, which leads it.
        unsafe { libc::kill(-(self.0.id() as i32), libc::SIGKILL) };
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn fetching_started(home: &Path) -> bool {
    std::fs::read_to_string(home.join("pids")).is_ok_and(|p| p.ends_with('\n'))
}

/// Audit B1. Stopped while the captions are fetched: the helper dies, and
/// the work used to take that as "no captions" and carry on to the automatic
/// transcript, which it then copied and printed before the program ended.
#[test]
fn a_stopped_run_copies_and_prints_nothing_and_asks_for_nothing_more() {
    for args in [&["--print"][..], &[]] {
        let link = "https://www.youtube.com/watch?v=slowcaption";
        let mut run = piped(&[args, &[link]].concat());
        let out = run.run_until(fetching_started);
        let said = text(&out.stderr);
        assert_eq!(out.status.code(), Some(130), "{args:?} {said}");
        assert_eq!(text(&out.stdout), "", "{args:?}");
        assert_eq!(run.file("pbcopy"), "", "copied after the stop, {args:?}");
        for not_after_a_stop in [
            "Couldn't use the captions",
            "automatic transcript",
            "Copied",
            "Couldn't copy",
        ] {
            assert!(!said.contains(not_after_a_stop), "{args:?} said {said:?}");
        }
        // Looked up, then the captions: nothing started after the stop.
        assert_eq!(
            run.file("asked").lines().count(),
            2,
            "{}",
            run.file("asked")
        );
        assert_nothing_in(run.temp.path());
    }
}

/// Audit B1, the race: the captions arrive just after the stop was accepted,
/// with nothing to tell the work that its helper was stopped. They're not
/// used for anything.
#[test]
fn what_arrives_after_a_stop_is_neither_copied_nor_printed() {
    let mut run = piped(&["--print", "https://www.youtube.com/watch?v=finishesnow"]);
    let out = run.run();
    let said = text(&out.stderr);
    assert_eq!(out.status.code(), Some(130), "{said}");
    assert_eq!(text(&out.stdout), "");
    assert_eq!(run.file("pbcopy"), "");
    assert!(!said.contains("Using the video's own captions"), "{said:?}");
    assert_eq!(
        run.file("asked").lines().count(),
        2,
        "{}",
        run.file("asked")
    );
}

/// Audit B1, the race at the keyboard: Ctrl-C (or, on Windows, closing the
/// window) reaches every program in the terminal at once, and the helper can
/// end before Transclip has taken the stop. Its ending that way isn't taken
/// for "this source failed".
#[test]
fn a_helper_ended_by_the_stop_before_transclip_is_not_taken_for_a_failure() {
    let mut run = piped(&["--print", "https://youtu.be/diesfirst__"]);
    let out = run.run();
    let said = text(&out.stderr);
    assert_eq!(out.status.code(), Some(130), "{said}");
    assert_eq!(text(&out.stdout), "");
    assert_eq!(run.file("pbcopy"), "");
    assert!(!said.contains("Couldn't use the captions"), "{said:?}");
    assert_eq!(
        run.file("asked").lines().count(),
        2,
        "{}",
        run.file("asked")
    );
}

/// Audit B1 and History: a stop while a save to the History file waits for
/// another program keeps nothing afterwards. The first try (under way when
/// the stop came) gives up as the file is still busy; the retry at the end
/// isn't started, though the file is free by then.
///
/// Not run with the rest (`cargo test -- --ignored` runs it): it needs
/// SQLite's one-second wait for the file to take about a second. On the CI
/// runner it took over 1.6 s (stop sent at 310 ms, file freed at 1643 ms,
/// ended at 2279 ms), so the first try, under way before the stop, was the
/// one that saved, which is right but can't be told from a retry.
#[test]
#[ignore = "timing: needs SQLite's 1 s busy wait to take about 1 s; run with --ignored"]
fn a_stop_while_a_history_save_waits_keeps_nothing_afterwards() {
    // The stop has to come while the first try waits for the file (a
    // second). A run on a machine too busy to see the transcript in time
    // doesn't count, and is tried again.
    for _ in 0..3 {
        if let Some((kept, how)) = stopped_while_a_save_waits() {
            assert_eq!(kept, 0, "kept after the stop: {how}");
            return;
        }
    }
    panic!("never stopped it in time, during the save");
}

/// The same with the file busy until Transclip has gone: the stop isn't held
/// up for long by a save that can't be made (it waits two seconds at most for
/// one under way), and nothing is kept. Not a matter of timing, so run with
/// the rest.
#[test]
fn a_stop_while_the_history_file_stays_busy_ends_and_keeps_nothing() {
    let mut run = Run::keeping(&[]);
    run.send(ESC);
    assert_eq!(run.ends().0, Some(0));
    let file = if cfg!(target_os = "macos") {
        run.home
            .path()
            .join("Library/Application Support/transclip")
    } else {
        run.home.path().join("transclip")
    }
    .join("transclip.db");
    let other = rusqlite::Connection::open(&file).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_transclip"));
    command
        .args(["--print", "--no-copy", common::QUICK])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    common::surroundings(
        &mut command,
        run.bin.path(),
        run.home.path(),
        run.temp.path(),
    );
    no_terminal(&mut command);
    let mut program = Ends(command.spawn().unwrap());
    let child = &mut program.0;
    let stdout = Reader::new(child.stdout.take().unwrap());
    stdout.until("Hello there.", Duration::from_secs(20));
    std::thread::sleep(Duration::from_millis(300));
    // SAFETY: the program started above, not yet waited for.
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    let sent = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        assert!(sent.elapsed() < Duration::from_secs(10), "the stop hung");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(status.code(), Some(130));
    other.execute_batch("ROLLBACK").unwrap();
    let kept: i64 = other
        .query_row("SELECT count(*) FROM transcripts", [], |r| r.get(0))
        .unwrap();
    assert_eq!(kept, 0);
}

/// One go: the number kept and how the go went, or None if the stop went
/// too late to be during the first try.
fn stopped_while_a_save_waits() -> Option<(i64, String)> {
    let mut run = Run::keeping(&[]);
    run.send(ESC);
    assert_eq!(run.ends().0, Some(0));
    // This file's stand-in, which notes when the captions are written.
    common::stand_in(run.bin.path(), "yt-dlp", YT_DLP);
    let file = if cfg!(target_os = "macos") {
        run.home
            .path()
            .join("Library/Application Support/transclip")
    } else {
        run.home.path().join("transclip")
    }
    .join("transclip.db");
    let other = rusqlite::Connection::open(&file).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();

    let mut command = Command::new(env!("CARGO_BIN_EXE_transclip"));
    command
        .args(["--print", "--no-copy", common::QUICK])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    common::surroundings(
        &mut command,
        run.bin.path(),
        run.home.path(),
        run.temp.path(),
    );
    no_terminal(&mut command);
    let mut program = Ends(command.spawn().unwrap());
    let child = &mut program.0;
    // Printed before it's kept: from here the save waits for the file.
    let stdout = Reader::new(child.stdout.take().unwrap());
    stdout.until("Hello there.", Duration::from_secs(20));
    let made = std::fs::metadata(run.home.path().join("captions_at"))
        .and_then(|m| m.modified())
        .unwrap();
    let since = |what: &str, at: std::time::SystemTime| {
        let ms = at.duration_since(made).unwrap_or_default().as_millis();
        format!("{what} {ms} ms")
    };
    let seen = std::time::SystemTime::now();
    // Once the save has begun (it opens the file first), and well inside its
    // second.
    std::thread::sleep(Duration::from_millis(300));
    // SAFETY: the program started above, not yet waited for.
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    let sent = std::time::SystemTime::now();
    // Free once the first try has given up (it waits a second).
    std::thread::sleep(Duration::from_millis(1200));
    other.execute_batch("ROLLBACK").unwrap();
    let freed = std::time::SystemTime::now();
    let status = ends_within(child, Duration::from_secs(15));
    let ended = std::time::SystemTime::now();
    let mut said = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut said)
        .unwrap();
    assert_eq!(status.code(), Some(130), "{said}");
    let kept: i64 = other
        .query_row("SELECT count(*) FROM transcripts", [], |r| r.get(0))
        .unwrap();
    let how = [
        since("after the captions were made: seen", seen),
        since("stop sent", sent),
        since("file freed", freed),
        since("ended", ended),
        format!("said {said:?}"),
    ]
    .join(", ");
    let in_time = sent.duration_since(made).unwrap_or_default() < Duration::from_millis(800);
    in_time.then_some((kept, how))
}

/// The same when yt-dlp catches the Ctrl-C itself: it says "Interrupted by
/// user" and ends as if it failed (CodeRabbit, on #32).
#[test]
fn yt_dlp_saying_it_was_interrupted_is_not_taken_for_a_failure() {
    let mut run = piped(&["--print", "https://youtu.be/interrupted"]);
    let out = run.run();
    let said = text(&out.stderr);
    assert_eq!(out.status.code(), Some(130), "{said}");
    assert_eq!(text(&out.stdout), "");
    assert!(!said.contains("Couldn't use the captions"), "{said:?}");
    assert_eq!(
        run.file("asked").lines().count(),
        2,
        "{}",
        run.file("asked")
    );
}

/// But yt-dlp failing in an ordinary way still means the next source.
#[test]
fn yt_dlp_failing_plainly_still_means_the_next_source() {
    let mut run = piped(&["--print", "--no-copy", "https://youtu.be/failsplain_"]);
    let out = run.run();
    let said = text(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{said}");
    assert!(said.contains("Couldn't use the captions"), "{said:?}");
    assert!(text(&out.stdout).contains("This is the automatic transcript"));
}

/// The helpers run from "/", so a folder given as a relative path is made
/// whole first, from where Transclip was started (CodeRabbit, on #32).
#[test]
fn a_relative_folder_for_the_model_is_the_one_it_was_started_in() {
    let here = tempfile::tempdir().unwrap();
    let mut run = piped(&["--fetch-model-into", "models"]);
    common::stand_in(
        run.bin.path(),
        "curl",
        "#!/bin/sh\nprev=\nfor a; do [ \"$prev\" = -o ] && echo \"$a\" >> \"$HOME/curl-o\"; prev=$a; done\nprintf 404\nexit 22\n",
    );
    run.command.current_dir(here.path());
    run.run();
    let wrote = run.file("curl-o");
    assert!(!wrote.is_empty(), "curl wasn't asked");
    let here = here.path().canonicalize().unwrap();
    for file in wrote.lines() {
        let file = Path::new(file);
        assert!(file.is_absolute(), "{}", file.display());
        let folder = file.parent().unwrap().canonicalize().unwrap();
        assert!(folder.starts_with(&here), "{}", file.display());
    }
}

/// That wait is only for a helper stopped from outside. Esc on the live
/// screen stops the helper too, and goes back to the home screen at once.
#[test]
fn going_back_with_esc_is_as_quick_as_ever() {
    let mut run = Run::start(&[]);
    run.home_again();
    run.paste("https://youtu.be/slowvideo__");
    run.send("\r");
    let start = Instant::now();
    while !fetching_started(run.home.path()) {
        assert!(start.elapsed() < Duration::from_secs(20), "never fetched");
        run.read();
        std::thread::sleep(Duration::from_millis(20));
    }
    let asked = Instant::now();
    run.send(ESC);
    run.shows("Stopped. Nothing was kept from that video.");
    let took = asked.elapsed();
    assert!(took < Duration::from_millis(800), "Esc took {took:?}");
    run.send(ESC);
    assert_eq!(run.ends().0, Some(0));
}

/// Audit B1, the race the other way: the stop comes once the copy has begun.
/// The copy is let finish (half of one would be worse, and it can't be taken
/// back), and nothing comes after it: not the transcript printed.
#[cfg(target_os = "macos")]
#[test]
fn a_copy_under_way_when_stopped_is_finished_and_nothing_follows() {
    let mut run = piped(&["--print", "https://youtu.be/quickvideo_"]);
    common::stand_in(
        run.bin.path(),
        "pbcopy",
        "#!/bin/sh\ntrap '' INT TERM HUP\nkill -TERM \"$PPID\"\nsleep 0.5\ncat >> \"$HOME/pbcopy\"\n",
    );
    let out = run.run();
    let said = text(&out.stderr);
    assert_eq!(out.status.code(), Some(130), "{said}");
    assert_eq!(text(&out.stdout), "", "printed after the stop");
    assert_eq!(
        run.file("pbcopy"),
        "A quick video\nhttps://youtu.be/quickvideo_\n\nHello there."
    );
    assert!(!said.contains("Copied"), "{said:?}");
}

/// Audit B1: a transcript being printed when the stop comes is printed whole,
/// not cut off half way. It's longer than a pipe holds, so it's still being
/// written when the stop arrives, and only finished once it's read.
#[test]
fn a_transcript_being_printed_when_stopped_is_printed_whole() {
    let link = "https://youtu.be/bigcaptions";
    let mut whole = piped(&["--print", "--no-copy", link]);
    no_terminal(&mut whole.command);
    let whole = whole.command.output().unwrap();
    assert_eq!(whole.status.code(), Some(0), "{}", text(&whole.stderr));
    assert!(whole.stdout.len() > 100_000, "{}", whole.stdout.len());

    let mut run = piped(&["--print", "--no-copy", link]);
    no_terminal(&mut run.command);
    let mut program = Ends(run.command.spawn().unwrap());
    let child = &mut program.0;
    let mut stderr = child.stderr.take().unwrap();
    let said = std::thread::spawn(move || {
        let mut said = Vec::new();
        stderr.read_to_end(&mut said).unwrap();
        said
    });
    // The captions are in, so the transcript is being printed, and with
    // nothing reading it, it's stuck half way.
    let start = Instant::now();
    let pending = run.home.path().join("asked");
    while std::fs::read_to_string(&pending).map_or(0, |a| a.lines().count()) < 2 {
        assert!(start.elapsed() < Duration::from_secs(20), "never fetched");
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_secs(1));
    assert!(
        matches!(child.try_wait(), Ok(None)),
        "it didn't wait to be read"
    );
    // SAFETY: the program started above, not yet waited for.
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    std::thread::sleep(Duration::from_millis(500));
    // Read only now, so it was still being written when the stop came.
    let printed = Reader::new(child.stdout.take().unwrap()).to_end(Duration::from_secs(15));
    let status = ends_within(child, Duration::from_secs(15));
    let said = text(&said.join().unwrap());
    assert_eq!(status.code(), Some(130), "{said}");
    assert_eq!(printed.len(), whole.stdout.len(), "cut off: {said}");
    assert!(printed == whole.stdout);
}

/// Audit B1 on the full screen: stopped from outside (SIGTERM) with `--save`,
/// nothing is saved.
#[test]
fn a_run_stopped_on_the_full_screen_saves_nothing() {
    let mut run = Run::new();
    common::stand_in(run.bin.path(), "yt-dlp", YT_DLP);
    let saves = tempfile::tempdir().unwrap();
    let folder = saves.path().to_str().unwrap();
    run.begin(
        &[],
        &[
            "--save",
            folder,
            "https://www.youtube.com/watch?v=slowcaption",
        ],
    );
    let start = Instant::now();
    while !fetching_started(run.home.path()) {
        assert!(start.elapsed() < Duration::from_secs(20), "never fetched");
        run.read();
        std::thread::sleep(Duration::from_millis(20));
    }
    // SAFETY: the program started above, not yet waited for.
    unsafe { libc::kill(run.program().id() as i32, libc::SIGTERM) };
    let (code, _) = run.ends();
    assert_eq!(code, Some(130));
    assert_nothing_in(saves.path());
    assert_eq!(run.asked().lines().count(), 2, "{}", run.asked());
}

/// Audit B3. yt-dlp reads a yt-dlp.conf in the folder it runs in, so it
/// doesn't run in the folder Transclip was started from, which may be
/// anyone's (an unpacked download, say), but in one nobody else can write to.
#[test]
fn the_programs_it_starts_run_in_a_folder_nobody_else_can_write_to() {
    let here = tempfile::tempdir().unwrap();
    std::fs::write(here.path().join("yt-dlp.conf"), "--version\n").unwrap();
    let mut run = piped(&["--print", "--no-copy", "https://youtu.be/quickvideo_"]);
    run.command.current_dir(here.path());
    let out = run.run();
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(
        text(&out.stdout),
        "A quick video\nhttps://youtu.be/quickvideo_\n\nHello there.\n"
    );
    let folders = run.file("cwd");
    assert_eq!(folders.lines().count(), 2, "{folders}");
    assert!(folders.lines().all(|f| f == "/"), "{folders}");
}

/// Audit C1. An error from yt-dlp can carry text from a web server, and an
/// escape code in it could set the terminal's title or clear the screen.
#[test]
fn control_codes_in_a_programs_error_are_left_out() {
    let mut run = piped(&["--print", "--no-copy", "https://youtu.be/escapecode_"]);
    let out = run.run();
    let said = text(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(said.contains("HTTP Error 404: Not"), "{said:?}");
    assert!(said.contains("Found"), "{said:?}");
    assert!(!said.contains(['\x1b', '\x07']), "{said:?}");
}

/// Audit C13. Without ffmpeg the audio can't be turned into what the speech
/// model hears, so that's said first, before 650 MB of model and then the
/// audio are downloaded for nothing.
#[test]
fn a_missing_ffmpeg_is_said_before_anything_is_downloaded() {
    let mut run = piped(&["--print", "--no-copy", "https://youtu.be/onlyaudio__"]);
    common::stand_in(
        run.bin.path(),
        "curl",
        "#!/bin/sh\necho asked >> \"$HOME/curl\"\nprintf 404\nexit 22\n",
    );
    // Only what the stand-ins need, so wherever ffmpeg is on this computer,
    // it isn't found.
    let tools = tempfile::tempdir().unwrap();
    for tool in ["cat", "dirname", "sleep"] {
        let found = ["/bin", "/usr/bin"]
            .iter()
            .map(|dir| Path::new(dir).join(tool))
            .find(|p| p.exists())
            .unwrap();
        std::os::unix::fs::symlink(found, tools.path().join(tool)).unwrap();
    }
    let only = format!("{}:{}", run.bin.path().display(), tools.path().display());
    run.command.env("PATH", only);
    let out = run.run();
    let said = text(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(said.contains("ffmpeg isn't on your PATH"), "{said:?}");
    assert_eq!(run.file("curl"), "", "the model was downloaded: {said}");
    assert_eq!(run.file("audio"), "", "the audio was downloaded: {said}");
}

/// Audit C3. `--delete-model` deletes the models an older version kept under
/// its old name, and nothing else that's in that folder.
#[cfg(target_os = "macos")]
#[test]
fn deleting_the_model_leaves_what_else_is_in_the_old_folder() {
    let home = tempfile::tempdir().unwrap();
    let support = home.path().join("Library/Application Support");
    let old = support.join("yt-transcribe");
    let models = old.join("models");
    let theirs = [
        old.join("another-programs-data.txt"),
        models.join("some-other-thing/keep.txt"),
    ];
    let ours = [
        models.join("parakeet-unified-en-0.6b-int8/encoder.onnx"),
        models.join("parakeet-tdt-0.6b-v3-int8/encoder.onnx"),
        support.join("transclip/models/parakeet-unified-en-0.6b-int8/encoder.onnx"),
    ];
    for file in theirs.iter().chain(&ours) {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, vec![0u8; 3_000_000]).unwrap();
    }
    let out = Command::new(env!("CARGO_BIN_EXE_transclip"))
        .arg("--delete-model")
        .env("HOME", home.path())
        .env_remove("XDG_DATA_HOME")
        .env_remove("TRANSCLIP_FOLDER")
        .output()
        .unwrap();
    let said = text(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{said}");
    assert!(
        said.contains("Deleted the speech model (9 MB freed)"),
        "{said}"
    );
    for file in &theirs {
        assert!(file.exists(), "deleted {}", file.display());
    }
    for file in &ours {
        assert!(!file.exists(), "kept {}", file.display());
    }
    assert!(!models.join("parakeet-unified-en-0.6b-int8").exists());
    assert!(!models.join("parakeet-tdt-0.6b-v3-int8").exists());

    // With nothing else in it, the old folder goes too.
    for file in &theirs {
        std::fs::remove_file(file).unwrap();
    }
    std::fs::remove_dir(models.join("some-other-thing")).unwrap();
    std::fs::create_dir_all(models.join("parakeet-tdt-0.6b-v3-int8")).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_transclip"))
        .arg("--delete-model")
        .env("HOME", home.path())
        .env_remove("XDG_DATA_HOME")
        .env_remove("TRANSCLIP_FOLDER")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(!old.exists(), "the empty old folder was left");

    // A link on the way is taken away, and what it points to is left alone,
    // as for the app's own folder: the old folder itself, or its models.
    let elsewhere = tempfile::tempdir().unwrap();
    let kept = elsewhere
        .path()
        .join("models/parakeet-unified-en-0.6b-int8/encoder.onnx");
    std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
    std::fs::write(&kept, "x").unwrap();
    for link in [old.clone(), old.join("models")] {
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        let target = if link == old {
            elsewhere.path().to_path_buf()
        } else {
            elsewhere.path().join("models")
        };
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_transclip"))
            .arg("--delete-model")
            .env("HOME", home.path())
            .env_remove("XDG_DATA_HOME")
            .env_remove("TRANSCLIP_FOLDER")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
        assert!(kept.exists(), "deleted through the link {}", link.display());
        assert!(std::fs::symlink_metadata(&link).is_err(), "kept the link");
        let _ = std::fs::remove_dir(&old);
    }
}
