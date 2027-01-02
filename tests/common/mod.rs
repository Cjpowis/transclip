//! What the tests that run the program in a terminal share.
#![cfg(unix)]
#![allow(dead_code)]

pub mod run;

use std::os::fd::{FromRawFd, OwnedFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

pub const ROWS: u16 = 40;
pub const COLUMNS: u16 = 120;

/// What it does goes by the video's id. Every time it's run is noted in
/// $HOME/asked, and the process ids of one that takes for ever in $HOME/pids.
/// Those that won't stop aren't stopped by their terminal closing either.
pub const YT_DLP: &str = r#"#!/bin/sh
echo "$*" >> "$HOME/asked"
case " $* " in
*" --version "*) echo 2026.01.01; exit ;;
*" ba/b "*turnsprivat*)
  echo "ERROR: [youtube] turnsprivat: Private video. Sign in if you've been granted access to this video" >&2
  exit 1 ;;
*privatevid_*)
  echo "ERROR: [youtube] privatevid_: Private video. Sign in if you've been granted access to this video" >&2
  exit 1 ;;
*unavailabl1*) echo "ERROR: [youtube] unavailabl1: This video is unavailable" >&2; exit 1 ;;
*unavailabl2*) echo "ERROR: [youtube] unavailabl2: Video unavailable" >&2; exit 1 ;;
*premieresin*) echo "ERROR: [youtube] premieresin: Premieres in 2 hours" >&2; exit 1 ;;
*livelater__*) echo "ERROR: [youtube] livelater__: This live event will begin in 5 hours." >&2; exit 1 ;;
*notavailabl*) echo "ERROR: [youtube] notavailabl: This video is not available" >&2; exit 1 ;;
*notthisapp_*) echo "ERROR: [youtube] notthisapp_: This video is not available on this app" >&2; exit 1 ;;
*newreason__*) echo "ERROR: [youtube] newreason__: Video unavailable. Something new" >&2; exit 1 ;;
*copyright__*)
  echo "ERROR: [youtube] copyright__: Video unavailable. This video contains content from SME, who has blocked it on copyright grounds" >&2
  exit 1 ;;
*musicpremiu*)
  echo "ERROR: [youtube] musicpremiu: Video unavailable. This video is only available to Music Premium members" >&2
  exit 1 ;;
*ratelimited*)
  echo "ERROR: [youtube] ratelimited: Video unavailable. This content isn't available, try again later. The current session has been rate-limited by YouTube for up to an hour." >&2
  exit 1 ;;
*membersonly*)
  echo "ERROR: [youtube] membersonly: Join this channel to get access to members-only content like this video, and other exclusive perks." >&2
  exit 1 ;;
*signinadult*)
  echo "ERROR: [youtube] signinadult: Sign in to confirm your age. This video may be inappropriate for some users. Use --cookies" >&2
  exit 1 ;;
*removedvid_*)
  echo "ERROR: [youtube] removedvid_: Video unavailable. This video has been removed by the uploader" >&2
  exit 1 ;;
*notincountr*)
  echo "ERROR: [youtube] notincountr: The uploader has not made this video available in your country
This video is available in Canada.
You might want to use a VPN or a proxy server (with --proxy) to workaround." >&2
  exit 1 ;;
*forbidden__*)
  echo "ERROR: [youtube] forbidden__: Unable to download API page: HTTP Error 403: Forbidden" >&2
  exit 1 ;;
*brokenvideo*)
  echo "ERROR: [youtube] brokenvideo: HTTP Error 429: Too Many Requests" >&2
  exit 1 ;;
*" -J "*)
  case " $* " in
  *slowvideo__*) echo '{"id":"slowvideo__","title":"A slow video","duration":60,"language":"en","subtitles":{"en":[]}}' ;;
  *nocaptions_*) echo '{"id":"nocaptions_","title":"A video without words","duration":60,"language":"en"}' ;;
  *turnsprivat*) echo '{"id":"turnsprivat","title":"Turns private","duration":60,"language":"en"}' ;;
  *leavesone__*) echo '{"id":"leavesone__","title":"One that leaves another","duration":60,"language":"en","subtitles":{"en":[]}}' ;;
  *diesalone__*) echo '{"id":"diesalone__","title":"One that ends by itself","duration":60,"language":"en","subtitles":{"en":[]}}' ;;
  *tidiesup___*) echo '{"id":"tidiesup___","title":"One that tidies up","duration":60,"language":"en","subtitles":{"en":[]}}' ;;
  *stubborn___*) echo '{"id":"stubborn___","title":"A stubborn video","duration":60,"language":"en","subtitles":{"en":[]}}' ;;
  *twohellos__*) echo '{"title":"Two of them","duration":60,"language":"en","subtitles":{"en":[]}}' ;;
  *emptyauto__*) echo '{"title":"An empty one","duration":60,"language":"en","subtitles":{"en":[]},"automatic_captions":{"en-orig":[]}}' ;;
  *plainauto__*) echo '{"title":"No full stops","duration":60,"language":"en","subtitles":{"en":[]},"automatic_captions":{"en-orig":[]}}' ;;
  *frenchvideo*) echo '{"title":"Un film","duration":60,"language":"fr","subtitles":{"en":[]}}' ;;
  *anothervid_*) echo '{"id":"anothervid_","title":"Another video","duration":60,"language":"en","subtitles":{"en":[]}}' ;;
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
case "$out $(cat "$about" 2> /dev/null)" in
*"Two of them"*)
  echo '{"events":[{"tStartMs":0,"dDurationMs":900,"segs":[{"utf8":"Hello there."}]},{"tStartMs":9000,"dDurationMs":900,"segs":[{"utf8":"Hello again."}]}]}' > "$dir/captions.en.json3"
  exit ;;
*/auto.*"An empty one"*) echo '{"events":[]}' > "$dir/auto.en-orig.json3"; exit ;;
*/auto.*"No full stops"*)
  echo '{"events":[{"tStartMs":0,"dDurationMs":900,"segs":[{"utf8":"hello there this is one of the older ones with no full stops in it at all it goes on and on like this and never once stops for breath"}]}]}' > "$dir/auto.en-orig.json3"
  exit ;;
esac
case $(cat "$about" 2> /dev/null) in
*"Turns private"*) echo "ERROR: unable to download video data: HTTP Error 403: Forbidden" >&2; exit 1 ;;
*"A quick video"* | *"Another video"* | *"Un film"* | *"An empty one"* | *"No full stops"*)
  echo '{"events":[{"tStartMs":0,"dDurationMs":900,"segs":[{"utf8":"Hello there."}]}]}' > "$dir/captions.en.json3"
  exit ;;
*"A stubborn video"*) trap '' INT TERM HUP ;;
*"One that tidies up"*) trap 'trap "" INT; sleep 1; kill $!; echo > "$HOME/tidied"; exit 1' INT ;;
esac
echo part > "$dir/captions.part"
case $(cat "$about") in
*"A slow video"*)
  echo "$$" > "$HOME/pids"
  exec sleep 60 ;;
esac
case $(cat "$about") in
*"One that leaves another"*) sleep 60 > /dev/null 2>&1 & ;;
*) (trap '' HUP; exec sleep 60) & ;;
esac
echo "$$ $!" > "$HOME/pids"
case $(cat "$about") in
*"One that ends by itself"*) sleep 3; exit ;;
esac
wait
wait
wait
"#;

/// Found on PATH, as Transclip asks before it downloads the speech model
/// (audit C13). No test needs it to convert anything, so it never does.
pub const FFMPEG: &str =
    "#!/bin/sh\necho \"the tests' stand-in ffmpeg converts nothing\" >&2\nexit 1\n";

pub const QUICK: &str = "https://www.youtube.com/watch?v=quickvideo_";

/// YouTube's own restrictions, by video id, and what's said about each.
pub const RESTRICTED: [(&str, &str); 12] = [
    (
        "unavailabl1",
        "That video is unavailable. Please check the link.",
    ),
    (
        "unavailabl2",
        "That video is unavailable. Please check the link.",
    ),
    ("premieresin", "That premiere hasn't started yet."),
    (
        "livelater__",
        "This is a scheduled livestream that hasn't started yet.",
    ),
    (
        "notavailabl",
        "This video isn't available to Transclip. It may have been removed, restricted, or require signing in to YouTube.",
    ),
    (
        "copyright__",
        "That video is blocked for copyright reasons.",
    ),
    ("musicpremiu", "That video requires YouTube Music Premium."),
    ("privatevid_", "That video is private."),
    (
        "membersonly",
        "That video is only for the channel's members.",
    ),
    (
        "signinadult",
        "YouTube only shows that video to signed-in adults.",
    ),
    ("removedvid_", "That video has been removed."),
    ("notincountr", "That video isn't available in your country."),
];

/// Hold this from making a terminal until its program is started. Before our
/// end of it is marked as not to be passed on, a program that another test
/// starts is given it too, and then closing ours doesn't hang it up.
pub fn one_at_a_time() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    ONE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A terminal of its own: our end, and the program's. See `one_at_a_time`.
pub fn terminal() -> (OwnedFd, OwnedFd) {
    let (mut ours, mut theirs) = (0, 0);
    let mut size = libc::winsize {
        ws_row: ROWS,
        ws_col: COLUMNS,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: room for the two descriptors and a size are passed; both
    // descriptors are then owned here.
    unsafe {
        let made = libc::openpty(
            &mut ours,
            &mut theirs,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &raw mut size,
        );
        assert_eq!(made, 0);
        // Ours isn't passed on (or it would stay open when we close it), and
        // is read without waiting.
        libc::fcntl(ours, libc::F_SETFD, libc::FD_CLOEXEC);
        libc::fcntl(ours, libc::F_SETFL, libc::O_NONBLOCK);
        (OwnedFd::from_raw_fd(ours), OwnedFd::from_raw_fd(theirs))
    }
}

/// Give the program a session of its own, with the terminal it's given as its
/// controlling one, so the terminal going away hangs it up.
pub fn in_its_own_session(command: &mut Command) {
    // SAFETY: only async-signal-safe calls, between fork and exec.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

/// As if the speech model was downloaded already: where each system keeps it.
pub fn pretend_model(home: &Path) {
    for data in [home.join("Library/Application Support"), home.to_path_buf()] {
        let dir = data.join("transclip/models/parakeet-unified-en-0.6b-int8");
        std::fs::create_dir_all(&dir).unwrap();
        for file in [
            "tokenizer.model",
            "vocab.txt",
            "decoder_joint.onnx",
            "encoder.int8.onnx.data",
            "encoder.onnx",
        ] {
            std::fs::write(dir.join(file), "").unwrap();
        }
    }
}

/// A program a test started, without a terminal. However the test ends, so do
/// it and everything it started.
pub struct Started {
    pub program: Child,
    /// Ends them if this end of its input is closed, as it is when the test's
    /// own program is ended, whatever ended it.
    watcher: Option<Child>,
}

impl Started {
    pub fn new(command: &mut Command) -> Started {
        // In a group of its own, so that all of it can be ended together.
        let mut started = Started {
            program: command.process_group(0).spawn().unwrap(),
            watcher: None,
        };
        let watcher = Command::new("/bin/sh")
            .args(["-c", "read wait; kill -s KILL -- \"-$0\" 2> /dev/null"])
            .arg(started.program.id().to_string())
            .stdin(Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap();
        started.watcher = Some(watcher);
        started
    }

    /// Wait for it to end, but not for ever.
    pub fn ends(&mut self) -> ExitStatus {
        let start = Instant::now();
        loop {
            if let Some(status) = self.program.try_wait().unwrap() {
                return status;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "didn't end");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Started {
    fn drop(&mut self) {
        // It's this that does it now.
        if let Some(watcher) = &mut self.watcher {
            let _ = watcher.kill();
            let _ = watcher.wait();
        }
        // Even if the program has ended, something it started may not have.
        end_group(&mut self.program);
    }
}

/// End a program that has a group of its own, and everything it started that
/// hasn't left it.
pub fn end_group(program: &mut Child) {
    // SAFETY: the group is named after the program, which hasn't been waited
    // for if it's still running.
    unsafe { libc::kill(-(program.id() as i32), libc::SIGKILL) };
    let _ = program.kill();
    let _ = program.wait();
}

/// Put a stand-in for a program in `dir`.
pub fn stand_in(dir: &Path, program: &str, script: &str) {
    let path = dir.join(program);
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// How the system says where a site is, on a Mac (dscacheutil) or Linux
/// (getent): what $HOME/names has, a line for each ("site.com 192.0.2.1"), and
/// nothing else, so that no test asks the internet.
const NAMES: &str = r#"#!/bin/sh
for site; do :; done
grep "^$site " "$HOME/names" 2> /dev/null | cut -d ' ' -f 2 | tr ',' '\n' | sed 's/^/ip_address: /'
"#;

/// A curl for podcasts' feeds and what's in them (see `Web`). What it's told
/// is noted in $HOME/requests. For the speech model it does as `run::CURL`.
pub const WEB: &str = r#"#!/bin/sh
case "$*" in
*--config*)
  input=$(cat)
  printf '%s\n\n' "$input" >> "$HOME/requests"
  url=$(printf '%s\n' "$input" | sed -n 's/^url = "https:\/\/\(.*\)"$/\1/p')
  file="$HOME/web/$(printf %s "$url" | tr / %)"
  if [ -e "$file.moment" ]; then sleep "$(cat "$file.moment")"; fi
  if [ -e "$file.slow" ]; then echo "$$" > "$HOME/pids"; exec sleep 60; fi
  if [ -e "$file.status" ]; then cat "$file.status" >&2; exit; fi
  if [ ! -e "$file" ]; then printf '404 ' >&2; exit; fi
  cat "$file"
  printf '200 ' >&2
  exit ;;
esac
while [ $# -gt 0 ]; do
  if [ "$1" = -o ]; then echo part > "$2"; fi
  shift
done
echo "$$" > "$HOME/pids"
exec sleep 60
"#;

/// What's on the internet, for a run in `home`.
pub struct Web<'a> {
    pub home: &'a Path,
}

impl Web<'_> {
    fn put_as(&self, address: &str, end: &str, what: &str) {
        let rest = address.strip_prefix("https://").unwrap();
        let site = rest.split('/').next().unwrap();
        let dir = self.home.join("web");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(rest.replace('/', "%") + end), what).unwrap();
        let names = self.home.join("names");
        let mut all = std::fs::read_to_string(&names).unwrap_or_default();
        if !all.contains(&format!("{site} ")) {
            all += &format!("{site} 93.184.215.14\n");
            std::fs::write(names, all).unwrap();
        }
    }

    /// `what` is at `address`.
    pub fn put(&self, address: &str, what: &str) {
        self.put_as(address, "", what);
    }

    /// Asking for `address` gets this: "302 https://elsewhere.com/".
    pub fn says(&self, address: &str, status: &str) {
        self.put_as(address, ".status", status);
    }

    /// What's at `address` takes this many seconds to come.
    pub fn moment(&self, address: &str, seconds: usize) {
        self.put_as(address, ".moment", &seconds.to_string());
    }

    /// Asking for `address` never gets an answer.
    pub fn hangs(&self, address: &str) {
        self.put_as(address, ".slow", "");
    }

    /// The addresses asked for, in order.
    pub fn asked(&self) -> Vec<String> {
        let told = std::fs::read_to_string(self.home.join("requests")).unwrap_or_default();
        let url = |l: &str| Some(l.strip_prefix("url = \"")?.strip_suffix('"')?.to_string());
        told.lines().filter_map(url).collect()
    }
}

/// A run of the program that finds the stand-in in `bin`, and keeps its files
/// in `home` and `temp`. The internet is only what the test says it is.
pub fn surroundings(command: &mut Command, bin: &Path, home: &Path, temp: &Path) {
    for (tool, script) in [
        ("dscacheutil", NAMES),
        ("getent", NAMES),
        ("scutil", "#!/bin/sh\necho '<dictionary> {'\necho '}'\n"),
    ] {
        if !bin.join(tool).exists() {
            stand_in(bin, tool, script);
        }
    }
    for proxy in ["http_proxy", "https_proxy", "all_proxy", "no_proxy"] {
        // Each test's own folder, whatever this run was started with.
        command.env_remove("TRANSCLIP_FOLDER");
        command.env_remove(proxy);
        command.env_remove(proxy.to_ascii_uppercase());
    }
    command
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin:/usr/sbin:/sbin", bin.display()),
        )
        .env("HOME", home)
        .env("XDG_DATA_HOME", home)
        .env("XDG_CACHE_HOME", home)
        .env("TMPDIR", temp)
        .env("TERM", "xterm-256color");
    // Where the tests are run from makes no difference.
    for says_where in [
        "TMUX",
        "TMUX_PANE",
        "SSH_CONNECTION",
        "SSH_TTY",
        "SSH_CLIENT",
    ] {
        command.env_remove(says_where);
    }
}

/// Every file in `dir` and the folders in it. A folder deleted meanwhile has
/// none, but one that can't be looked in might.
pub fn files_in(dir: &Path) -> Vec<String> {
    let mut files = Vec::new();
    let entries = match std::fs::read_dir(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return files,
        entries => entries.unwrap_or_else(|e| panic!("{}: {e}", dir.display())),
    };
    for entry in entries {
        let path = entry
            .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
            .path();
        if path.is_dir() {
            files.extend(files_in(&path));
        } else {
            files.push(path.display().to_string());
        }
    }
    files
}

/// Nothing is left in `dir`, not even an empty folder.
pub fn assert_nothing_in(dir: &Path) {
    let left: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert!(
        left.is_empty(),
        "left behind: {left:?}, files: {:?}",
        files_in(dir)
    );
}

/// Whether a program still runs. One that has ended, and whose parent hasn't
/// noticed, doesn't.
#[cfg(target_os = "linux")]
pub fn running(pid: i32) -> bool {
    let Ok(stat) = std::fs::read(format!("/proc/{pid}/stat")) else {
        return false;
    };
    let name_ends = stat.iter().rposition(|&b| b == b')').unwrap();
    !stat[name_ends..].starts_with(b") Z")
}

#[cfg(target_os = "macos")]
pub fn running(pid: i32) -> bool {
    const SIZE: libc::c_int = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: a struct of plain numbers, passed with its size, and read only
    // if it was filled in.
    unsafe {
        let mut info: libc::proc_bsdinfo = std::mem::zeroed();
        let into = (&raw mut info).cast();
        libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, into, SIZE) == SIZE
            && info.pbi_status != libc::SZOMB
    }
}

/// What's on the screen after everything the program has written: where the
/// cursor was put and what was written there. Colours are left out.
pub fn screen(written: &[u8]) -> Vec<String> {
    let blank = || vec![vec![' '; COLUMNS as usize]; ROWS as usize];
    let mut cells = blank();
    let (mut row, mut column) = (0usize, 0usize);
    let written = String::from_utf8_lossy(written);
    let mut chars = written.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.next() {
                Some('[') => {
                    let mut numbers = String::new();
                    let mut end = ' ';
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            end = c;
                            break;
                        }
                        numbers.push(c);
                    }
                    let mut numbers = numbers.split(';').map(|n| n.parse().unwrap_or(1));
                    match end {
                        'H' => {
                            row = numbers.next().unwrap_or(1) - 1;
                            column = numbers.next().unwrap_or(1) - 1;
                        }
                        'J' => cells = blank(),
                        'K' => {
                            let rest = cells.get_mut(row).and_then(|r| r.get_mut(column..));
                            rest.into_iter().for_each(|rest| rest.fill(' '));
                        }
                        _ => {}
                    }
                }
                // Copying, which ends in a bell, or a link, in "\x1b\\".
                Some(']') => {
                    let end = chars.by_ref().find(|c| ['\u{7}', '\u{1b}'].contains(c));
                    if end == Some('\u{1b}') {
                        chars.next();
                    }
                }
                _ => {}
            },
            '\r' => column = 0,
            '\n' => row += 1,
            c if !c.is_control() => {
                if let Some(cell) = cells.get_mut(row).and_then(|r| r.get_mut(column)) {
                    *cell = c;
                }
                column += 1;
            }
            _ => {}
        }
    }
    cells
        .into_iter()
        .map(|r| r.into_iter().collect::<String>().trim_end().to_string())
        .collect()
}
