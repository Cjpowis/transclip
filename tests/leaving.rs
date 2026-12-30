//! Leaving, run for real: code rains the full screen away, and however that
//! ends, the terminal is as it was.
#![cfg(unix)]

mod common;

use std::time::{Duration, Instant};

use common::run::{ENTER, ESC, Run, restored};
use common::screen;

const CLOSED: &str = "\x1b[?1049l";
const HIDDEN: &str = "\x1b[?25l";
/// Every row emptied, from the first.
const WIPED: &str = "\x1b[1;1H\x1b[K";
/// The row emptied from its start, and the cursor back.
const ROW_BACK: &str = "\x1b[1G\x1b[K\x1b[?25h";

/// Whether the rain has begun: it stops the mouse first.
fn raining(run: &Run) -> bool {
    let written = String::from_utf8_lossy(&run.written);
    written.contains("\x1b[?1003l")
}

/// What was written after the full screen closed.
fn after_it(written: &str) -> &str {
    written.rsplit_once(CLOSED).unwrap().1
}

#[test]
fn it_rains_the_app_away_and_leaves_the_row_for_the_prompt() {
    let mut run = Run::start(&[]);
    run.watches = true;
    let asked = Instant::now();
    run.send(ESC);
    let (code, written) = run.ends();
    assert_eq!(code, Some(0));
    let took = asked.elapsed();
    assert!(took > Duration::from_millis(1200), "cut short: {took:?}");
    restored(&written);
    let after = after_it(&written);
    // On the row it's on, wherever that is, and never another.
    assert!(after.contains(HIDDEN), "no code on it: {after:?}");
    assert!(after.ends_with(ROW_BACK), "left on its row: {after:?}");
    assert!(!after.contains('\n'), "{after:?}");
    let moves = after.split("\x1b[").skip(1).map(|code| {
        let end = code.find(|c: char| !c.is_ascii_digit() && c != ';');
        &code[end.unwrap()..][..1]
    });
    assert!(
        !moves.into_iter().any(|to| "ABHJ".contains(to)),
        "{after:?}"
    );
}

#[test]
fn typing_ends_it_and_is_left_for_the_shell() {
    let shell = [
        "sh",
        "-c",
        r#""$@"; read -r typed; echo "got $typed.""#,
        "sh",
    ];
    let mut run = Run::start_by(&shell, &[]);
    run.send(ESC);
    run.until("the rain", |run, _| raining(run));
    let typed = Instant::now();
    run.watches = true;
    run.send("ls\n");
    let (_, written) = run.ends();
    assert!(typed.elapsed() < Duration::from_millis(700), "carried on");
    restored(&written);
    let (before, after) = written.rsplit_once(CLOSED).unwrap();
    let left = screen(before.as_bytes());
    assert!(left.iter().all(String::is_empty), "{left:?}");
    assert!(after.contains("got ls."), "{after:?}");
    assert!(!after.contains(HIDDEN), "carried on: {after:?}");
}

#[test]
fn a_window_that_changes_size_ends_it_and_none_of_it_is_left() {
    // As a phone's does when its keyboard goes away.
    let mut run = Run::start(&[]);
    run.watches = true;
    run.send(ESC);
    run.until("the rain", |run, _| raining(run));
    let changed = Instant::now();
    let taller = common::ROWS + 9;
    run.resize(common::COLUMNS, taller);
    let (code, written) = run.ends();
    assert_eq!(code, Some(0));
    assert!(changed.elapsed() < Duration::from_millis(700), "carried on");
    restored(&written);
    let (before, _) = written.rsplit_once(CLOSED).unwrap();
    let (_, wiped) = before.rsplit_once(WIPED).expect("left as it was");
    let last = format!("\x1b[{taller};1H\x1b[K");
    assert!(wiped.contains(&last), "{wiped:?}");
}

#[test]
fn stopped_partway_it_puts_the_terminal_back() {
    for signal in [libc::SIGTERM, libc::SIGHUP] {
        let mut run = Run::start(&[]);
        run.send(ESC);
        run.until("the rain", |run, _| raining(run));
        run.quit(Some(signal));
        run.watches = true;
        let (code, written) = run.ends();
        assert_eq!(code, Some(130));
        restored(&written);

        // The moment of code after it's closed can be over too soon to stop.
        let stopped = (0..10).any(|_| {
            let mut run = Run::start(&[]);
            run.watches = true;
            run.send(ESC);
            let start = Instant::now();
            loop {
                run.read();
                let written = String::from_utf8_lossy(&run.written);
                if written.contains(CLOSED) && after_it(&written).contains(HIDDEN) {
                    break;
                }
                assert!(start.elapsed() < Duration::from_secs(20), "never closed");
                std::thread::sleep(Duration::from_millis(2));
            }
            run.quit(Some(signal));
            let (code, written) = run.ends();
            restored(&written);
            assert!(after_it(&written).contains(ROW_BACK), "left on its row");
            // Closed once: again would move the cursor off its row.
            assert_eq!(written.matches(CLOSED).count(), 1);
            code == Some(130)
        });
        assert!(stopped, "never stopped");
    }
}

#[test]
fn in_tmux_it_turns_into_what_is_under_it_and_the_prompt() {
    let mut run = Run::new();
    run.watches = true;
    // Only what's under it: anything else it's asked goes unanswered.
    let says = r#"#!/bin/sh
case "$*" in *capture-pane*) ;; *) exit 1 ;; esac
printf '2\nme@mac ~ %% whoami\n\033[35mme@mac\033[39m ~ %% transclip --no-copy\n'
"#;
    common::stand_in(run.bin.path(), "tmux", says);
    let tmux = ["env", "TMUX=/tmp/tmux,1,0", "TMUX_PANE=%0"];
    for (shell, stays) in [("SHELL=/bin/zsh", true), ("SHELL=/bin/bash", false)] {
        run.begin(&[&tmux[..], &[shell]].concat(), &[]);
        if stays {
            run.welcome("2");
        } else {
            run.home_again();
        }
        run.send(ESC);
        run.until("what's under it", |run, now| {
            raining(run) && now.starts_with("me@mac ~ % whoami\nme@mac ~ % transclip")
        });
        let (code, written) = run.ends();
        assert_eq!(code, Some(0));
        restored(&written);
        let (before, after) = written.rsplit_once(CLOSED).unwrap();
        // Closes on just what it goes back to, with nothing emptied first.
        let closing = screen(before.as_bytes());
        assert_eq!(closing[0], "me@mac ~ % whoami");
        assert_eq!(closing[2], "me@mac ~ %");
        // Written again where the full screen was, if the shell writes over it.
        assert_eq!(after.contains("\x1b[38;5;5mm"), stays, "{after:?}");
        let ends = if stays { "\x1b[1G\x1b[?25h" } else { "" };
        assert!(
            after.ends_with(ends) && !after.contains("\x1b[K"),
            "{after:?}"
        );
    }
}

/// Into Options, and on to Rain on exit's row.
fn to_the_rain(run: &mut Run) {
    run.send("o");
    run.shows("LIVE PREVIEW");
    for _ in 0..10 {
        run.send("\x1b[B");
        std::thread::sleep(Duration::from_millis(60));
    }
    run.shows("rains Transclip away");
}

#[test]
fn turned_off_it_closes_at_once() {
    let mut run = Run::start(&[]);
    run.watches = true;
    to_the_rain(&mut run);
    run.send("\x1b[D");
    run.until("it's off", |_, now| {
        now.lines()
            .any(|l| l.contains("Rain on exit") && l.contains("Off"))
    });
    run.send(ESC);
    run.home_again();
    let asked = Instant::now();
    run.send(ESC);
    let (code, written) = run.ends();
    assert_eq!(code, Some(0));
    assert!(asked.elapsed() < Duration::from_millis(700), "it rained");
    restored(&written);
    assert!(!after_it(&written).contains(HIDDEN), "code on the row");
}

#[test]
fn it_is_changed_played_and_saved_by_name_on_a_page_of_its_own() {
    let mut run = Run::start(&[]);
    to_the_rain(&mut run);
    run.send(ENTER);
    run.shows("RAIN ON EXIT");
    // Played from here, it comes back here, and listens again.
    let played = |run: &Run| {
        let written = String::from_utf8_lossy(&run.written).into_owned();
        written
            .rsplit_once("\x1b[?1003l")
            .map(|(_, after)| after.to_string())
    };
    run.send("p");
    run.until("it's back after the rain", |run, now| {
        played(run).is_some_and(|after| after.contains("\x1b[?1003h"))
            && now.contains("RAIN ON EXIT")
    });
    // The whole animation, which is the last, a step faster, as a profile.
    run.send("\x1b[F");
    run.shows("Whole animation");
    std::thread::sleep(Duration::from_millis(60));
    run.send("\x1b[C");
    run.shows("110%");
    run.send("\x1b[H");
    for _ in 0..2 {
        std::thread::sleep(Duration::from_millis(60));
        run.send("\x1b[B");
    }
    run.shows("under a name of your own");
    run.send(ENTER);
    run.shows("Name of the profile");
    for letter in ["D", "r", "i", "p"] {
        std::thread::sleep(Duration::from_millis(60));
        run.send(letter);
    }
    run.shows("Drip");
    std::thread::sleep(Duration::from_millis(60));
    run.send(ENTER);
    run.shows("Saved as Drip.");
    run.send(ESC);
    run.shows("On · Drip");
    std::thread::sleep(Duration::from_millis(60));
    run.send(ESC);
    run.home_again();
    run.send(ESC);
    let (code, written) = run.ends();
    assert_eq!(code, Some(0));
    restored(&written);
    let app = if cfg!(target_os = "macos") {
        "Library/Application Support/transclip"
    } else {
        "transclip"
    };
    let kept = run.file(&format!("{app}/options"));
    let line = |start: &str| kept.lines().find(|line| line.starts_with(start));
    assert_eq!(line("rain_using"), Some("rain_using = Drip"), "{kept}");
    let saved = line("rain_saved").unwrap_or_default();
    assert!(saved.ends_with("speed=110; Drip"), "{kept}");
}

#[test]
fn it_is_green_whatever_the_accent_colour() {
    let app = if cfg!(target_os = "macos") {
        "Library/Application Support/transclip"
    } else {
        "transclip"
    };
    let mut run = Run::new();
    let dir = run.home.path().join(app);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("options"), "accent = amber\n").unwrap();
    run.begin(&[], &[]);
    run.welcome("2");
    run.watches = true;
    run.send(ESC);
    let (_, written) = run.ends();
    let (before, rained) = written
        .rsplit_once("\x1b[?1003l\x1b[?1002l")
        .unwrap_or_default();
    let (before, rained) = match before.split_once("\x1b[?1003l") {
        Some((before, rained)) => (before, rained),
        None => (before, rained),
    };
    assert!(before.contains("255;184;0"), "the app isn't amber");
    assert!(rained.contains("38;2;80;200;120"), "no green");
    assert!(!rained.contains("38;2;255;184;0"), "amber in it");
}
