//! The home screen, run for real in a terminal: videos started from it, gone
//! back from and stopped, with nothing left behind. A stand-in yt-dlp keeps
//! YouTube out of it.
#![cfg(unix)]

mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use base64::Engine;
use common::run::{ENTER, ESC, Run, restored};
use common::{QUICK, RESTRICTED, files_in, running, screen};

/// A clipboard of the computer's own, kept in $HOME/clipboard. With
/// $HOME/no-clipboard there, it can't be filled.
const PBCOPY: &str = r#"#!/bin/sh
if [ -e "$HOME/no-clipboard" ]; then cat > /dev/null; exit 1; fi
cat > "$HOME/clipboard"
"#;

/// Its settings are in $HOME/tmux-settings, without which it doesn't work, and
/// what it's given to send on goes in $HOME/tmux-sent.
const TMUX: &str = r#"#!/bin/sh
case "$*" in
"display-message -p "*) cat "$HOME/tmux-settings" ;;
"load-buffer -w -") cat > "$HOME/tmux-sent" ;;
*) exit 1 ;;
esac
"#;

/// Over SSH, where copying goes to the terminal.
const SSH: &str = "SSH_CONNECTION=a b c d";

impl Run {
    /// Copying, with these in its environment, once its home is `ready`.
    fn start_copying(env: &[&str], args: &[&str], ready: impl Fn(&Path)) -> Run {
        let mut run = Run::new();
        common::stand_in(run.bin.path(), "pbcopy", PBCOPY);
        common::stand_in(run.bin.path(), "tmux", TMUX);
        ready(run.home.path());
        run.copies = true;
        run.begin(&[&["/usr/bin/env"], env].concat(), args);
        run
    }
}

/// The test helper answers the first question only where it's asked.
#[test]
fn the_helper_knows_when_the_home_screen_opens() {
    let cases: [(&[&str], bool); 10] = [
        (&[], true),
        (&["-t"], true),
        (&["--save", "http-output"], true),
        (&["--save", "-t"], true),
        (&["--lang", "en"], true),
        (&["-p", "quickvideo_"], false),
        (&["--print"], false),
        (&[QUICK], false),
        (&["quickvideo_"], false),
        (&["--save", "folder", QUICK], false),
    ];
    for (args, home) in cases {
        assert_eq!(common::run::opens_home(args), home, "{args:?}");
    }
}

const SLOW: &str = "https://youtu.be/slowvideo__";
const STUBBORN: &str = "https://youtu.be/stubborn___";
const LEAVES_ONE: &str = "https://youtu.be/leavesone__";
const TIDIES_UP: &str = "https://youtu.be/tidiesup___";
const ENDS_BY_ITSELF: &str = "https://youtu.be/diesalone__";
const NO_WORDS: &str = "https://youtu.be/nocaptions_";

/// Sent together, so that the stop arrives before the video has started.
#[test]
fn stopping_right_behind_enter_stops_the_video() {
    let mut run = Run::start(&[]);
    run.home_again();
    run.paste(SLOW);
    run.shows("slowvideo__");
    run.send(&format!("{ENTER}{ESC}"));
    run.shows("Stopped. Nothing was kept from that video.");
    run.nothing_left(&[]);

    // But one behind a link that's refused leaves the answer to be read.
    run.paste("https://www.youtube.com/hashtag/bridges");
    run.shows("hashtag/bridges");
    run.send(&format!("{ENTER}{ESC}"));
    run.shows("That's a hashtag page, not a video.");
    std::thread::sleep(Duration::from_millis(300));
    run.shows("That's a hashtag page, not a video.");

    // Ctrl-C quits from there.
    run.send(&format!("{ENTER}\x03"));
    let (code, written) = run.ends();
    assert_eq!(code, Some(0));
    restored(&written);
}

#[test]
fn finish_go_back_stop_and_quit() {
    let mut run = Run::start(&[]);
    run.home_again();

    // Finish one, pasted with words round the link and a line break.
    run.paste(&format!(
        "Check this out,\nit's brilliant {QUICK} honestly\n"
    ));
    run.shows("honestly");
    run.send(ENTER);
    run.shows("Hello there.");
    run.shows("Esc  Back");
    run.nothing_left(&[]);

    // Back to an empty box.
    run.send(ESC);
    run.home_again();

    // Stop one half way.
    run.paste(SLOW);
    run.shows(SLOW);
    run.send(ENTER);
    run.shows("Esc  Stop and go back");
    let pids = run.started();
    run.send(ESC);
    run.shows("• Stopped. Nothing was kept from that video.");
    run.home_again();
    run.nothing_left(&pids);

    // Go again, as if nothing had happened.
    run.paste(QUICK);
    run.shows(QUICK);
    run.send(ENTER);
    run.shows("Hello there.");

    // q quits, the terminal is put back, and both transcripts are summed up.
    run.send("q");
    let (code, written) = run.ends();
    assert_eq!(code, Some(0));
    restored(&written);
    let after = &written[written.rfind("\x1b[?1049l").unwrap()..];
    assert_eq!(after.matches("A quick video").count(), 2, "{after:?}");
    assert!(!after.contains("A slow video"), "{after:?}");
    run.nothing_left(&[]);
}

/// What's copied of the quick video.
fn all_of_it() -> String {
    format!("A quick video\n{QUICK}\n\nHello there.")
}

/// What the terminal was told to copy, after checking that it's all of it:
/// each time, whether that was in a code for tmux to pass on.
fn copies(written: &str) -> Vec<bool> {
    let parts: Vec<&str> = written.split("\x1b]52;c;").collect();
    parts
        .windows(2)
        .map(|part| {
            let sent = part[1].split('\u{7}').next().unwrap();
            let text = base64::engine::general_purpose::STANDARD.decode(sent);
            assert_eq!(String::from_utf8(text.unwrap()).unwrap(), all_of_it());
            part[0].ends_with("\x1bPtmux;\x1b")
        })
        .collect()
}

#[test]
fn only_a_second_copy_is_again_and_all_of_it_is_copied() {
    for (by_itself, args) in [(false, &["--no-copy", QUICK][..]), (true, &[QUICK])] {
        let mut run = Run::start_copying(&[SSH], args, |_| ());
        if by_itself {
            run.shows("Copied to your clipboard");
        } else {
            run.shows("Press c to copy");
            run.send("c");
            run.shows("Copied to your clipboard (");
        }
        run.send("c");
        run.shows("Copied again (");
        run.send("q");
        let (code, written) = run.ends();
        assert_eq!(code, Some(0));
        assert_eq!(copies(&written), [false, false]);
    }
}

#[test]
#[cfg(target_os = "macos")]
fn a_copy_that_failed_does_not_count() {
    let mut run = Run::start_copying(&[], &[QUICK], |home| {
        std::fs::File::create(home.join("no-clipboard")).unwrap();
    });
    run.shows("! Couldn't copy. Press c to try again");
    run.send("c");
    run.shows("Couldn't copy: pbcopy failed");
    std::fs::remove_file(run.home.path().join("no-clipboard")).unwrap();
    run.send("c");
    run.shows("Copied to your clipboard (");
    let copied = std::fs::read_to_string(run.home.path().join("clipboard"));
    assert_eq!(copied.unwrap(), all_of_it());
    run.send("q");
    assert_eq!(run.ends().0, Some(0));
}

/// tmux drops what it isn't set up to let out, so it's asked first.
#[test]
fn inside_tmux_a_copy_goes_the_way_tmux_lets_it() {
    let tmux = [SSH, "TMUX=/nowhere,1,0"];
    for (settings, want, asked) in [
        ("on off", &[false][..], false),
        ("external on", &[true], false),
        ("on on", &[true], false),
        ("external off", &[], true),
        ("off off", &[], true),
        // A tmux that can't be asked.
        ("", &[false, true], false),
    ] {
        let mut run = Run::start_copying(&tmux, &[QUICK], |home| {
            if !settings.is_empty() {
                std::fs::write(home.join("tmux-settings"), format!("{settings}\n")).unwrap();
            }
        });
        run.shows("Copied to your clipboard");
        let sent = std::fs::read_to_string(run.home.path().join("tmux-sent")).ok();
        assert_eq!(sent, asked.then(all_of_it), "{settings}");
        run.send("q");
        let (code, written) = run.ends();
        assert_eq!(code, Some(0));
        assert_eq!(copies(&written), want, "{settings}");
    }
}

/// Dark is the only look, whatever the terminal says, or if it doesn't: the row
/// that's chosen is never on white, and on a light terminal it's dark behind
/// every page.
#[test]
fn it_is_dark_on_every_terminal() {
    // One that doesn't say could be light.
    for (says_light, says_dark) in [(false, false), (true, false), (false, true)] {
        let mut run = Run::new();
        (run.says_light, run.says_dark) = (says_light, says_dark);
        run.begin(&[], &[]);
        run.welcome("2");
        run.send("o");
        run.shows("Colours, icons, keys");
        let written = String::from_utf8_lossy(&run.written).into_owned();
        assert!(written.contains("48;2;31;35;56"), "no band behind the row");
        assert!(!written.contains("48;2;228;232;240"), "a white one");
        assert_eq!(written.contains("48;2;21;24;36"), !says_dark);
        run.send("\x03");
        run.ends();
    }
}

/// O on the empty box opens Options. What's kept there shows on the front page
/// at once, and next time too, from the file it's kept in.
#[test]
fn what_options_keeps_is_on_the_front_page_next_time_too() {
    let app = if cfg!(target_os = "macos") {
        "Library/Application Support/transclip"
    } else {
        "transclip"
    };
    let spaced = "\u{f05c3}  \u{f020c}";
    // Under the top line, not in Options, which shows them too.
    let beside = |now: &str| {
        let mut rows = now.lines().skip_while(|l| !l.contains(" My files "));
        rows.nth(1).is_some_and(|l| l.contains(spaced))
    };
    let mut run = Run::start(&[]);
    run.home_again();
    // Badges until something else is chosen.
    run.shows(" f ");
    // One step back from Badges is Spaced.
    run.option("Look", "Icons");
    run.send("\x1b[D");
    run.shows("Spaced");
    std::thread::sleep(Duration::from_millis(100));
    run.leave_options();
    run.until("the spaced icons on the front page", |_, now| beside(now));
    run.send(ESC);
    assert_eq!(run.ends().0, Some(0));
    let kept = run.file(&format!("{app}/options"));
    assert!(kept.lines().any(|l| l == "icons = spaced"), "{kept}");
    // The next run starts with it, and Esc leaves Options as it was.
    let mut again = Run::new();
    let dir = again.home.path().join(app);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("options"), &kept).unwrap();
    again.begin(&[], &[]);
    again.welcome("2");
    again.until("them on the front page", |_, now| beside(now));
    again.option("Look", "Icons");
    again.leave_options();
    again.until("them still on the front page", |_, now| beside(now));
    again.send(ESC);
    assert_eq!(again.ends().0, Some(0));
    assert_eq!(again.file(&format!("{app}/options")), kept);
}

/// Return on the empty box pastes a link from the Mac's clipboard, over SSH
/// too, without starting it, and says when there's none to paste.
#[cfg(target_os = "macos")]
#[test]
fn return_on_the_empty_box_pastes_the_copied_link() {
    let mut run = Run::new();
    run.over_ssh = true;
    std::fs::write(run.home.path().join("pbpaste"), "my secret words").unwrap();
    run.begin(&[], &[]);
    run.welcome("2");
    run.send("\r");
    run.shows("no link Transclip can use");
    assert!(!String::from_utf8_lossy(&run.written).contains("secret"));
    std::fs::write(run.home.path().join("pbpaste"), format!("{QUICK}\n")).unwrap();
    run.send("\r");
    run.shows(QUICK);
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(run.asked(), "", "started by itself");
    run.send("\r");
    run.shows("Hello there.");
    run.quit(None);
}

/// With "Auto-fill copied links" on, the box says there's a copied link by
/// itself, waits for Return (one or two, as Options says), and doesn't offer the
/// same one again. What else has been copied is never shown.
#[cfg(target_os = "macos")]
#[test]
fn a_copied_link_is_offered_when_that_is_turned_on() {
    for (options, offered, presses) in [
        ("", "\u{23ce} Paste ", 2),
        ("auto_fill_starts = on\n", "\u{23ce} Paste & go", 1),
        ("auto_fill_look = show-the-link\n", QUICK, 1),
    ] {
        let mut run = Run::new();
        run.over_ssh = true;
        let app = run
            .home
            .path()
            .join("Library/Application Support/transclip");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(app.join("options"), format!("auto_fill = on\n{options}")).unwrap();
        std::fs::write(run.home.path().join("pbpaste"), "my secret words").unwrap();
        run.begin(&[], &[]);
        run.welcome("2");
        std::thread::sleep(Duration::from_millis(1500));
        run.read();
        assert!(!String::from_utf8_lossy(&run.written).contains("secret"));
        assert!(!screen(&run.written).join("\n").contains(offered));
        std::fs::write(run.home.path().join("pbpaste"), QUICK).unwrap();
        run.shows(offered);
        std::thread::sleep(Duration::from_millis(1000));
        assert_eq!(run.asked(), "", "started by itself");
        run.send("\r");
        if presses == 2 {
            run.shows(QUICK);
            run.shows("\u{23ce} Go ");
            assert_eq!(run.asked(), "", "started in one press");
            run.send("\r");
        }
        run.shows("Hello there.");
        run.send(ESC);
        run.home_again();
        std::thread::sleep(Duration::from_millis(1800));
        run.read();
        let now = screen(&run.written).join("\n");
        assert!(!now.contains(offered), "offered again:\n{now}");
        run.quit(None);
    }
}

#[test]
fn esc_on_the_empty_box_quits() {
    let mut run = Run::start(&[]);
    run.home_again();
    run.send("q");
    run.until("a q in the box", |_, now| now.contains("│ │ q"));
    run.send(ESC);
    run.home_again();
    run.send(ESC);
    let (code, written) = run.ends();
    assert_eq!(code, Some(0));
    restored(&written);
    assert_eq!(run.asked(), "");
}

#[test]
fn q_while_it_works_stops_and_quits() {
    let mut run = Run::start(&[]);
    run.home_again();
    run.paste(QUICK);
    run.send(ENTER);
    run.shows("Esc  Back");
    run.send(ESC);
    run.home_again();
    run.paste(SLOW);
    run.send(ENTER);
    run.shows("q  Stop and quit");
    let pids = run.started();
    run.send("q");
    let (code, written) = run.ends();
    assert_eq!(code, Some(130));
    restored(&written);
    run.nothing_left(&pids);
    // What was finished before it is still summed up.
    let after = &written[written.rfind("\x1b[?1049l").unwrap()..];
    assert!(after.contains("A quick video"), "{after:?}");
    assert!(after.contains("Stopped."), "{after:?}");
}

/// Started with a link there's no home screen, so Esc stops and quits.
#[test]
fn esc_stops_and_quits_when_started_with_a_link() {
    let mut run = Run::start(&[SLOW]);
    run.shows("q  Stop and quit");
    let pids = run.started();
    run.send(ESC);
    let (code, written) = run.ends();
    assert_eq!(code, Some(130));
    restored(&written);
    run.nothing_left(&pids);
    assert!(!written.contains("Paste a link"));
}

/// A program that stops, but leaves one it started running, which doesn't: a
/// shell has it ignore Ctrl-C's signal. Its parent gone, and the work with it,
/// it has to be known from before.
#[test]
fn going_back_stops_what_a_stopped_program_left_running() {
    let mut run = Run::start(&[]);
    run.home_again();
    run.paste(LEAVES_ONE);
    run.send(ENTER);
    run.shows("Esc  Stop and go back");
    let pids = run.started();
    assert_eq!(pids.len(), 2);
    run.send(ESC);
    run.shows("• Stopped. Nothing was kept from that video.");
    run.nothing_left(&pids);
    run.send(ESC);
    assert_eq!(run.ends().0, Some(0));
}

/// A program that ends by itself, having started another that still holds
/// what the work reads. With its parent gone before Esc, it too has to be
/// known from before.
#[test]
fn going_back_stops_what_a_program_that_ended_left_running() {
    let mut run = Run::start(&[]);
    run.home_again();
    run.paste(ENDS_BY_ITSELF);
    run.send(ENTER);
    let pids = run.started();
    run.until("its end", |_, _| !running(pids[0]));
    assert!(running(pids[1]));
    run.send(ESC);
    run.shows("• Stopped. Nothing was kept from that video.");
    run.nothing_left(&pids);
    run.send(ESC);
    assert_eq!(run.ends().0, Some(0));
}

/// q too.
#[test]
fn q_stops_what_a_program_that_ended_left_running() {
    let mut run = Run::start(&[]);
    run.home_again();
    run.paste(ENDS_BY_ITSELF);
    run.send(ENTER);
    let pids = run.started();
    run.until("its end", |_, _| !running(pids[0]));
    run.send("q");
    assert_eq!(run.ends().0, Some(130));
    run.nothing_left(&pids);
}

/// A program that was there before Transclip: a shell started it, then became
/// Transclip. It shows it's running by writing to a file all the while. The
/// terminal closing doesn't end it, so this does. (It ends by itself after a
/// minute or two, if this never gets to.)
struct Bystander(i32);

impl Drop for Bystander {
    fn drop(&mut self) {
        // SAFETY: the program the shell started, and nothing else has ended it.
        unsafe { libc::kill(self.0, libc::SIGKILL) };
    }
}

impl Bystander {
    fn beside() -> (Run, Bystander) {
        let mut run = Run::start_by(
            &[
                "sh",
                "-c",
                r#"(trap '' HUP; i=0; while [ $i -lt 1200 ]; do echo >> "$HOME/beat"; sleep 0.05; i=$((i + 1)); done) > /dev/null 2>&1 &
                echo $! > "$HOME/bystander"; exec "$@""#,
                "sh",
            ],
            &[],
        );
        run.until("a bystander", |run, _| {
            run.file("bystander").ends_with('\n')
        });
        let bystander = Bystander(run.file("bystander").trim().parse().unwrap());
        run.home_again();
        (run, bystander)
    }

    fn still_runs(&self, run: &mut Run) {
        let beats = run.file("beat").len();
        run.until("another beat", |run, _| run.file("beat").len() > beats + 1);
        assert!(running(self.0));
    }
}

/// It isn't Transclip's to stop.
#[test]
fn going_back_leaves_a_program_it_did_not_start() {
    let (mut run, bystander) = Bystander::beside();
    run.paste(STUBBORN);
    run.send(ENTER);
    let pids = run.started();
    run.send(ESC);
    run.shows("• Stopped. Nothing was kept from that video.");
    run.nothing_left(&pids);
    bystander.still_runs(&mut run);
    run.send(ESC);
    assert_eq!(run.ends().0, Some(0));
}

/// Nor is it when all of Transclip stops.
#[test]
fn stopping_leaves_a_program_it_did_not_start() {
    for signal in [None, Some(libc::SIGTERM), Some(libc::SIGHUP)] {
        let (mut run, bystander) = Bystander::beside();
        run.paste(STUBBORN);
        run.send(ENTER);
        let pids = run.started();
        run.quit(signal);
        assert_eq!(run.ends().0, Some(130));
        run.nothing_left(&pids);
        bystander.still_runs(&mut run);
    }
}

/// A program that won't stop when it's asked to is made to, however Transclip
/// is stopped.
#[test]
fn stopping_ends_a_program_that_will_not_stop() {
    for signal in [None, Some(libc::SIGTERM), Some(libc::SIGHUP)] {
        let mut run = Run::start(&[]);
        run.home_again();
        run.paste(STUBBORN);
        run.send(ENTER);
        let pids = run.started();
        run.quit(signal);
        let (code, written) = run.ends();
        assert_eq!(code, Some(130));
        restored(&written);
        run.nothing_left(&pids);
    }
}

/// One that stops, but tidies up after itself first, is left to.
#[test]
fn stopping_lets_a_program_tidy_up() {
    for signal in [None, Some(libc::SIGTERM)] {
        let mut run = Run::start(&[]);
        run.home_again();
        run.paste(TIDIES_UP);
        run.send(ENTER);
        let pids = run.started();
        run.quit(signal);
        assert_eq!(run.ends().0, Some(130));
        run.nothing_left(&pids);
        assert_eq!(run.file("tidied"), "\n");
    }
}

/// One that does stop has nothing to wait for.
#[test]
fn stopping_is_not_held_up_by_a_program_that_stops() {
    let mut run = Run::start(&[]);
    run.home_again();
    run.paste(SLOW);
    run.send(ENTER);
    let pids = run.started();
    let start = Instant::now();
    run.send("q");
    assert_eq!(run.ends().0, Some(130));
    assert!(start.elapsed() < Duration::from_millis(1500));
    run.nothing_left(&pids);
}

/// On a slow connection a line and what's pasted after it arrive together. If
/// the line is no use, the paste is.
#[test]
fn a_paste_right_behind_enter_is_kept_unless_a_video_is_started() {
    let mut run = Run::start(&[]);
    run.home_again();
    let pasted = format!("\x1b[200~{SLOW}\x1b[201~");
    run.send(&format!("see you at 8\r{pasted}"));
    run.until("the paste alone", |_, now| {
        now.contains(SLOW) && !now.contains("see you at 8")
    });
    run.send(ESC);
    run.home_again();
    // A key there isn't: it was for what Enter would have started.
    run.send("see you at 8\r\x1b");
    run.shows("There's no link to a video or podcast episode in that. Paste a link to one.");
    run.shows("see you at 8");
    run.send(ESC);
    run.home_again();
    run.send(&format!("{QUICK}\r{pasted}"));
    run.shows("Esc  Back");
    run.send(ESC);
    run.home_again();
    run.send(ESC);
    assert_eq!(run.ends().0, Some(0));
}

/// q while it's stopping doesn't leave that program running either. From a
/// shell that stays: the terminal closing would end it too.
#[test]
fn q_while_stopping_leaves_nothing_running() {
    let mut run = Run::start_by(
        &["sh", "-c", r#""$@"; echo "ENDED $?"; read wait"#, "sh"],
        &[],
    );
    run.home_again();
    run.paste(STUBBORN);
    run.send(ENTER);
    let pids = run.started();
    run.send(ESC);
    run.shows("Stopping…");
    run.send("q");
    run.until("the end", |run, _| {
        String::from_utf8_lossy(&run.written).contains("ENDED 130")
    });
    run.nothing_left(&pids);
}

/// Pasted as so many keys, in a terminal that doesn't say it's a paste: the
/// s would save it, the q would quit.
#[test]
fn a_link_pasted_on_another_screen_does_nothing() {
    let mut run = Run::start(&[]);
    run.home_again();
    run.paste(SLOW);
    run.send(ENTER);
    let pids = run.started();
    run.send(QUICK);
    run.send(ESC);
    run.shows("• Stopped. Nothing was kept from that video.");
    run.nothing_left(&pids);
    run.paste(QUICK);
    run.send(ENTER);
    run.shows("Esc  Back");
    run.send(QUICK);
    std::thread::sleep(Duration::from_millis(300));
    run.send(ESC);
    run.home_again();
    let saved: Vec<String> = files_in(run.home.path());
    assert!(!saved.iter().any(|f| f.ends_with(".txt")), "{saved:?}");
    run.send(ESC);
    assert_eq!(run.ends().0, Some(0));
}

/// What stayed in the terminal once the full screen closed.
fn after_closing(written: &str) -> &str {
    &written[written.rfind("\x1b[?1049l").unwrap()..]
}

/// Its warnings weren't on the screen, so they're said once it closes.
#[test]
fn the_warnings_of_a_video_that_failed_are_not_lost() {
    let mut run = Run::start(&["-t"]);
    std::fs::write(run.home.path().join("no-model"), "").unwrap();
    run.home_again();
    run.paste(QUICK);
    run.send(ENTER);
    run.shows("Couldn't download the model file");
    run.send(ESC);
    run.home_again();
    run.send(ESC);
    let (code, written) = run.ends();
    assert_eq!(code, Some(0));
    let after = after_closing(&written);
    for want in [
        "Skipping YouTube's captions and transcript, as asked",
        "Couldn't download the model file",
    ] {
        assert!(after.contains(want), "missing {want:?} in {after:?}");
    }
}

/// Nor is a transcript that couldn't be saved, if it ends with q half way
/// through another.
#[test]
fn a_transcript_that_could_not_be_saved_is_not_forgotten() {
    for stopped in [false, true] {
        let folder = tempfile::tempdir().unwrap();
        let save = folder.path().join("saved");
        let mut run = Run::start(&["--save", save.to_str().unwrap()]);
        run.home_again();
        // Not a folder any more, so nothing can be saved in it.
        std::fs::remove_dir(&save).unwrap();
        std::fs::write(&save, "").unwrap();
        run.paste(QUICK);
        run.send(ENTER);
        run.shows("Couldn't save");
        run.send(ESC);
        run.home_again();
        let (code, written) = if stopped {
            run.paste(SLOW);
            run.send(ENTER);
            run.started();
            run.send("q");
            run.ends()
        } else {
            run.send(ESC);
            run.ends()
        };
        assert_eq!(code, Some(if stopped { 130 } else { 1 }));
        let after = after_closing(&written);
        assert!(after.contains("A quick video"), "{after:?}");
        assert_eq!(after.matches('✗').count(), 1, "{after:?}");
    }
}

/// A program that won't stop when asked is made to.
#[test]
fn going_back_does_not_wait_for_a_program_that_will_not_stop() {
    let mut run = Run::start(&[]);
    run.home_again();
    run.paste(STUBBORN);
    run.send(ENTER);
    run.shows("Esc  Stop and go back");
    let pids = run.started();
    run.send(ESC);
    run.shows("Stopping…");
    run.shows("• Stopped. Nothing was kept from that video.");
    run.nothing_left(&pids);
    run.send(ESC);
    assert_eq!(run.ends().0, Some(0));
}

/// Stopped while the speech model downloads, what's half-downloaded goes.
#[test]
fn going_back_deletes_a_half_downloaded_speech_model() {
    let mut run = Run::start(&[]);
    run.home_again();
    run.paste(NO_WORDS);
    run.send(ENTER);
    run.shows("Getting speech model");
    let pids = run.pids();
    let parts = |run: &Run| {
        let files = files_in(run.home.path());
        files.iter().filter(|f| f.ends_with(".part")).count()
    };
    assert_eq!(parts(&run), 1);
    run.send(ESC);
    run.shows("• Stopped. Nothing was kept from that video.");
    assert_eq!(parts(&run), 0);
    run.nothing_left(&pids);
    run.send(ESC);
    assert_eq!(run.ends().0, Some(0));
}

/// Asked to stop from outside, on the home screen and while it works.
#[test]
fn a_signal_stops_it_anywhere() {
    for working in [false, true] {
        let mut run = Run::start(&[]);
        run.home_again();
        let mut pids = Vec::new();
        if working {
            run.paste(SLOW);
            run.send(ENTER);
            pids = run.started();
        }
        // SAFETY: the program started above, not yet waited for.
        unsafe { libc::kill(run.program().id() as i32, libc::SIGTERM) };
        let (code, written) = run.ends();
        assert_eq!(code, Some(130));
        restored(&written);
        run.nothing_left(&pids);
    }
}

/// The phone's connection drops while the home screen is up.
#[test]
fn a_dropped_connection_on_the_home_screen_ends_it() {
    let mut run = Run::start(&[]);
    run.home_again();
    run.hang_up();
    assert_eq!(run.ends().0, Some(130));
    run.nothing_left(&[]);
}

/// How many times the page is drawn in three seconds, with nothing pressed.
fn drawn_when_left_alone(run: &mut Run) -> usize {
    run.read();
    let before = run.written.len();
    run.wait(Duration::from_secs(3));
    // It's hidden each time a page is drawn.
    let after = String::from_utf8_lossy(&run.written[before..]).into_owned();
    after.matches("\x1b[?25l").count()
}

/// A page is drawn again when its cursor shows or goes, or the clock changes,
/// and not otherwise. A dropped connection still ends it at once.
#[test]
fn a_page_is_only_drawn_again_when_something_changes() {
    let mut run = Run::keeping(&[]);
    run.paste(QUICK);
    run.send(ENTER);
    run.shows("Esc  Back");
    run.send(ESC);
    run.home_again();
    // Twice a second for the cursor, and once if the minute's up.
    let times = drawn_when_left_alone(&mut run);
    assert!((3..=8).contains(&times), "drawn {times} times");
    // In the list there's no cursor.
    run.send("/");
    run.shows("Type / to search");
    let times = drawn_when_left_alone(&mut run);
    assert!(times <= 1, "drawn {times} times");
    run.hang_up();
    assert_eq!(run.ends().0, Some(130));
    run.nothing_left(&[]);
}

#[test]
fn plain_answers_and_failures_are_said_under_the_box() {
    let mut run = Run::start(&[]);
    run.home_again();

    // Known from the link alone: YouTube isn't asked.
    run.paste("see you at 8");
    run.send(ENTER);
    run.shows("There's no link to a video or podcast episode in that. Paste a link to one.");
    run.paste("https://www.youtube.com/results?search_query=bridges");
    run.send(ENTER);
    run.shows("That's a YouTube search page, not a video. Paste a link to one video.");
    // The box keeps what was pasted.
    run.shows("https://www.youtube.com/results?search_query=bridges");
    run.paste("https://www.youtube.com/playlist?list=PLx0sYbCqOb8TBPRdmBHs5Iftvv9TPboYG");
    run.send(ENTER);
    run.shows("That link is a playlist. Give me a link to a single video.");
    assert_eq!(run.asked(), "");

    // Known once YouTube has been asked.
    run.paste("https://youtu.be/privatevid_");
    run.send(ENTER);
    run.shows("That video is private.");
    run.shows("https://youtu.be/privatevid_");
    run.until("no bug line", |_, now| !now.contains("--report"));

    // Something going wrong says how to report it.
    run.paste("https://youtu.be/brokenvideo");
    run.send(ENTER);
    run.shows("Too Many Requests");
    run.shows("transclip --report");
    run.shows("https://youtu.be/brokenvideo");

    // Fix it and go.
    run.paste(QUICK);
    run.send(ENTER);
    run.shows("Hello there.");
    run.send("q");
    assert_eq!(run.ends().0, Some(0));
    run.nothing_left(&[]);
}

/// What's on the screen as one line, however it was wrapped in its box.
fn unwrapped(now: &str) -> String {
    let words: Vec<&str> = now
        .split(|c: char| c.is_whitespace() || c == '│')
        .filter(|w| !w.is_empty())
        .collect();
    words.join(" ")
}

/// Not faults of Transclip's, so nothing is said about reporting a bug.
#[test]
fn youtubes_restrictions_are_not_reported_as_bugs() {
    let mut run = Run::start(&[]);
    run.home_again();
    for (id, answer) in RESTRICTED {
        let link = format!("https://youtu.be/{id}");
        run.paste(&link);
        run.shows(&link);
        run.send(ENTER);
        run.until(answer, |_, now| {
            unwrapped(now).contains(answer) && now.contains(&link) && now.contains("My files")
        });
        let now = screen(&run.written).join("\n");
        assert!(!now.contains("--report"), "{id}:\n{now}");
    }
    // But YouTube refusing us is something going wrong, and a reason that isn't
    // known may be.
    for (id, words) in [
        ("ratelimited", "rate-limited"),
        ("newreason__", "Video unavailable. Something new"),
    ] {
        run.paste(&format!("https://youtu.be/{id}"));
        run.send(ENTER);
        run.shows(words);
        run.shows("transclip --report");
    }
    run.send(ESC);
    run.home_again();
    run.send(ESC);
    assert_eq!(run.ends().0, Some(0));

    // Started with a link, the same.
    for (id, answer) in RESTRICTED {
        let link = format!("https://youtu.be/{id}");
        let mut run = Run::start(&[&link]);
        let (code, written) = run.ends();
        assert_eq!(code, Some(1), "{id}");
        restored(&written);
        assert!(written.contains(answer), "{id}: {written:?}");
        assert!(!written.contains("--report"), "{id}: {written:?}");
        run.nothing_left(&[]);
    }
}

/// With --print it still asks at a prompt, as it did.
#[test]
fn print_still_asks_at_a_prompt() {
    let mut run = Run::start(&["--print"]);
    run.shows("Paste the link:");
    run.send(&format!("{QUICK}\n"));
    let (code, written) = run.ends();
    assert_eq!(code, Some(0));
    assert!(written.contains("Hello there."));
    assert!(!written.contains("\x1b[?1049h"), "no full screen");
    run.nothing_left(&[]);
}
