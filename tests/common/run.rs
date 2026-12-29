//! Transclip run for real, in a terminal of its own, with stand-ins for the
//! programs it starts.

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use super::{YT_DLP, assert_nothing_in, files_in, running, screen, terminal};
use tempfile::TempDir;

/// The speech model's download: starts a file, then takes for ever. With
/// $HOME/no-model there, it isn't on the server.
const CURL: &str = r#"#!/bin/sh
if [ -e "$HOME/no-model" ]; then printf 404; exit 22; fi
while [ $# -gt 0 ]; do
  if [ "$1" = -o ]; then echo part > "$2"; fi
  shift
done
echo "$$" > "$HOME/pids"
exec sleep 60
"#;

/// Whether these open the home screen, which asks first: there's no video to
/// do, and nothing's printed. What follows an option that takes a value is
/// that, not a link.
pub fn opens_home(args: &[&str]) -> bool {
    let mut args = args.iter().peekable();
    while let Some(arg) = args.next() {
        match *arg {
            "-p" | "--print" | "--delete-model" | "--report" => return false,
            "--lang" | "--stop-on" => {
                args.next();
            }
            // Its folder is optional.
            "--save" => {
                args.next_if(|a| !a.starts_with('-'));
            }
            arg if !arg.starts_with('-') => return false,
            _ => {}
        }
    }
    true
}

/// A little longer than a question about what's kept waits, with no key,
/// before it takes an answer.
pub const SETTLE: Duration = Duration::from_millis(600);

/// What a terminal says when it's asked what kind it is.
pub const KIND: &str = "\x1b[?62;22c";

pub const ESC: &str = "\x1b";
pub const ENTER: &str = "\r";

/// Transclip in a terminal of its own.
pub struct Run {
    pub program: Option<Child>,
    terminal: Option<File>,
    pub written: Vec<u8>,
    pub home: TempDir,
    pub temp: TempDir,
    pub bin: TempDir,
    /// Copying isn't turned off.
    pub copies: bool,
    /// It's over SSH, so copying is through the terminal.
    pub over_ssh: bool,
    /// Watch it leave to the end, rather than type something, which cuts the
    /// rain short.
    pub watches: bool,
    /// The row the cursor's on, counted from 1, if this terminal answers what
    /// it's asked.
    pub row: Option<u16>,
    /// The time zone it's in, if not this computer's.
    pub zone: Option<&'static str>,
}

impl Run {
    /// Not asked about a history, because it's been said not to keep one.
    pub fn start(args: &[&str]) -> Run {
        Run::start_by(&[], args)
    }

    /// Started by another program, given Transclip and its arguments.
    pub fn start_by(by: &[&str], args: &[&str]) -> Run {
        let mut run = Run::new();
        run.begin(by, args);
        if opens_home(args) {
            run.welcome("2");
        }
        run
    }

    /// Keeping a history.
    pub fn keeping(args: &[&str]) -> Run {
        let mut run = Run::new();
        run.begin(&[], args);
        run.welcome("1");
        run
    }

    /// Answer the question asked the first time, once it has listened long
    /// enough to take an answer.
    pub fn welcome(&mut self, answer: &str) {
        self.shows("Keep a history of your transcripts?");
        std::thread::sleep(SETTLE);
        self.send(answer);
        self.home_again();
    }

    /// Somewhere to run it, with nothing kept from a run before.
    pub fn new() -> Run {
        let bin = tempfile::tempdir().unwrap();
        super::stand_in(bin.path(), "yt-dlp", YT_DLP);
        super::stand_in(bin.path(), "curl", CURL);
        super::stand_in(bin.path(), "ffmpeg", super::FFMPEG);
        // Nothing depends on these, which a sandbox can refuse.
        for refused in ["ps", "pgrep", "pkill", "kill"] {
            super::stand_in(bin.path(), refused, "#!/bin/sh\nexit 126\n");
        }
        // This computer's own clipboard is left alone.
        super::stand_in(bin.path(), "pbcopy", "#!/bin/sh\ncat >> \"$HOME/pbcopy\"\n");
        Run {
            program: None,
            terminal: None,
            written: Vec::new(),
            home: tempfile::tempdir().unwrap(),
            temp: tempfile::tempdir().unwrap(),
            bin,
            copies: false,
            over_ssh: false,
            watches: false,
            row: Some(1),
            zone: None,
        }
    }

    /// Start it, in a new terminal. What the last one wrote is forgotten.
    pub fn begin(&mut self, by: &[&str], args: &[&str]) {
        self.end();
        let _turn = super::one_at_a_time();
        let (ours, theirs) = terminal();
        let end = || Stdio::from(theirs.try_clone().unwrap());
        let no_copy: &[&str] = if self.copies { &[] } else { &["--no-copy"] };
        let all = [by, &[env!("CARGO_BIN_EXE_transclip")], no_copy, args].concat();
        let mut command = Command::new(all[0]);
        command
            .args(&all[1..])
            .stdin(end())
            .stdout(end())
            .stderr(end());
        super::surroundings(
            &mut command,
            self.bin.path(),
            self.home.path(),
            self.temp.path(),
        );
        for over_ssh in ["SSH_TTY", "SSH_CLIENT", "SSH_CONNECTION", "TMUX"] {
            command.env_remove(over_ssh);
        }
        if self.over_ssh {
            command.env("SSH_TTY", "/dev/ttys000");
        }
        if let Some(zone) = self.zone {
            command.env("TZ", zone);
        }
        super::in_its_own_session(&mut command);
        self.written.clear();
        self.terminal = Some(File::from(ours));
        self.program = Some(command.spawn().unwrap());
    }

    /// End what a test that failed may have left running, and everything that
    /// started.
    fn end(&mut self) {
        // It can't finish ending on a Mac while there's something it wrote that
        // nobody has read, so close the terminal before waiting for it.
        self.terminal = None;
        if let Some(mut program) = self.program.take()
            && (std::thread::panicking() || matches!(program.try_wait(), Ok(None)))
        {
            super::end_group(&mut program);
        }
    }

    /// The terminal goes away, as when a connection drops.
    pub fn hang_up(&mut self) {
        self.terminal = None;
    }

    pub fn program(&mut self) -> &mut Child {
        self.program.as_mut().unwrap()
    }

    pub fn read(&mut self) {
        let mut some = [0; 4096];
        while let Some(terminal) = &mut self.terminal
            && let Ok(n @ 1..) = terminal.read(&mut some)
        {
            // Asked what kind of terminal this is, which every terminal
            // answers (Transclip asks, with whether it's dark, which this one
            // doesn't say), or which row the cursor's on: answer as one would,
            // so it needn't wait.
            for i in 0..n {
                let Some(row) = self.row else { break };
                if some[i..n].starts_with(b"\x1b[c") {
                    let _ = terminal.write_all(KIND.as_bytes());
                } else if some[i..n].starts_with(b"\x1b[6n") {
                    let _ = write!(terminal, "\x1b[{row};1R");
                }
            }
            self.written.extend_from_slice(&some[..n]);
        }
    }

    pub fn send(&mut self, keys: &str) {
        let terminal = self.terminal.as_mut().unwrap();
        terminal.write_all(keys.as_bytes()).unwrap();
    }

    /// Make its window this many columns and rows.
    pub fn resize(&self, columns: u16, rows: u16) {
        let size = libc::winsize {
            ws_row: rows,
            ws_col: columns,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let terminal = self.terminal.as_ref().unwrap().as_raw_fd();
        // SAFETY: it's given the size it reads.
        let done = unsafe { libc::ioctl(terminal, libc::TIOCSWINSZ, &raw const size) };
        assert_eq!(done, 0);
    }

    /// As a terminal pastes it, in one piece with marks round it.
    pub fn paste(&mut self, text: &str) {
        self.send(&format!("\x1b[200~{text}\x1b[201~"));
    }

    /// Paste a link and go.
    pub fn go(&mut self, link: &str) {
        self.paste(link);
        self.shows(link);
        self.send(ENTER);
    }

    /// Wait until `done`, or fail with what was on the screen.
    pub fn until(&mut self, what: &str, done: impl Fn(&Run, &str) -> bool) {
        let start = Instant::now();
        loop {
            self.read();
            let now = screen(&self.written).join("\n");
            if done(self, &now) {
                self.settle();
                return;
            }
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "never got to {what}:\n{now}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Read the rest of what it's drawing, so that what's looked for next isn't
    /// found in what's about to be drawn over.
    fn settle(&mut self) {
        let start = Instant::now();
        let mut quiet = start;
        while quiet.elapsed() < Duration::from_millis(40)
            && start.elapsed() < Duration::from_millis(300)
        {
            let before = self.written.len();
            self.read();
            if self.written.len() > before {
                quiet = Instant::now();
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub fn shows(&mut self, words: &str) {
        self.until(words, |_, now| now.contains(words));
    }

    /// The home screen, with nothing in the box.
    pub fn home_again(&mut self) {
        self.shows("Paste a link");
    }

    /// The slow or stubborn video has started fetching. Its process ids.
    pub fn started(&mut self) -> Vec<i32> {
        self.until("fetching", |run, _| {
            files_in(run.temp.path())
                .iter()
                .any(|f| f.ends_with("captions.part"))
        });
        self.pids()
    }

    pub fn pids(&mut self) -> Vec<i32> {
        let pids = self.home.path().join("pids");
        self.until("running", |_, _| {
            std::fs::read_to_string(&pids).is_ok_and(|p| p.ends_with('\n'))
        });
        let running = std::fs::read_to_string(&pids).unwrap();
        std::fs::remove_file(&pids).unwrap();
        running
            .split_whitespace()
            .map(|p| p.parse().unwrap())
            .collect()
    }

    /// Nothing in the temporary folder, and none of these still running.
    pub fn nothing_left(&self, pids: &[i32]) {
        assert_nothing_in(self.temp.path());
        for &pid in pids {
            let start = Instant::now();
            while running(pid) {
                assert!(start.elapsed() < Duration::from_secs(5), "{pid} still runs");
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }

    /// Wait for it to end. Returns the code it ended with, and what it wrote.
    pub fn ends(&mut self) -> (Option<i32>, String) {
        let start = Instant::now();
        let mut typed = self.watches;
        loop {
            self.read();
            // The first thing it does as it leaves is stop the mouse.
            if !typed && String::from_utf8_lossy(&self.written).contains("\x1b[?1003l") {
                typed = true;
                let _ = self.terminal.as_mut().map(|t| t.write_all(b" "));
            }
            if let Some(status) = self.program().try_wait().unwrap() {
                self.read();
                self.not_raw();
                let written = String::from_utf8_lossy(&self.written).into_owned();
                return (status.code(), written);
            }
            assert!(start.elapsed() < Duration::from_secs(20), "didn't end");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The terminal is back to taking lines and showing what's typed, where
    /// it can still be asked.
    pub fn not_raw(&self) {
        let Some(terminal) = &self.terminal else {
            return;
        };
        // SAFETY: room for the answer is passed, and only read if filled in.
        unsafe {
            let mut now: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(terminal.as_raw_fd(), &mut now) == 0 {
                let cooked = libc::ICANON | libc::ECHO | libc::ISIG;
                assert_eq!(now.c_lflag & cooked, cooked, "left in raw mode");
            }
        }
    }

    pub fn asked(&self) -> String {
        self.file("asked")
    }

    /// What's in a file in its home folder: nothing if it isn't there.
    pub fn file(&self, name: &str) -> String {
        let file: PathBuf = self.home.path().join(name);
        std::fs::read_to_string(file).unwrap_or_default()
    }

    /// Stop all of it: with q, or with a signal.
    pub fn quit(&mut self, signal: Option<libc::c_int>) {
        match signal {
            None => self.send("q"),
            // SAFETY: a signal to the program this started.
            Some(signal) => unsafe {
                libc::kill(self.program().id() as libc::pid_t, signal);
            },
        }
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        self.end();
    }
}

/// The full screen, the mouse and whole pastes are all switched off again.
pub fn restored(written: &str) {
    for (on, off) in [
        ("\x1b[?1049h", "\x1b[?1049l"),
        ("\x1b[?1003h", "\x1b[?1003l"),
        ("\x1b[?2004h", "\x1b[?2004l"),
        ("\x1b[?25l", "\x1b[?25h"),
    ] {
        let last_on = written.rfind(on).unwrap_or_else(|| panic!("no {on:?}"));
        let last_off = written.rfind(off).unwrap_or_else(|| panic!("no {off:?}"));
        assert!(last_off > last_on, "{on:?} left on");
    }
}
