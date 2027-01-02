//! The history, run for real in a terminal: what's kept, opening it again,
//! searching it, and doing without it. A stand-in yt-dlp keeps YouTube out of
//! it.
#![cfg(unix)]

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use common::run::{ENTER, ESC, Run, restored};
use common::{QUICK, files_in};
use rusqlite::Connection;

const DEL: &str = "\x1b[3~";
const DOWN: &str = "\x1b[B";
const UP: &str = "\x1b[A";
const SLOW: &str = "https://youtu.be/slowvideo__";
const HAVE_IT: &str = "You already have this one:";
/// Where it's kept, on either system these run on.
fn file(run: &Run) -> PathBuf {
    let home = run.home.path();
    let folder = if cfg!(target_os = "macos") {
        home.join("Library/Application Support/transclip")
    } else {
        home.join("transclip")
    };
    folder.join("transclip.db")
}

fn db(run: &Run) -> Connection {
    Connection::open(file(run)).unwrap()
}

/// How many are kept, and how many can be found by searching.
fn kept(run: &Run) -> (i64, i64) {
    let db = db(run);
    let count = |sql| db.query_row(sql, [], |r| r.get(0)).unwrap();
    (
        count("SELECT count(*) FROM transcripts"),
        count("SELECT count(*) FROM transcript_search WHERE transcript_search MATCH 'hello'"),
    )
}

fn binned(run: &Run) -> i64 {
    db(run)
        .query_row("SELECT count(*) FROM bin", [], |r| r.get(0))
        .unwrap()
}

impl Run {
    /// Do a video, and come back to the home screen.
    fn finish(&mut self, link: &str) {
        self.go(link);
        self.shows("Hello there.");
        self.shows("Esc  Back");
        self.send(ESC);
        self.home_again();
    }

    /// Wait for this not to be on the screen.
    fn shows_no(&mut self, words: &str) {
        self.until(&format!("no {words}"), |_, now| !now.contains(words));
    }

    /// How many times YouTube has been asked about a video.
    fn lookups(&self) -> usize {
        self.asked().lines().filter(|l| l.contains(" -J ")).count()
    }
}

#[test]
fn the_first_time_it_asks_and_then_never_again() {
    let mut run = Run::new();
    // Leaving without answering, it's asked again.
    for leave in ["q", ESC, "\x03"] {
        run.begin(&[], &[]);
        run.shows("Welcome to Transclip");
        run.shows("Keep a history of your transcripts?");
        run.send(leave);
        let (code, written) = run.ends();
        assert_eq!(code, Some(0));
        restored(&written);
    }
    run.begin(&[], &[]);
    run.shows("1  Yes, keep a history");
    // Nothing that's pasted there answers it, however it arrives.
    run.paste("1");
    for pasted in [
        "https://youtu.be/q1211231212",
        "in 2026 we",
        "quick",
        "a\rb\r",
    ] {
        run.send(pasted);
        std::thread::sleep(Duration::from_millis(200));
        run.shows("Keep a history of your transcripts?");
    }
    run.send(DOWN);
    run.send(UP);
    run.listening();
    run.send(ENTER);
    run.home_again();
    run.finish(QUICK);
    run.shows("A quick video");
    run.send(ESC);
    assert_eq!(run.ends().0, Some(0));

    run.begin(&[], &[]);
    run.shows("A quick video");
    run.send(ESC);
    assert_eq!(run.ends().0, Some(0));
    run.nothing_left(&[]);
}

/// From the front page to History, and then to its search.
fn search(run: &mut Run) {
    run.send("/");
    run.shows("Type / to search ");
    run.send("/");
    run.shows("Search your transcripts");
}

#[test]
fn a_finished_transcript_is_kept_and_opens_again() {
    let mut run = Run::keeping(&[]);
    run.finish(QUICK);
    run.shows("Recent ");
    run.shows("A quick video");
    run.shows("  today ");
    assert_eq!(kept(&run), (1, 1));

    // Opened, it says where it came from. YouTube isn't asked again.
    let lookups = run.lookups();
    run.send(DOWN);
    run.shows("Open   ?  More");
    run.send(ENTER);
    run.shows("From your history: ");
    run.shows("Hello there.");
    run.shows("2 ");
    run.shows("Del  Delete");
    // Back to the same place, and from there to the box.
    run.send(ESC);
    run.shows("Open   ?  More");
    run.send(ENTER);
    run.shows("From your history: ");
    run.send(ESC);
    run.shows("Open   ?  More");
    run.send(ESC);
    run.shows("Esc  Quit");
    assert_eq!(run.lookups(), lookups);
    run.send(ESC);
    let (code, written) = run.ends();
    assert_eq!(code, Some(0));
    restored(&written);
    // q from an opened one quits altogether.
    run.begin(&[], &[]);
    run.home_again();
    run.send(DOWN);
    run.send(ENTER);
    run.shows("From your history: ");
    run.send("q");
    assert_eq!(run.ends().0, Some(0));
    run.nothing_left(&[]);
    // Closed, the one file is all there is, beside Options' own (it notes
    // that "What's new" has been seen).
    let files: Vec<String> = files_in(file(&run).parent().unwrap())
        .into_iter()
        .filter(|f| !f.ends_with("/options"))
        .collect();
    assert_eq!(files, [file(&run).display().to_string()]);
    assert_eq!(kept(&run), (1, 1));
}

#[test]
fn pasting_a_video_you_have_asks_first() {
    let mut run = Run::keeping(&[]);
    run.finish(QUICK);
    let lookups = run.lookups();

    // However it's linked to. Esc goes back, with the link kept.
    run.go("https://youtu.be/quickvideo_?si=x");
    run.shows(HAVE_IT);
    run.shows("Last time: the video's own captions, ");
    run.shows("2  Again, locally with Parakeet");
    run.shows("4  Again, the video's own captions");
    run.send(ESC);
    run.shows("Recent ");
    run.shows("https://youtu.be/quickvideo_?si=x");
    assert_eq!(run.lookups(), lookups);

    // 1 opens the saved one.
    run.send(ENTER);
    run.shows(HAVE_IT);
    run.send("1");
    run.shows("From your history: ");
    assert_eq!(run.lookups(), lookups);
    run.send(ESC);
    run.home_again();

    // 4 gets the captions again, and keeps both.
    run.go(QUICK);
    run.shows(HAVE_IT);
    run.send("4");
    run.shows("Hello there.");
    run.shows("Esc  Back");
    run.send(ESC);
    run.shows(" ×2 ");
    assert_eq!(run.lookups(), lookups + 1);
    assert_eq!(kept(&run), (2, 2));
    // Recent has the video once.
    let now = common::screen(&run.written).join("\n");
    assert_eq!(now.matches("A quick video").count(), 1, "{now}");

    // 3, when YouTube has no automatic transcript. Nothing else is tried.
    run.go(QUICK);
    run.shows("You already have 2 of this one:");
    run.send("4");
    run.shows("This video has no automatic transcript from YouTube.");
    run.shows("watch?v=quickvideo_");
    run.send(ESC);
    run.home_again();
    assert_eq!(kept(&run), (2, 2));

    // q quits from the question.
    run.go(QUICK);
    run.shows("You already have 2 of this one:");
    run.send("q");
    let (code, written) = run.ends();
    assert_eq!(code, Some(0));
    restored(&written);
    // Nothing was listened to, so nothing says it was.
    let after = written.rsplit("\x1b[?1049l").next().unwrap();
    assert!(!after.contains("ranscribing on"), "{after}");
    run.nothing_left(&[]);
}

/// Listening here is what's asked for, so captions aren't fetched. It needs
/// the speech model, whose download never ends.
#[test]
fn again_by_listening_goes_straight_to_it() {
    let mut run = Run::keeping(&[]);
    run.finish(QUICK);
    run.go(QUICK);
    run.shows(HAVE_IT);
    run.send("2");
    run.shows("Getting speech model");
    run.shows("skipped");
    let pids = run.pids();
    run.send(ESC);
    run.shows("• Stopped. Nothing was kept from that video.");
    run.nothing_left(&pids);
    assert_eq!(kept(&run), (1, 1));
    // And with -t that's been said, so there's nothing to ask.
    run.send(ESC);
    assert_eq!(run.ends().0, Some(0));
    run.begin(&[], &["-t"]);
    run.home_again();
    run.go(QUICK);
    run.shows("Getting speech model");
    let pids = run.pids();
    run.send("q");
    assert_eq!(run.ends().0, Some(130));
    run.nothing_left(&pids);
}

#[test]
fn a_video_with_no_captions_says_so_when_only_they_will_do() {
    let mut run = Run::keeping(&[]);
    run.finish(QUICK);
    // As if it had them last time.
    db(&run)
        .execute("UPDATE transcripts SET video_id = 'nocaptions_'", [])
        .unwrap();
    run.go("https://youtu.be/nocaptions_");
    run.shows(HAVE_IT);
    run.send("4");
    run.shows("This video has no captions of its own.");
    run.shows("https://youtu.be/nocaptions_");
    let now = common::screen(&run.written).join("\n");
    assert!(!now.contains("--report"), "{now}");
}

/// It's what was chosen, so it's taken as it comes, and nothing else is tried
/// if there's nothing there.
#[test]
fn youtubes_own_transcript_and_no_other_is_what_is_got() {
    let mut run = Run::keeping(&[]);
    run.finish("https://youtu.be/plainauto__");
    run.go("https://youtu.be/plainauto__");
    run.shows(HAVE_IT);
    run.send("3");
    run.shows("never once stops for breath");
    run.shows("YouTube's automatic transcript (en)");
    run.shows("skipped");
    run.send(ESC);
    run.shows(" ×2 ");

    run.finish("https://youtu.be/emptyauto__");
    run.go("https://youtu.be/emptyauto__");
    run.shows(HAVE_IT);
    run.send("3");
    run.shows("This video has no automatic transcript from YouTube.");
    run.send(ESC);
    run.home_again();
    run.send(ESC);
    let (code, written) = run.ends();
    assert_eq!(code, Some(0));
    let after = written.rsplit("\x1b[?1049l").next().unwrap();
    assert!(after.contains("An empty one"), "{after}");
    assert!(!after.contains("ranscribing on"), "{after}");
    run.nothing_left(&[]);
}

#[test]
fn choosing_an_older_copy_makes_it_the_one_to_use() {
    let mut run = Run::keeping(&[]);
    run.finish(QUICK);
    db(&run)
        .execute_batch(
            "UPDATE transcripts SET title = 'The older copy',
             transcribed_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-2 hours')",
        )
        .unwrap();
    run.go(QUICK);
    run.shows(HAVE_IT);
    run.send("4");
    // Not the Back on the question's own keys, which is there already.
    run.shows("Hello there.");
    run.shows("Esc  Back");
    run.send(ESC);
    run.shows(" ×2 ");
    run.shows("A quick video");
    run.go(QUICK);
    run.shows("You already have 2 of this one:");
    run.shows("default");
    run.send("2");
    run.shows("From your history: ");
    run.shows("The older copy");
    run.send(ESC);
    // Recent has that one now.
    run.shows("The older copy");
    run.shows_no("A quick video");
    run.send(ESC);
    assert_eq!(run.ends().0, Some(0));
}

#[test]
fn a_link_on_the_command_line_asks_too() {
    let mut run = Run::new();
    // Nothing is kept before it's been said to, and nothing is asked on the
    // command line, or printed.
    run.begin(&[], &[QUICK]);
    run.shows("Hello there.");
    run.send("q");
    assert_eq!(run.ends().0, Some(0));
    run.begin(&[], &["--print", QUICK]);
    assert_eq!(run.ends().0, Some(0));
    // Not even a file for one.
    assert!(!file(&run).exists());
    // Once it has been, it is.
    run.begin(&[], &[]);
    run.welcome("1");
    run.send(ESC);
    run.ends();
    run.begin(&[], &[QUICK]);
    run.shows("Hello there.");
    run.send("q");
    assert_eq!(run.ends().0, Some(0));
    assert_eq!(kept(&run), (1, 1));

    let lookups = run.lookups();
    for leave in [ESC, "q", "\x03", "\x7f"] {
        // Just its id will do.
        run.begin(&[], &[if leave == "q" { "quickvideo_" } else { QUICK }]);
        run.shows(HAVE_IT);
        run.send(leave);
        let (code, written) = run.ends();
        assert_eq!(code, Some(0));
        restored(&written);
        let after = written.rsplit("\x1b[?1049l").next().unwrap();
        assert!(!after.contains('✗'), "{after:?}");
    }
    // The file that's asked for is made from it too.
    let folder = run.home.path().join("saved").display().to_string();
    run.begin(&[], &["--save", &folder, QUICK]);
    run.shows(HAVE_IT);
    run.send("1");
    run.shows("From your history: ");
    run.shows("saved to");
    run.send(ESC);
    let (code, written) = run.ends();
    assert_eq!(code, Some(0));
    assert!(written.contains("Saved to"), "{written}");
    let saved = run.file("saved/A quick video.txt");
    assert!(saved.contains("Hello there."), "{saved}");
    assert!(saved.contains("https://www.youtube.com/watch?v=quickvideo_"));
    assert_eq!(run.lookups(), lookups);
    run.nothing_left(&[]);
}

/// "Also save a text file" in Options saves one from `transclip <link>` on
/// screen too, making the folder if it's missing, as `--save` does. Only on
/// a Mac, where Documents is in the home folder the test gives it.
#[cfg(target_os = "macos")]
#[test]
fn options_saves_a_text_file_from_a_link_given_straight_away() {
    let mut run = Run::new();
    let app = run
        .home
        .path()
        .join("Library/Application Support/transclip");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(app.join("options"), "save_to = documents\n").unwrap();
    run.begin(&[], &[QUICK]);
    run.shows("Hello there.");
    run.send("q");
    assert_eq!(run.ends().0, Some(0));
    let saved = run.file("Documents/A quick video.txt");
    assert!(saved.contains("Hello there."), "{saved}");
}

#[test]
fn searching_finds_it_and_opens_it_there() {
    let mut run = Run::keeping(&[]);
    run.finish(QUICK);
    search(&mut run);
    // Or yesterday, if it's gone midnight since.
    run.until("a day", |_, now| {
        now.contains("Today") || now.contains("Yesterday")
    });
    run.send("zebra");
    run.shows("No transcripts mention \"zebra\"");
    run.send(ESC);
    run.shows("Search your transcripts");
    run.send("hel");
    run.shows("1 transcript mentions \"hel\"");
    run.shows("1 match");
    run.send(ENTER);
    run.shows("From your history: ");
    run.shows("1 of 1 match for \"hel\"");
    run.shows("n  Next match");
    run.send("n");
    // Back to what was found, with the search kept.
    run.send(ESC);
    run.shows("1 transcript mentions \"hel\"");
    run.send("lo");
    run.shows("1 transcript mentions \"hello\"");
    run.send(ESC);
    run.shows("Search your transcripts");
    run.send(ESC);
    run.shows("Type / to search ");
    run.send(ESC);
    run.shows("Recent ");
    // q is typing in a search, and Ctrl-C always quits.
    search(&mut run);
    run.send("zq");
    run.shows("No transcripts mention \"zq\"");
    run.send("\x03");
    let (code, written) = run.ends();
    assert_eq!(code, Some(0));
    restored(&written);
    run.nothing_left(&[]);
}

/// Neither answer is chosen at first, so an Enter on its way as Transclip
/// opens, or pressed at once, says neither yes nor no. Nor does a number
/// straight after a key. It's asked again next time.
#[test]
fn the_first_question_is_not_answered_by_a_stray_key() {
    let mut run = Run::new();
    run.begin(&[], &[]);
    // After it has asked the terminal whether it's dark, whose answer would
    // be read past an Enter typed before it.
    run.until("its question to the terminal", |run, _| {
        run.written.windows(3).any(|w| w == b"\x1b[c")
    });
    run.send(ENTER);
    run.shows("Keep a history of your transcripts?");
    run.send(ENTER);
    run.listening();
    run.send(ENTER);
    // On its own, not together with the Enter, but too soon after it.
    std::thread::sleep(Duration::from_millis(150));
    run.send("1");
    run.listening();
    run.shows("Keep a history of your transcripts?");
    run.send("q");
    assert_eq!(run.ends().0, Some(0));
    let said: i64 = db(&run)
        .query_row("SELECT count(*) FROM settings", [], |r| r.get(0))
        .unwrap();
    assert_eq!(said, 0);
    // An arrow chooses one, and Enter then answers.
    run.begin(&[], &[]);
    run.shows("Keep a history of your transcripts?");
    run.send(DOWN);
    // Transclip counts its half second from when it read the arrow, which on
    // a busy machine can be well after it was sent. Go is only shown once an
    // answer is chosen, so count from when it shows.
    run.shows("⏎  Go");
    run.listening();
    run.send(ENTER);
    run.home_again();
    let said: String = db(&run)
        .query_row("SELECT value FROM settings", [], |r| r.get(0))
        .unwrap();
    assert_eq!(said, "on");
}

/// Del on a transcript, new or opened again, puts it in the bin at once, from
/// where it can be put back.
#[test]
fn deleting_one_puts_it_in_the_bin() {
    let mut run = Run::keeping(&[]);
    run.go(QUICK);
    run.shows("Hello there.");
    run.until("saved", |run, _| kept(run) == (1, 1));
    // Text that's pasted as so many keys doesn't delete.
    for pasted in ["x and more\r", "\rx", "xx"] {
        run.send(pasted);
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(kept(&run), (1, 1));
    }
    run.send(DEL);
    run.home_again();
    run.shows("In the bin until ");
    run.shows_no("Recent ");
    assert_eq!((kept(&run), binned(&run)), ((0, 0), 1));

    // Back from the bin, as it was.
    run.send("b");
    run.shows("1 thing. Each goes for good after 30 days.");
    run.shows("A quick video");
    run.send(ENTER);
    run.shows("Back in History, as it was.");
    assert_eq!((kept(&run), binned(&run)), ((1, 1), 0));
    run.send(ESC);
    run.shows("Recent ");

    // The Mac's own delete key is Backspace.
    run.send(DOWN);
    run.send(ENTER);
    run.shows("From your history: ");
    run.send("\x7f");
    run.shows("In the bin until ");
    assert_eq!((kept(&run), binned(&run)), ((0, 0), 1));

    // Pasted again, it's offered back.
    run.go(QUICK);
    run.shows("YOU'VE HAD THIS ONE");
    run.shows("In the bin since today");
    run.shows("Avoids the wait for a new transcript");
    run.send("1");
    run.shows("From your history: ");
    assert_eq!((kept(&run), binned(&run)), ((1, 1), 0));
    run.send("q");
    assert_eq!(run.ends().0, Some(0));
}

/// Made again: the old one stays in the bin, or goes once there's a new one.
#[test]
fn one_in_the_bin_can_be_made_again() {
    let mut run = Run::keeping(&[]);
    run.go(QUICK);
    run.shows("Hello there.");
    run.until("saved", |run, _| kept(run) == (1, 1));
    run.send(DEL);
    run.shows("In the bin until ");
    run.go(QUICK);
    run.shows("YOU'VE HAD THIS ONE");
    run.send("2");
    run.shows("Hello there.");
    run.until("saved", |run, _| kept(run) == (1, 1));
    assert_eq!(binned(&run), 1);
    run.send(DEL);
    run.shows("In the bin until ");
    assert_eq!((kept(&run), binned(&run)), ((0, 0), 2));
    run.go(QUICK);
    run.shows("YOU'VE HAD THIS ONE");
    run.send("3");
    run.shows("Hello there.");
    run.until("saved", |run, _| kept(run) == (1, 1));
    run.until("wiped", |run, _| binned(run) == 0);
    run.send("q");
    assert_eq!(run.ends().0, Some(0));
}

/// What's been in the bin for long enough goes as Transclip opens.
#[test]
fn the_bin_is_cleared_on_opening() {
    let mut run = Run::keeping(&[]);
    run.finish(QUICK);
    run.send("/");
    run.shows("Type / to search ");
    run.send(DEL);
    run.shows("In the bin until ");
    run.send(ESC);
    run.home_again();
    run.send(ESC);
    run.ends();
    let age = |run: &Run, days: u32| {
        let ago = format!("-{days} days");
        let sql = "UPDATE bin SET deleted_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now', ?1)";
        assert_eq!(db(run).execute(sql, [ago]).unwrap(), 1);
    };
    for (days, left) in [(28, 1), (31, 0)] {
        age(&run, days);
        run.begin(&[], &[]);
        run.home_again();
        assert_eq!(binned(&run), left, "{days}");
        run.send(ESC);
        run.ends();
    }
}

/// As it starts: keys lit in their words under the page, with nothing said
/// twice.
#[test]
fn keys_are_in_their_words_unless_options_says() {
    let mut run = Run::new();
    run.keys_beside = false;
    run.begin(&[], &[]);
    run.welcome("1");
    run.go(QUICK);
    run.shows("Hello there.");
    run.shows("Copy");
    run.shows_no("Save");
    run.shows_no("Quit");
    run.send(ESC);
    run.shows("/ History    Options    ? More");
    run.send(ESC);
    assert_eq!(run.ends().0, Some(0));
}

#[test]
fn nothing_is_kept_after_no_thanks() {
    let mut run = Run::start(&[]);
    run.finish(QUICK);
    run.shows_no("Recent ");
    run.finish(QUICK);
    run.send(ESC);
    assert_eq!(run.ends().0, Some(0));
    run.begin(&[], &[QUICK]);
    run.shows("Hello there.");
    run.send("q");
    assert_eq!(run.ends().0, Some(0));
    assert_eq!(kept(&run), (0, 0));
}

/// Even when that can't be written down, because another program has it.
#[test]
fn no_thanks_is_kept_to_for_the_run_whatever_happens() {
    let mut run = Run::new();
    run.begin(&[], &[]);
    run.shows("Keep a history of your transcripts?");
    let other = db(&run);
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    run.listening();
    run.send("2");
    run.home_again();
    other.execute_batch("ROLLBACK").unwrap();
    run.finish(QUICK);
    run.shows_no("Recent ");
    run.send(ESC);
    let (code, written) = run.ends();
    assert_eq!(code, Some(0));
    assert_eq!(kept(&run), (0, 0));
    // By the end it could be written down, so there's nothing to say, and it
    // isn't asked again.
    let after = written.rsplit("\x1b[?1049l").next().unwrap();
    assert!(!after.contains("Couldn't"), "{after}");
    run.begin(&[], &[]);
    run.home_again();
    run.send(ESC);
    run.ends();
}

/// With no video done in between.
#[test]
fn no_thanks_is_written_down_on_leaving_if_it_could_not_be_before() {
    let mut run = Run::new();
    run.begin(&[], &[]);
    run.shows("Keep a history of your transcripts?");
    let other = db(&run);
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    run.listening();
    run.send("2");
    run.home_again();
    other.execute_batch("ROLLBACK").unwrap();
    run.send(ESC);
    let (code, written) = run.ends();
    assert_eq!(code, Some(0));
    let after = written.rsplit("\x1b[?1049l").next().unwrap();
    assert!(!after.contains("Couldn't"), "{after}");
    run.begin(&[], &[]);
    run.home_again();
    run.finish(QUICK);
    run.shows_no("Recent ");
    assert_eq!(kept(&run), (0, 0));
}

#[test]
fn no_thanks_that_is_never_written_down_says_so() {
    let mut run = Run::new();
    run.begin(&[], &[]);
    run.shows("Keep a history of your transcripts?");
    let other = db(&run);
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    run.listening();
    run.send("2");
    run.home_again();
    run.send(ESC);
    let (code, written) = run.ends();
    assert_eq!(code, Some(0));
    let after = written.rsplit("\x1b[?1049l").next().unwrap();
    let said =
        "Couldn't save your answer: another program is using it. You'll be asked again next time";
    assert!(after.contains(said), "{after}");
    other.execute_batch("ROLLBACK").unwrap();
    run.begin(&[], &[]);
    run.shows("Keep a history of your transcripts?");
}

/// Two copies open at once, and the first answer couldn't be written. The last
/// answer stands.
#[test]
fn what_was_said_since_is_not_written_over() {
    for (first, last, off) in [("1", "2", true), ("2", "1", false)] {
        let mut one = Run::new();
        one.begin(&[], &[]);
        one.shows("Keep a history of your transcripts?");
        let locked = db(&one);
        locked.execute_batch("BEGIN IMMEDIATE").unwrap();
        one.listening();
        one.send(first);
        one.home_again();
        locked.execute_batch("ROLLBACK").unwrap();
        let mut other = Run::new();
        std::mem::swap(&mut one.home, &mut other.home);
        other.begin(&[], &[]);
        other.welcome(last);
        other.send(ESC);
        other.ends();
        one.send(ESC);
        assert_eq!(one.ends().0, Some(0));
        let said: String = db(&other)
            .query_row("SELECT value FROM settings", [], |r| r.get(0))
            .unwrap();
        assert_eq!(said == "off", off, "{first} and then {last}");
    }
}

/// Two copies open at once, and the last answer couldn't be written when it
/// was given. It's written on leaving, over the one given before it.
#[test]
fn the_last_answer_is_written_over_one_given_before_it() {
    for (first, last, off) in [("1", "2", true), ("2", "1", false)] {
        let mut one = Run::new();
        one.begin(&[], &[]);
        one.shows("Keep a history of your transcripts?");
        let locked = db(&one);
        let mut other = Run::new();
        std::mem::swap(&mut one.home, &mut other.home);
        other.begin(&[], &[]);
        other.welcome(first);
        other.send(ESC);
        other.ends();
        locked.execute_batch("BEGIN IMMEDIATE").unwrap();
        one.listening();
        one.send(last);
        one.home_again();
        locked.execute_batch("ROLLBACK").unwrap();
        one.send(ESC);
        let (code, written) = one.ends();
        assert_eq!(code, Some(0));
        let after = written.rsplit("\x1b[?1049l").next().unwrap();
        assert!(!after.contains("Couldn't"), "{after}");
        let said: String = db(&other)
            .query_row("SELECT value FROM settings", [], |r| r.get(0))
            .unwrap();
        assert_eq!(said == "off", off, "{first} and then {last}");
    }
}

/// What's said of the video is in the terminal before it waits on leaving to
/// write an answer down, so that Ctrl-C in the wait doesn't lose it.
#[test]
fn ctrl_c_while_it_waits_on_leaving_keeps_what_was_said() {
    // The wait is a second at most, so on a busy computer Ctrl-C may come too
    // late: then it's tried again.
    for _ in 0..3 {
        let mut run = Run::new();
        run.begin(&[], &[]);
        run.shows("Keep a history of your transcripts?");
        let other = db(&run);
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        run.listening();
        run.send("2");
        run.home_again();
        run.go(QUICK);
        run.shows("Hello there.");
        run.send("q");
        // As soon as the screen has closed.
        let start = Instant::now();
        while !String::from_utf8_lossy(&run.written).contains("\x1b[?1049l") {
            assert!(start.elapsed() < Duration::from_secs(20), "never closed");
            std::thread::sleep(Duration::from_millis(5));
            run.read();
        }
        run.send("\x03");
        let (code, written) = run.ends();
        other.execute_batch("ROLLBACK").unwrap();
        let after = written.rsplit("\x1b[?1049l").next().unwrap();
        assert!(after.contains("A quick video"), "{after}");
        assert!(after.contains("Transcription taken from"), "{after}");
        // Ended by Ctrl-C, in the wait.
        if code == Some(130) {
            return;
        }
    }
    panic!("Ctrl-C never came while it waited");
}

/// Kept before it was asked whether to keep them, as a file from a test build
/// of History can be.
fn kept_before_it_was_asked() -> Run {
    let mut run = Run::keeping(&[]);
    run.finish(QUICK);
    run.send(ESC);
    run.ends();
    db(&run).execute("DELETE FROM settings", []).unwrap();
    run
}

/// "No thanks", with some kept before it was asked, asks about those. Kept,
/// which is what's highlighted, they can still be found, opened and deleted.
/// Nothing new is kept.
#[test]
fn no_thanks_keeps_those_kept_before_if_asked_to() {
    let mut run = kept_before_it_was_asked();
    run.begin(&[], &[]);
    run.shows("Keep a history of your transcripts?");
    run.listening();
    run.send("2");
    run.shows("1 transcript was kept before you were asked.");
    run.shows("If you keep it, it stays in History");
    run.listening();
    run.send(ENTER);
    run.home_again();
    run.shows("Recent ");
    // A video that's there is just done again, and not kept.
    run.finish(QUICK);
    assert_eq!(kept(&run), (1, 1));
    search(&mut run);
    run.send("hello");
    run.shows("mentions");
    run.send(ENTER);
    run.shows("1 of 1 match");
    run.send(DEL);
    run.until("deleted", |run, _| kept(run) == (0, 0));
    run.send("\x03");
    run.ends();
    // "No thanks" stands, and isn't asked again.
    run.begin(&[], &[]);
    run.home_again();
    run.shows_no("Recent ");
    run.send(ESC);
    run.ends();
}

/// 2 deletes them. Quitting there, with Esc or q, keeps them.
#[test]
fn no_thanks_deletes_those_kept_before_only_if_asked_to() {
    for leave in ["2", ESC, "q"] {
        let mut run = kept_before_it_was_asked();
        run.begin(&[], &[]);
        run.shows("Keep a history of your transcripts?");
        run.listening();
        run.send("2");
        run.shows("kept before you were asked.");
        run.listening();
        run.send(leave);
        if leave == "2" {
            run.home_again();
            run.shows_no("Recent ");
            run.send(ESC);
        }
        assert_eq!(run.ends().0, Some(0), "{leave:?}");
        let want = if leave == "2" { (0, 0) } else { (1, 1) };
        assert_eq!(kept(&run), want, "{leave:?}");
        let said: String = db(&run)
            .query_row("SELECT value FROM settings", [], |r| r.get(0))
            .unwrap();
        assert_eq!(said, "off", "{leave:?}");
        // Not asked again.
        run.begin(&[], &[]);
        run.home_again();
        if leave != "2" {
            run.shows("Recent ");
        }
        run.send(ESC);
        run.ends();
    }
}

/// A key pressed again straight after "No thanks", or held down so that it
/// repeats, or Enter in the same way, isn't an answer to the question about
/// those kept: it was for the one before. Only one after a pause is.
#[test]
fn a_key_pressed_again_or_held_does_not_delete_them() {
    for again in ["2", ENTER] {
        let mut run = kept_before_it_was_asked();
        run.begin(&[], &[]);
        run.shows("Keep a history of your transcripts?");
        run.listening();
        run.send("2");
        run.shows("kept before you were asked.");
        // Past the half second, as a key held down repeats.
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(1200) {
            run.send(again);
            std::thread::sleep(Duration::from_millis(40));
        }
        run.listening();
        run.shows("kept before you were asked.");
        assert_eq!(kept(&run), (1, 1), "{again:?}");
        run.send(ESC);
        assert_eq!(run.ends().0, Some(0));
        assert_eq!(kept(&run), (1, 1), "{again:?}");
    }
}

/// Enter does what's highlighted: opens the saved one, without asking YouTube.
#[test]
fn enter_at_a_video_you_have_opens_the_saved_one() {
    let mut run = Run::keeping(&[]);
    run.finish(QUICK);
    let lookups = run.lookups();
    run.go(QUICK);
    run.shows(HAVE_IT);
    run.send(ENTER);
    run.shows("From your history: ");
    assert_eq!(run.lookups(), lookups);
    assert_eq!(kept(&run), (1, 1));
    run.send("q");
    run.ends();
}

/// With q while a video's worked on as well, which ends it there and then.
#[test]
fn an_answer_is_written_down_before_a_video_is_started() {
    let mut run = Run::new();
    run.begin(&[], &[]);
    run.shows("Keep a history of your transcripts?");
    let other = db(&run);
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    run.listening();
    run.send("2");
    run.home_again();
    // It still can't be, so it's said when it ends.
    run.go(SLOW);
    let pids = run.started();
    run.send(ESC);
    run.shows("Stopped.");
    other.execute_batch("ROLLBACK").unwrap();
    run.go(SLOW);
    let again = run.started();
    // Already, while it's worked on.
    let said: String = db(&run)
        .query_row("SELECT value FROM settings", [], |r| r.get(0))
        .unwrap();
    assert_eq!(said, "off");
    run.send("q");
    let (code, written) = run.ends();
    assert_eq!(code, Some(130));
    run.nothing_left(&[pids, again].concat());
    let after = written.rsplit("\x1b[?1049l").next().unwrap();
    assert!(!after.contains("your answer"), "{after}");
}

#[test]
fn an_answer_that_cannot_be_written_is_said_if_a_video_is_quit() {
    let mut run = Run::new();
    run.begin(&[], &[]);
    run.shows("Keep a history of your transcripts?");
    let other = db(&run);
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    run.listening();
    run.send("2");
    run.home_again();
    run.go(SLOW);
    let pids = run.started();
    run.send("q");
    let (code, written) = run.ends();
    assert_eq!(code, Some(130));
    run.nothing_left(&pids);
    let after = written.rsplit("\x1b[?1049l").next().unwrap();
    assert!(after.contains("Couldn't save your answer"), "{after}");
    other.execute_batch("ROLLBACK").unwrap();
}

/// A transcript that couldn't be saved while another program had the file is
/// saved at the end, with the answer that couldn't be written down either.
#[test]
fn one_not_saved_while_the_file_was_busy_is_saved_at_the_end() {
    let mut run = Run::new();
    run.begin(&[], &[]);
    run.shows("Keep a history of your transcripts?");
    let other = db(&run);
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    run.listening();
    run.send("1");
    run.home_again();
    run.finish(QUICK);
    other.execute_batch("ROLLBACK").unwrap();
    run.send(ESC);
    let (code, written) = run.ends();
    assert_eq!(code, Some(0));
    let after = written.rsplit("\x1b[?1049l").next().unwrap();
    assert!(!after.contains("Couldn't save"), "{after}");
    let said: String = db(&run)
        .query_row("SELECT value FROM settings", [], |r| r.get(0))
        .unwrap();
    assert_eq!(said, "on");
    let kept: i64 = db(&run)
        .query_row("SELECT count(*) FROM transcripts", [], |r| r.get(0))
        .unwrap();
    assert_eq!(kept, 1);
}

/// A key sent right behind Enter, as a slow connection bunches them.
#[test]
fn keys_right_behind_enter_are_for_what_it_opens() {
    // Ctrl-C quits, from Recent and from a search.
    let mut run = Run::keeping(&[]);
    run.finish(QUICK);
    run.send(DOWN);
    run.shows("Open   ?  More");
    run.send("\r\x03");
    assert_eq!(run.ends().0, Some(0));
    let opened = |run: &Run| String::from_utf8_lossy(&run.written).contains("From your history: ");
    assert!(!opened(&run));
    let history = |run: &mut Run| {
        run.begin(&[], &[]);
        run.home_again();
        search(run);
    };
    history(&mut run);
    run.send("hello\r\x03");
    assert_eq!(run.ends().0, Some(0));
    assert!(!opened(&run));
    // Anything else doesn't change the search it comes back to.
    for behind in [ESC, DOWN, "\x1b[200~pasted\x1b[201~"] {
        history(&mut run);
        run.send(&format!("hello\r{behind}"));
        run.shows("From your history: ");
        run.send(ESC);
        run.shows("1 transcript mentions \"hello\"");
        // And stays so.
        std::thread::sleep(Duration::from_millis(400));
        run.shows("1 transcript mentions \"hello\"");
        run.send("\x03");
        assert_eq!(run.ends().0, Some(0));
    }
}

/// H goes to History's list, where s sorts at once. A link that's pasted there
/// or on the home screen is never taken for it.
#[test]
fn h_opens_history_ready_to_sort() {
    let mut run = Run::keeping(&[]);
    run.finish(QUICK);
    run.shows("O  Options");
    run.send("h");
    run.shows("Type / to search 1 transcript ");
    run.send("s");
    run.shows("SORT BY");
    run.send(ESC);
    run.shows_no("SORT BY");
    run.send(ESC);
    run.home_again();
    // From the search, there's a way to the list.
    search(&mut run);
    run.shows("↓  List");
    run.send(ESC);
    run.shows("Type / to search ");
    run.send(ESC);
    run.home_again();
    // A link's first letter is an h too. When the rest of it comes, however
    // late, it's all in the box.
    run.send("h");
    run.shows("Type / to search 1 transcript ");
    run.send("ttps://youtu.be/");
    run.shows("https://youtu.be/");
    run.shows("My files");
    run.send("abc");
    run.shows("https://youtu.be/abc ");
    run.send(ESC);
    run.home_again();
    // Typed by hand.
    run.send("h");
    run.shows("Type / to search 1 transcript ");
    for c in ["t", "t", "p", "s", ":", "/", "/", "x"] {
        run.send(c);
        std::thread::sleep(std::time::Duration::from_millis(30));
    }
    run.shows("https://x ");
    run.send("\x03");
    assert_eq!(run.ends().0, Some(0));
}

/// Gone by the time it's opened, and it was the only one.
#[test]
fn one_deleted_elsewhere_says_so_on_the_home_screen() {
    for from_history in [true, false] {
        let mut run = Run::keeping(&[]);
        run.finish(QUICK);
        // History's keys, while its search box has them, or the home screen's.
        match from_history {
            true => search(&mut run),
            false => run.send(DOWN),
        }
        run.shows(if from_history {
            "Open   ↓  List"
        } else {
            "Open   ?  More"
        });
        db(&run).execute("DELETE FROM transcripts", []).unwrap();
        run.send(ENTER);
        run.shows("That transcript isn't in your history any more.");
        run.shows("Paste a link");
        let now = common::screen(&run.written).join("\n");
        assert!(!now.contains("--report"), "{now}");
        run.send("\x03");
        assert_eq!(run.ends().0, Some(0));
    }
}

#[test]
fn n_goes_to_the_next_match() {
    let mut run = Run::keeping(&[]);
    run.go("https://youtu.be/twohellos__");
    run.shows("Hello again.");
    run.send(ESC);
    run.shows("Recent ");
    search(&mut run);
    run.send("hello");
    run.shows("2 matches");
    run.send(ENTER);
    run.shows("1 of 2 matches for \"hello\"");
    run.send("n");
    run.shows("2 of 2 matches");
    run.send("n");
    run.shows("1 of 2 matches");
    run.send("q");
    assert_eq!(run.ends().0, Some(0));
}

/// It stops the video, however quickly that's done.
#[test]
fn ctrl_c_right_behind_enter_stops_a_quick_video() {
    let mut run = Run::keeping(&[]);
    run.paste(QUICK);
    run.shows(QUICK);
    run.send("\r\x03");
    let (code, written) = run.ends();
    assert_eq!(code, Some(130));
    restored(&written);
    assert_eq!(kept(&run), (0, 0));
    run.nothing_left(&[]);
    // As quickly as can be: there's no yt-dlp, so it fails at once.
    std::fs::remove_file(run.bin.path().join("yt-dlp")).unwrap();
    run.begin(&[], &[]);
    run.home_again();
    run.paste(QUICK);
    run.shows(QUICK);
    run.send("\r\x03");
    assert_eq!(run.ends().0, Some(130));
}

/// Between videos nothing waits for the file: one not saved is tried again
/// only at the end, when the other program has likely finished.
#[test]
fn one_not_saved_is_not_tried_again_until_the_end() {
    let mut run = Run::new();
    run.begin(&[], &[]);
    run.welcome("1");
    let other = db(&run);
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    run.finish(QUICK);
    // The same video again: there's none saved to ask about.
    run.go(QUICK);
    run.shows("Hello there.");
    other.execute_batch("ROLLBACK").unwrap();
    run.send(ESC);
    run.home_again();
    run.send(ESC);
    let (code, written) = run.ends();
    assert_eq!(code, Some(0));
    let after = written.rsplit("\x1b[?1049l").next().unwrap();
    assert!(!after.contains("Couldn't save"), "{after}");
    assert_eq!(kept(&run).0, 2);
}

/// `transclip <link>` too: one not saved while another program had the file
/// is tried again as it closes.
#[test]
fn one_not_saved_from_a_link_is_saved_at_the_end() {
    let mut run = Run::new();
    run.begin(&[], &[]);
    run.welcome("1");
    run.send(ESC);
    assert_eq!(run.ends().0, Some(0));
    let other = db(&run);
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    run.begin(&[], &[QUICK]);
    run.shows("Hello there.");
    // Well past the second it waits for the file, so the first try has failed.
    std::thread::sleep(Duration::from_millis(3000));
    other.execute_batch("ROLLBACK").unwrap();
    run.send(ESC);
    let (code, written) = run.ends();
    assert_eq!(code, Some(0));
    assert!(!written.contains("Couldn't save"), "{written}");
    assert_eq!(kept(&run), (1, 1));
}

/// What matters most is what's said.
#[test]
fn a_transcript_that_is_not_saved_is_said_before_anything_smaller() {
    let mut run = Run::new();
    run.begin(&[], &[]);
    run.shows("Keep a history of your transcripts?");
    let other = db(&run);
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    run.listening();
    run.send("1");
    run.home_again();
    run.finish(QUICK);
    run.send(ESC);
    let (code, written) = run.ends();
    assert_eq!(code, Some(0));
    let after = written.rsplit("\x1b[?1049l").next().unwrap();
    let said = "Couldn't save to your history: another program is using it";
    assert!(after.contains(said), "{after}");
    assert_eq!(after.matches("Couldn't").count(), 1, "{after}");
    other.execute_batch("ROLLBACK").unwrap();
    assert_eq!(kept(&run), (0, 0));
}

/// Over SSH a transcript is copied through the terminal. Opening a saved one
/// copies it too, once, unless that's turned off.
#[test]
fn opening_one_copies_it_unless_that_is_turned_off() {
    use base64::Engine;
    let text = "A quick video\nhttps://www.youtube.com/watch?v=quickvideo_\n\nHello there.";
    let copy = base64::engine::general_purpose::STANDARD.encode(text);
    let copy = format!("\x1b]52;c;{copy}\x07");
    let mut run = Run::keeping(&[]);
    run.finish(QUICK);
    run.send(ESC);
    run.ends();
    run.over_ssh = true;
    for copies in [true, false] {
        run.copies = copies;
        let said = if copies {
            "Copied to your clipboard"
        } else {
            "Press c to copy"
        };
        // From Recent, from a search, and in place of doing it again.
        run.begin(&[], &[]);
        run.home_again();
        run.send(DOWN);
        run.send(ENTER);
        run.shows("From your history: ");
        run.shows(said);
        run.send(ESC);
        run.shows("Open   ?  More");
        search(&mut run);
        run.send("hello");
        run.shows("mentions");
        run.send(ENTER);
        run.shows("1 of 1 match");
        run.shows(said);
        run.send(ESC);
        run.shows("mentions");
        run.send(ESC);
        run.shows("Search your transcripts");
        run.send(ESC);
        run.shows("Type / to search ");
        run.send(ESC);
        run.shows("Recent ");
        run.go(QUICK);
        run.shows(HAVE_IT);
        run.send("1");
        run.shows("From your history: ");
        run.shows(said);
        run.send("q");
        let (code, written) = run.ends();
        assert_eq!(code, Some(0));
        let copied = written.matches(&copy).count();
        assert_eq!(copied, if copies { 3 } else { 0 });
        assert_eq!(written.matches("\x1b]52;").count(), copied);
        let after = written.rsplit("\x1b[?1049l").next().unwrap();
        let said = after.matches("Copied from your history: A quick video");
        assert_eq!(said.count(), copied, "{after}");
        assert_eq!(run.file("pbcopy"), "");
    }
}

/// In this computer's own time zone. These two are never on the same day.
#[test]
fn days_are_this_computers_own() {
    let mut run = Run::keeping(&[]);
    run.finish(QUICK);
    run.send(ESC);
    run.ends();
    let mut days = Vec::new();
    for zone in ["Pacific/Kiritimati", "Etc/GMT+12"] {
        run.zone = Some(zone);
        run.begin(&[], &[]);
        run.home_again();
        run.go(QUICK);
        run.shows("Last time: ");
        let now = common::screen(&run.written).join(" ");
        let words: Vec<&str> = now.split([' ', '│']).filter(|w| !w.is_empty()).collect();
        let now = words.join(" ");
        let day = now.split("Last time: ").nth(1).unwrap();
        days.push(day.split(" words").next().unwrap().to_string());
        run.send("\x03");
        run.ends();
    }
    assert_ne!(days[0], days[1]);
    assert!(days[0].contains(" 20"), "{days:?}");
}

/// The video's own language decides whether it can be listened to, not that
/// of its captions.
#[test]
fn a_video_in_another_language_is_not_put_forward_for_listening() {
    let mut run = Run::keeping(&[]);
    common::pretend_model(run.home.path());
    run.finish("https://youtu.be/frenchvideo");
    run.go("https://youtu.be/frenchvideo");
    run.shows(HAVE_IT);
    run.shows("English only");
    run.shows("only understands English");
    run.send(ESC);
    run.shows("Recent ");
    run.send(ESC);
    run.home_again();
    run.finish(QUICK);
    run.go(QUICK);
    run.shows(HAVE_IT);
    run.shows("makes a new transcript");
}

#[test]
fn only_finished_transcripts_are_kept() {
    let mut run = Run::keeping(&[]);
    // A plain answer, a failure, one that's stopped, and one that's quit.
    run.go("https://youtu.be/privatevid_");
    run.shows("That video is private.");
    run.paste("https://youtu.be/brokenvideo");
    run.send(ENTER);
    run.shows("--report");
    run.send(ESC);
    run.home_again();
    run.go(SLOW);
    let pids = run.started();
    run.send(ESC);
    run.shows("Stopped. Nothing was kept");
    run.nothing_left(&pids);
    run.go(SLOW);
    let pids = run.started();
    run.send("q");
    assert_eq!(run.ends().0, Some(130));
    run.nothing_left(&pids);
    assert_eq!(kept(&run), (0, 0));
}

/// The terminal going away, or being told to stop, the moment it's shown.
#[test]
fn it_is_kept_however_the_run_ends_after_that() {
    for how in ["q", "term", "hang up"] {
        let mut run = Run::keeping(&[]);
        run.send(ESC);
        run.ends();
        run.begin(&[], &[QUICK]);
        run.shows("Hello there.");
        match how {
            "q" => run.send("q"),
            "term" => run.quit(Some(libc::SIGTERM)),
            _ => run.hang_up(),
        }
        run.ends();
        // In the one file: nothing beside it is needed to read it.
        let copied = run.home.path().join("copied.db");
        std::fs::copy(file(&run), &copied).unwrap();
        let count: i64 = Connection::open(&copied)
            .unwrap()
            .query_row("SELECT count(*) FROM transcripts", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1, "{how}");
        assert_eq!(kept(&run), (1, 1), "{how}");
        run.nothing_left(&[]);
    }
}

/// A folder that may be made read-only, which then couldn't be deleted. Put
/// back however the test ends.
struct Unlock(PathBuf);

impl Drop for Unlock {
    fn drop(&mut self) {
        let all = std::fs::Permissions::from_mode(0o700);
        let _ = std::fs::set_permissions(&self.0, all);
    }
}

/// Whatever is wrong with the history, the transcript is still made, and what
/// was wrong is said once, at the end.
#[test]
fn trouble_with_the_history_never_stops_a_transcript() {
    let damage = |run: &Run| std::fs::write(file(run), "rubbish ".repeat(2000)).unwrap();
    let lock = |run: &Run| {
        let only = std::fs::Permissions::from_mode(0o500);
        std::fs::set_permissions(file(run).parent().unwrap(), only).unwrap();
        let only = std::fs::Permissions::from_mode(0o400);
        std::fs::set_permissions(file(run), only).unwrap();
    };
    let newer = |run: &Run| {
        db(run).pragma_update(None, "user_version", 99).unwrap();
    };
    let gone = |run: &Run| std::fs::remove_dir_all(file(run).parent().unwrap()).unwrap();
    type Way = (fn(&Run), &'static str);
    let ways: [Way; 4] = [
        (damage, "Couldn't open your history: its file is damaged"),
        (lock, "history: its file can't be changed"),
        (
            newer,
            "Couldn't open your history: a newer version of Transclip made it",
        ),
        (gone, ""),
    ];
    for (spoil, said) in ways {
        // Before it starts.
        let mut run = Run::keeping(&[]);
        let _unlock = Unlock(file(&run).parent().unwrap().to_path_buf());
        run.send(ESC);
        run.ends();
        spoil(&run);
        // A user who can write to it all the same (root, on a test computer)
        // can't try this one.
        let writable = std::fs::OpenOptions::new().write(true).open(file(&run));
        if said.ends_with("can't be changed") && writable.is_ok() {
            eprintln!("skipped: this user can write to a read-only file");
            continue;
        }
        run.begin(&[], &[QUICK]);
        run.shows("Hello there.");
        run.shows("Press c to copy");
        run.send("q");
        let (code, written) = run.ends();
        assert_eq!(code, Some(0), "{said}");
        restored(&written);
        let after = written.rsplit("\x1b[?1049l").next().unwrap();
        assert_eq!(
            after.matches("your history").count(),
            usize::from(!said.is_empty()),
            "{after}"
        );
        assert!(after.contains(said), "{after}");
        assert!(after.contains("A quick video"), "{after}");
        assert!(!after.contains("--report"), "{after}");
        run.nothing_left(&[]);

        // And while it runs: from the home screen, twice.
        let mut run = Run::keeping(&[]);
        let _unlock = Unlock(file(&run).parent().unwrap().to_path_buf());
        run.finish("https://youtu.be/anothervid_");
        spoil(&run);
        for _ in 0..2 {
            run.go(QUICK);
            run.until("the transcript", |_, now| {
                now.contains("Hello there.") || now.contains(HAVE_IT)
            });
            run.send("1");
            run.shows("Hello there.");
            run.send(ESC);
            run.home_again();
        }
        run.send(ESC);
        run.send(ESC);
        let (code, written) = run.ends();
        assert_eq!(code, Some(0), "{said}");
        let after = written.rsplit("\x1b[?1049l").next().unwrap();
        assert!(after.matches("your history").count() <= 1, "{after}");
        run.nothing_left(&[]);
    }
}

/// With --print, or piped: kept too, with nothing asked and not a word of it.
#[test]
fn printing_keeps_it_and_says_nothing_of_it() {
    let mut run = Run::keeping(&[]);
    run.send(ESC);
    run.ends();
    let print = |run: &Run| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_transclip"));
        command
            .args(["--no-copy", "--print", QUICK])
            .stdin(Stdio::null());
        common::surroundings(
            &mut command,
            run.bin.path(),
            run.home.path(),
            run.temp.path(),
        );
        let out = command.output().unwrap();
        assert_eq!(out.status.code(), Some(0));
        (
            String::from_utf8(out.stdout).unwrap(),
            String::from_utf8(out.stderr).unwrap(),
        )
    };
    let first = print(&run);
    assert_eq!(
        first.0,
        "A quick video\nhttps://youtu.be/quickvideo_\n\nHello there.\n".replace(
            "https://youtu.be/quickvideo_",
            "https://www.youtube.com/watch?v=quickvideo_"
        )
    );
    assert_eq!(kept(&run), (1, 1));
    // It's had already, and can't be kept, but what's printed is the same.
    assert_eq!(print(&run), first);
    assert_eq!(kept(&run), (2, 2));
    std::fs::write(file(&run), "rubbish ".repeat(2000)).unwrap();
    assert_eq!(print(&run), first);
    run.nothing_left(&[]);
}

/// What's in the history is nobody else's business.
#[test]
fn the_report_says_nothing_of_it() {
    let mut run = Run::keeping(&[]);
    run.finish(QUICK);
    run.send(ESC);
    run.ends();
    run.begin(&[], &["--report"]);
    let (code, written) = run.ends();
    assert_eq!(code, Some(0));
    for not in ["quick", "Hello", "istory", "transclip.db"] {
        assert!(!written.contains(not), "{not:?} in {written}");
    }
    // Nor is it deleted with the speech model.
    run.begin(&[], &["--delete-model"]);
    assert_eq!(run.ends().0, Some(0));
    assert_eq!(kept(&run), (1, 1));
}

/// The folder can be a link to somewhere with more room for the model. Deleting
/// that leaves the history where it can be found. So does a link to the folder
/// from before the rename, which is otherwise deleted.
#[test]
fn deleting_the_model_leaves_the_history_in_a_linked_folder() {
    for to in ["elsewhere", "yt-transcribe"] {
        let mut run = Run::new();
        let folder = file(&run).parent().unwrap().to_path_buf();
        let elsewhere = match to {
            "elsewhere" => run.home.path().join(to),
            _ => folder.with_file_name(to),
        };
        std::fs::create_dir_all(folder.parent().unwrap()).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &folder).unwrap();
        run.begin(&[], &[]);
        run.welcome("1");
        run.finish(QUICK);
        run.send(ESC);
        run.ends();
        common::pretend_model(run.home.path());
        let model = folder.join("models");
        assert!(model.exists() && folder.is_symlink(), "{to}");
        run.begin(&[], &["--delete-model"]);
        assert_eq!(run.ends().0, Some(0));
        assert!(!model.exists() && folder.is_symlink(), "{to}");
        assert_eq!(kept(&run), (1, 1), "{to}");
    }
}

/// The same for what's chosen in Options, with no history: the link stays,
/// so the choice is still found.
#[test]
fn deleting_the_model_leaves_the_options_in_a_linked_folder() {
    let mut run = Run::new();
    let elsewhere = run.home.path().join("elsewhere");
    let folder = file(&run).parent().unwrap().to_path_buf();
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::create_dir_all(folder.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &folder).unwrap();
    std::fs::write(
        elsewhere.join("options"),
        "icons = spaced\nkey_hints = beside\n",
    )
    .unwrap();
    common::pretend_model(run.home.path());
    let model = folder.join("models");
    assert!(model.exists());
    run.begin(&[], &["--delete-model"]);
    assert_eq!(run.ends().0, Some(0));
    assert!(!model.exists() && folder.is_symlink());
    assert_eq!(
        std::fs::read_to_string(folder.join("options")).unwrap(),
        "icons = spaced\nkey_hints = beside\n"
    );
}

/// Nor is the link taken away when it can't be seen whether there's a history.
#[test]
fn deleting_the_model_leaves_a_linked_folder_it_cannot_see_into() {
    let mut run = Run::new();
    // Nothing's written in that folder for it.
    run.keys_beside = false;
    let elsewhere = run.home.path().join("elsewhere");
    let folder = file(&run).parent().unwrap().to_path_buf();
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::create_dir_all(folder.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &folder).unwrap();
    let none = std::fs::Permissions::from_mode(0o000);
    std::fs::set_permissions(&elsewhere, none).unwrap();
    let unlock = Unlock(elsewhere.clone());
    // The runners' own user can see into anything.
    if std::fs::read_dir(&elsewhere).is_ok() {
        return;
    }
    run.begin(&[], &["--delete-model"]);
    run.ends();
    assert!(folder.is_symlink());
    // Nor when it's to somewhere that isn't there just now.
    drop(unlock);
    let away = run.home.path().join("away");
    std::fs::rename(&elsewhere, &away).unwrap();
    run.begin(&[], &["--delete-model"]);
    run.ends();
    assert!(folder.is_symlink());
    std::fs::rename(&away, &elsewhere).unwrap();
    // With none there, and nothing hidden, the link alone goes, as before.
    run.begin(&[], &["--delete-model"]);
    assert_eq!(run.ends().0, Some(0));
    assert!(!folder.is_symlink() && elsewhere.is_dir());
}

/// Two at once, as with two connections to the same Mac.
#[test]
fn two_at_once_both_keep_theirs() {
    let mut one = Run::keeping(&[]);
    let mut other = Run::new();
    std::mem::swap(&mut one.home, &mut other.home);
    other.begin(&[], &[]);
    other.home_again();
    other.finish("https://youtu.be/anothervid_");
    one.finish(QUICK);
    one.send(ESC);
    other.send(ESC);
    assert_eq!(one.ends().0, Some(0));
    assert_eq!(other.ends().0, Some(0));
    assert_eq!(kept(&other), (2, 2));
}

/// Esc then Return, pressed quickly over a slow link, come as Alt and Return.
/// That's going back, so it's yes to nothing: not to a link that's waiting, and
/// not to deleting everything.
#[test]
fn a_return_that_came_with_esc_is_yes_to_nothing() {
    let both = "\x1b\r";
    let mut run = Run::keeping(&[]);
    run.home_again();
    run.finish(QUICK);
    let before = run.lookups();
    run.paste(SLOW);
    run.shows(SLOW);
    run.send(both);
    std::thread::sleep(Duration::from_millis(300));
    run.shows(SLOW);
    assert_eq!(run.lookups(), before, "it was started");
    run.send(&"\x7f".repeat(SLOW.len()));
    run.home_again();

    run.option("Start again", "Delete all history");
    run.send(ENTER);
    run.shows("Yes, go on");
    run.send(ENTER);
    run.shows("Type DELETE ALL");
    run.send("DELETE ALL");
    run.shows("Delete everything");
    run.send(both);
    std::thread::sleep(Duration::from_millis(300));
    run.shows("Delete everything");
    run.send(ESC);
    run.shows_no("Delete everything");
    run.leave_options();
    assert_eq!(kept(&run), (1, 1));
}
