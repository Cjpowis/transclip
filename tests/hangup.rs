//! A dropped connection, run for real: the terminal goes away while the live
//! screen is up (the phone's SSH connection dropping), and the run has to stop
//! with nothing left behind. A stand-in yt-dlp keeps YouTube out of it.
#![cfg(unix)]

mod common;

use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use common::{assert_nothing_in, files_in, terminal};

/// Answers the look-up with a video that has captions. Then, with CAPTIONS
/// set, fetches them; otherwise takes for ever to, having started a file.
const YT_DLP: &str = r#"#!/bin/sh
case " $* " in
*" -J "*) echo '{"title":"A video","duration":60,"language":"en","subtitles":{"en":[]}}' ;;
*" --version "*) echo 2026.01.01 ;;
*)
  out=
  while [ $# -gt 0 ]; do
    if [ "$1" = -o ]; then out=$2; fi
    shift
  done
  dir=$(dirname "$out")
  if [ -n "$CAPTIONS" ]; then
    {
      echo '{"events":[{"tStartMs":0,"dDurationMs":900,"segs":[{"utf8":"Hello there."}]}'
      i=1
      while [ $i -lt 900 ]; do
        echo ",{\"tStartMs\":${i}000,\"dDurationMs\":900,\"segs\":[{\"utf8\":\"Line $i of a long talk.\"}]}"
        i=$((i + 1))
      done
      echo ']}'
    } > "$dir/captions.en.json3"
    exit
  fi
  echo part > "$dir/captions.part"
  exec sleep 60
  ;;
esac
"#;

/// Runs the program as a shell does (which the terminal going away reaches
/// first, as over SSH), and writes the code it ends with to $STATUS.
const SHELL: &str = r#"sh -c 'trap : HUP; "$@"; echo $? > "$STATUS"' sh "$@"; :"#;

#[test]
fn a_dropped_connection_while_it_works_stops_the_run_and_leaves_nothing() {
    drops(false, |temp, _| {
        files_in(temp).iter().any(|f| f.ends_with("captions.part"))
    });
}

/// While scrolling, so that the screen is being drawn as it goes.
#[test]
fn a_dropped_connection_on_the_finished_screen_stops_the_run_and_leaves_nothing() {
    for _ in 0..3 {
        drops(true, |_, screen| screen.windows(6).any(|w| w == b"there."));
    }
}

/// A shell with a session of its own. If the test fails, it and everything it
/// started are ended.
struct Session(Child);

impl Drop for Session {
    fn drop(&mut self) {
        if std::thread::panicking() || matches!(self.0.try_wait(), Ok(None)) {
            common::end_group(&mut self.0);
        }
    }
}

/// Run Transclip in a terminal until it's `ready` (given the temporary folder
/// and what's been on the screen), then take the terminal away.
fn drops(captions: bool, ready: impl Fn(&Path, &[u8]) -> bool) {
    let bin = tempfile::tempdir().unwrap();
    common::stand_in(bin.path(), "yt-dlp", YT_DLP);
    let home = tempfile::tempdir().unwrap();
    let temp = tempfile::tempdir().unwrap();

    let turn = common::one_at_a_time();
    let (ours, theirs) = terminal();
    let end = || Stdio::from(theirs.try_clone().unwrap());
    let status = home.path().join("status");
    let mut command = Command::new("sh");
    command
        .args(["-c", SHELL, "sh", env!("CARGO_BIN_EXE_transclip")])
        .args(["--no-copy", "https://www.youtube.com/watch?v=jNQXAC9IVRw"])
        .env("STATUS", &status)
        .env("CAPTIONS", if captions { "1" } else { "" })
        .stdin(end())
        .stdout(end())
        .stderr(end());
    common::surroundings(&mut command, bin.path(), home.path(), temp.path());
    common::in_its_own_session(&mut command);
    let mut run = Session(command.spawn().unwrap());
    drop(command);
    drop(theirs);
    drop(turn);

    // Read the screen, as a terminal does, until it's ready and for a little
    // after, pressing down all the while.
    let mut terminal = File::from(ours);
    let mut screen = Vec::new();
    let start = Instant::now();
    let mut since = None;
    while since.is_none_or(|t: Instant| t.elapsed() < Duration::from_millis(500)) {
        let mut some = [0; 4096];
        while let Ok(n @ 1..) = terminal.read(&mut some) {
            screen.extend_from_slice(&some[..n]);
        }
        if since.is_none() && ready(temp.path(), &screen) {
            since = Some(Instant::now());
        }
        if since.is_some() && captions {
            let _ = terminal.write(b"jjjjjfffkkkbb");
        }
        let long = start.elapsed() > Duration::from_secs(20);
        if long || run.0.try_wait().unwrap().is_some() {
            panic!("never got there");
        }
        std::thread::sleep(Duration::from_millis(2));
    }

    // The connection drops.
    drop(terminal);

    let start = Instant::now();
    let ended = loop {
        match std::fs::read_to_string(&status) {
            Ok(code) if code.ends_with('\n') => break code,
            _ if start.elapsed() > Duration::from_secs(20) => {
                panic!("didn't stop");
            }
            _ => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    let _ = run.0.wait();
    assert_eq!(ended.trim(), "130");
    assert_nothing_in(temp.path());
    assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 0);
}
