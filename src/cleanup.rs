//! Tidying up when a run is cut short, or when one video's work is stopped to
//! go back to the home screen.
//!
//! Ctrl-C, q on the live screen, closing the terminal, or the phone dropping
//! the SSH connection (which sends a hang-up signal) would otherwise end the
//! program before its temporary folder is deleted, leaving partial downloads
//! behind, or leave the terminal in full-screen mode.
//!
//! On Windows, the programs this one starts are kept in a job, so stopping
//! ends exactly those, and closing the window (or the SSH connection
//! dropping) tidies up before Windows ends the program.

use std::io::{IsTerminal, Write, stdout};
use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError, RwLock, TryLockError};
use std::time::{Duration, Instant};

use ratatui::buffer::Buffer;
use ratatui::crossterm::cursor::{Hide, MoveToColumn, Show};
#[cfg(not(windows))]
use ratatui::crossterm::event::{DisableBracketedPaste, EnableBracketedPaste};
use ratatui::crossterm::event::{DisableMouseCapture, EnableMouseCapture};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{Clear, ClearType, disable_raw_mode, enable_raw_mode};
use ratatui::{DefaultTerminal, Frame};

static PATHS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
/// Set once stopping has begun.
static STOPPING: AtomicBool = AtomicBool::new(false);
/// Set when this program stops the programs it started (`stop_programs`: on
/// stopping, or for Esc on the live screen), until the next one starts, so
/// that one ending that way can be told from one stopped from outside.
static STOPPED_THEM: AtomicBool = AtomicBool::new(false);
/// Whether the full screen is up, so stopping knows to put it away.
static SCREEN_UP: AtomicBool = AtomicBool::new(false);
/// Held while the full screen opens, closes or draws a frame, and by
/// stopping from then until the exit, so a frame can't land on the
/// terminal after it's been put back.
static SCREEN: Mutex<()> = Mutex::new(());
/// What was last drawn on the full screen.
static DRAWN: Mutex<Option<Buffer>> = Mutex::new(None);
/// Whether the row the prompt goes on is being drawn on, after the full
/// screen has closed, so stopping knows to put that row back.
static ROW_TAKEN: AtomicBool = AtomicBool::new(false);
/// What can't be taken back once it's done: a copy, a transcript printed, a
/// file saved, an entry in the history. None starts once stopping has begun.
static OUTPUT: Gate = Gate {
    shut: &STOPPING,
    passing: RwLock::new(()),
};

/// Lets things through until `shut` is set. Whatever is going through then is
/// let finish, and `wait` waits for it, so each is done whole or not at all.
struct Gate {
    shut: &'static AtomicBool,
    passing: RwLock<()>,
}

impl Gate {
    /// `f`, unless the gate is shut, when it's None.
    fn pass<R>(&self, f: impl FnOnce() -> R) -> Option<R> {
        let _passing = self.passing.read().unwrap_or_else(PoisonError::into_inner);
        // After taking a turn, so that `wait` sees a turn taken before this.
        if self.shut.load(Ordering::SeqCst) {
            return None;
        }
        Some(f())
    }

    /// Once shut: wait, for up to `limit`, for anything let through before.
    /// Returns whether it's all through.
    fn wait(&self, limit: Duration) -> bool {
        let asked = Instant::now();
        loop {
            match self.passing.try_write() {
                Ok(_) | Err(TryLockError::Poisoned(_)) => return true,
                Err(TryLockError::WouldBlock) if asked.elapsed() >= limit => return false,
                Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(5)),
            }
        }
    }
}

/// Copy, print, save or keep, through `f`, unless stopping has begun: then
/// this waits for the program to end, and nothing more is done. Something
/// already under way when stopping begins is finished first.
pub fn deliver<R>(f: impl FnOnce() -> R) -> R {
    match OUTPUT.pass(f) {
        Some(done) => done,
        None => loop {
            std::thread::park();
        },
    }
}

/// Delete `path` if the run is interrupted before it's unregistered.
pub fn register(path: &Path) {
    if let Ok(mut paths) = PATHS.lock() {
        paths.push(path.to_path_buf());
    }
}

pub fn unregister(path: &Path) {
    if let Ok(mut paths) = PATHS.lock() {
        paths.retain(|p| p != path);
    }
}

/// On Ctrl-C, hang-up or terminate: stop. Call before any program is started.
pub fn install() {
    #[cfg(unix)]
    programs().leave_what_is_there();
    let _ = ctrlc::set_handler(|| stop());
    #[cfg(windows)]
    windows::install();
}

/// At the end of a run that wasn't cut short: delete what's left of this
/// run's own temporary folder on Windows, and anything that couldn't be
/// deleted at the time (a file still open then). Usually nothing.
pub fn finish() {
    #[cfg(windows)]
    windows::finish();
    remove_registered();
}

/// How the name of one that's inside another folder starts.
pub const WORK: &str = ".transclip-";

/// The temporary folder for one video. Deleted when it's dropped, or by
/// stopping if that comes first.
pub struct TempFolder(tempfile::TempDir);

impl TempFolder {
    pub fn new() -> std::io::Result<TempFolder> {
        let dir = tempfile::Builder::new().prefix("transclip-").tempdir()?;
        register(dir.path());
        Ok(TempFolder(dir))
    }

    /// One inside `folder`, for what's to be moved there without being copied.
    pub fn in_folder(folder: &Path) -> std::io::Result<TempFolder> {
        let dir = tempfile::Builder::new().prefix(WORK).tempdir_in(folder)?;
        register(dir.path());
        Ok(TempFolder(dir))
    }

    pub fn path(&self) -> &Path {
        self.0.path()
    }
}

impl Drop for TempFolder {
    fn drop(&mut self) {
        discard(self.path());
    }
}

/// Delete something registered, now. If it can't be (Windows won't delete a
/// file that's still open), it stays on the list for the end of the run, which
/// can be many videos later.
pub fn discard(path: &Path) {
    remove(path);
    if !path.exists() {
        unregister(path);
    }
}

/// A program that hasn't stopped this long after being asked is made to.
pub const STUBBORN: Duration = Duration::from_secs(2);

/// See which programs are running. One whose parent has ended can't be found
/// then, but if it was seen before it can still be stopped. Returns whether
/// there are any.
pub fn see_programs() -> bool {
    #[cfg(unix)]
    return programs().see();
    // A job knows them all along (see `windows`).
    #[cfg(windows)]
    return false;
}

/// Send the programs this one has started Ctrl-C's signal, or with `force` end
/// them with no chance to say no. Called more than once: the work they were
/// doing carries on meanwhile, so it may have been just about to start
/// another. Returns whether any were still running.
#[cfg(unix)]
pub fn stop_programs(force: bool) -> bool {
    STOPPED_THEM.store(true, Ordering::SeqCst);
    let mut programs = programs();
    let running = programs.see();
    let signal = if force { libc::SIGKILL } else { libc::SIGINT };
    for p in &programs.found {
        // SAFETY: a signal to one program, listed just now. If it has ended
        // since, nothing happens.
        unsafe { libc::kill(p.pid, signal) };
    }
    running
}

/// Start a program that isn't to end with this one: `stop_programs` leaves it
/// alone, and so does the terminal closing, as it's in a session of its own. On
/// Windows it ends with this one, as all that it starts do.
pub fn start_apart(command: &mut std::process::Command) -> std::io::Result<std::process::Child> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: one call, that's safe to make between fork and exec.
        unsafe {
            command.pre_exec(|| match libc::setsid() {
                -1 => Err(std::io::Error::last_os_error()),
                _ => Ok(()),
            });
        }
        // Held until it's known, so that it can't be seen and stopped first.
        let mut programs = programs();
        let started = command.spawn()?;
        let pid = started.id() as libc::pid_t;
        let all = processes().into_iter();
        programs.others.extend(all.filter(|p| p.pid == pid));
        Ok(started)
    }
    #[cfg(windows)]
    command.spawn()
}

/// Windows ends them there and then, with no say in it.
#[cfg(windows)]
pub fn stop_programs(_force: bool) -> bool {
    STOPPED_THEM.store(true, Ordering::SeqCst);
    windows::end_children();
    false
}

/// The programs this one has started (yt-dlp, ffmpeg or curl), and every
/// program they started (yt-dlp can start ffmpeg).
#[cfg(unix)]
struct Programs {
    /// All those seen that are still running.
    found: Vec<Process>,
    /// Not this program's to stop: started before it, by a shell that then
    /// became it, or started to go on without it (see `start_apart`).
    others: Vec<Process>,
}

#[cfg(unix)]
fn programs() -> std::sync::MutexGuard<'static, Programs> {
    static PROGRAMS: Mutex<Programs> = Mutex::new(Programs {
        found: Vec::new(),
        others: Vec::new(),
    });
    PROGRAMS.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(unix)]
impl Programs {
    /// What's running under this program now, it didn't start.
    fn leave_what_is_there(&mut self) {
        let me = std::process::id() as libc::pid_t;
        self.others = processes();
        self.others.retain(|p| p.parent == me);
    }

    fn see(&mut self) -> bool {
        let running = processes();
        self.found.retain(|f| running.iter().any(|r| r.same_as(f)));
        // Every program started by this one or by one found already, and then
        // by those.
        let me = std::process::id() as libc::pid_t;
        let mut look_under: Vec<libc::pid_t> = self.found.iter().map(|f| f.pid).collect();
        look_under.push(me);
        while let Some(parent) = look_under.pop() {
            for child in running.iter().filter(|r| r.parent == parent) {
                let mut known = self.found.iter().chain(&self.others);
                if !known.any(|k| k.same_as(child)) {
                    self.found.push(child.clone());
                    look_under.push(child.pid);
                }
            }
        }
        !self.found.is_empty()
    }
}

/// A running program. Its id is reused once it has ended, so when it started
/// is what tells it from another.
#[cfg(unix)]
#[derive(Clone)]
struct Process {
    pid: libc::pid_t,
    parent: libc::pid_t,
    started: u64,
}

#[cfg(unix)]
impl Process {
    /// The same program, whatever its parent is now.
    fn same_as(&self, other: &Process) -> bool {
        self.pid == other.pid && self.started == other.started
    }
}

/// Every program of this user's running, but not any that have ended and are
/// only waiting for their parents to notice. Asked of the system itself: a
/// sandbox doesn't let a Mac's `ps` run.
#[cfg(target_os = "macos")]
fn processes() -> Vec<Process> {
    const SIZE: libc::c_int = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: with nowhere to put them, this only counts them.
    let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    // Some more may start meanwhile.
    let mut pids: Vec<libc::pid_t> = vec![0; count.max(0) as usize + 256];
    let room = (pids.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int;
    // SAFETY: the room there is for them is passed.
    let count = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), room) };
    pids.truncate(count.max(0) as usize);
    pids.into_iter()
        .filter_map(|pid| {
            // SAFETY: a struct of plain numbers, filled in by the call below,
            // which is passed its size and says how much it filled in.
            let (info, got) = unsafe {
                let mut info: libc::proc_bsdinfo = std::mem::zeroed();
                let into = (&raw mut info).cast();
                let got = libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, into, SIZE);
                (info, got)
            };
            (got == SIZE && info.pbi_status != libc::SZOMB).then_some(Process {
                pid,
                parent: info.pbi_ppid as libc::pid_t,
                started: info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec,
            })
        })
        .collect()
}

#[cfg(target_os = "linux")]
fn processes() -> Vec<Process> {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let pid = entry.file_name().to_str()?.parse().ok()?;
            read_stat(pid, &std::fs::read(entry.path().join("stat")).ok()?)
        })
        .collect()
}

/// What /proc/…/stat says of a program: its id, its name in brackets (which
/// can have spaces and brackets in it, and be cut short half way through a
/// letter), its state, its parent's id, and, 18 further on, when it started.
#[cfg(target_os = "linux")]
fn read_stat(pid: libc::pid_t, stat: &[u8]) -> Option<Process> {
    let name_ends = stat.iter().rposition(|&b| b == b')')?;
    let rest = std::str::from_utf8(&stat[name_ends + 1..]).ok()?;
    let mut parts = rest.split_whitespace();
    let (state, parent) = (parts.next()?, parts.next()?);
    (state != "Z").then_some(Process {
        pid,
        parent: parent.parse().ok()?,
        started: parts.nth(17)?.parse().ok()?,
    })
}

#[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
fn processes() -> Vec<Process> {
    Vec::new()
}

/// Once the work that was being stopped has ended: delete what yt-dlp's
/// Windows build unpacked and, being ended, left. Nothing to do elsewhere.
pub fn stopped_one() {
    #[cfg(windows)]
    windows::empty_temp();
}

/// Windows: give the programs this one starts a temporary folder of this
/// run's own. Call near the start of main, before any thread starts.
#[cfg(windows)]
pub fn own_temp_folder() {
    windows::own_temp_folder();
}

/// Whether stopping has begun.
pub fn stopping() -> bool {
    STOPPING.load(Ordering::SeqCst)
}

/// Once the work has ended: if that's because of stopping, on another thread,
/// wait for it to finish tidying up. It ends the program when it has. (It
/// stops yt-dlp, ffmpeg or curl first, so the work fails and gets here.)
pub fn wait_if_stopping() {
    while stopping() {
        std::thread::park();
    }
}

/// Another program is about to be started (see `program::command`).
pub fn starting_one() {
    STOPPED_THEM.store(false, Ordering::SeqCst);
}

/// A program this one started has ended. If it was ended by a stop from
/// outside (Ctrl-C, or on Windows the window closing, reaches every program
/// in the terminal at once, and it can end before the stop here has been
/// taken), wait a moment for the stop. Then, if stopping, go no further: a
/// program that was stopped looks like one that failed, which would
/// otherwise mean trying the next source (audit B1).
/// `interrupted`: it said it was stopped, as yt-dlp does when it catches
/// Ctrl-C itself and ends as if it had failed.
pub fn after_helper(status: std::process::ExitStatus, interrupted: bool) {
    let by_a_stop = interrupted || ended_by_a_stop(status);
    if by_a_stop && !STOPPED_THEM.load(Ordering::SeqCst) {
        let asked = Instant::now();
        // Nor if it was one of those stopped here after all: another can have
        // been started beside it meanwhile.
        while !stopping()
            && !STOPPED_THEM.load(Ordering::SeqCst)
            && asked.elapsed() < Duration::from_secs(1)
        {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    wait_if_stopping();
}

/// Whether a program ended because of Ctrl-C, a hang-up or a request to stop.
fn ended_by_a_stop(status: std::process::ExitStatus) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        matches!(
            status.signal(),
            Some(libc::SIGINT | libc::SIGTERM | libc::SIGHUP)
        )
    }
    // STATUS_CONTROL_C_EXIT: what Windows gives a program ended by Ctrl-C,
    // Ctrl-Break or its window closing.
    #[cfg(windows)]
    {
        status.code() == Some(0xC000_013A_u32 as i32)
    }
}

/// Windows: stop, as for Ctrl-C, when the event with this name is set.
#[cfg(windows)]
pub fn stop_on(event: &str) {
    windows::stop_on(event);
}

/// Open the full screen.
///
/// Not with ratatui's panic hook, nor closed with `ratatui::restore` as that
/// does, nor by dropping its `Terminal`: when they can't put the terminal
/// back, because it has gone (an SSH connection dropped), they print so, which
/// panics for the same reason. In a panic hook that ends the program there and
/// then, with nothing tidied up.
pub fn open_screen() -> std::io::Result<ManuallyDrop<DefaultTerminal>> {
    on_screen(|| {
        SCREEN_UP.store(true, Ordering::SeqCst);
        let hook = std::panic::take_hook();
        let terminal = ratatui::try_init();
        std::panic::set_hook(Box::new(move |info| {
            // Not both: closing the screen again would move the cursor.
            if ROW_TAKEN.load(Ordering::SeqCst) {
                put_row_back(false);
            } else {
                restore_terminal();
            }
            hook(info);
        }));
        if terminal.is_ok() {
            // Whether it's light: only with nothing typed waiting, which the
            // answer would be read past and lost (that's kept for later).
            if !crossterm_poll_now() {
                crate::look::find_out_if_light();
            }
            listen_again();
        } else {
            put_screen_away();
        }
        terminal.map(ManuallyDrop::new)
    })
}

/// Close the full screen.
pub fn close_screen() {
    on_screen(put_screen_away);
}

fn put_screen_away() {
    if SCREEN_UP.swap(false, Ordering::SeqCst) {
        restore_terminal();
    }
}

/// Have the terminal stop telling of the mouse, and hide the cursor, while the
/// screen is still up but nothing's read any more.
pub fn stop_listening() {
    #[cfg(not(windows))]
    let _ = execute!(stdout(), DisableBracketedPaste);
    let _ = execute!(stdout(), DisableMouseCapture, Hide);
}

/// Have it tell of the mouse and of pasting again, after `stop_listening`.
pub fn listen_again() {
    let _ = execute!(stdout(), EnableMouseCapture);
    // So that a pasted block arrives whole, as one thing. Not on Windows: the
    // marks a terminal puts round it would arrive as key presses there, Esc
    // first.
    #[cfg(not(windows))]
    let _ = execute!(stdout(), EnableBracketedPaste);
}

/// Once the full screen has closed: take the row the cursor's on, to draw on
/// it. What's typed isn't shown there meanwhile. Whether it could be.
pub fn take_row() -> bool {
    on_screen(|| {
        ROW_TAKEN.store(true, Ordering::SeqCst);
        let taken = enable_raw_mode().and_then(|()| execute!(stdout(), Hide));
        if taken.is_err() {
            put_row_back(false);
        }
        taken.is_ok()
    })
}

/// Give it back for the shell, with the cursor at its start, emptied unless
/// what's on it `stays`.
pub fn give_row_back(stays: bool) {
    on_screen(|| put_row_back(stays));
}

fn put_row_back(stays: bool) {
    if ROW_TAKEN.swap(false, Ordering::SeqCst) {
        let _ = execute!(stdout(), MoveToColumn(0));
        if !stays {
            let _ = execute!(stdout(), Clear(ClearType::UntilNewLine));
        }
        let _ = disable_raw_mode();
        hand_over_typed();
        let _ = execute!(stdout(), Show);
    }
}

/// As it was before the full screen, as far as can be. Never panics.
fn restore_terminal() {
    #[cfg(not(windows))]
    let _ = execute!(stdout(), DisableBracketedPaste);
    let _ = execute!(stdout(), DisableMouseCapture);
    let _ = ratatui::try_restore();
    hand_over_typed();
    let _ = execute!(stdout(), Show);
}

/// What was typed and not read is for whatever reads the terminal next. On a
/// Mac, where keys are waited for with kqueue as here, a program that reads a
/// line at a time wasn't given it until something more was typed: this has it
/// looked at again.
fn hand_over_typed() {
    #[cfg(target_os = "macos")]
    // SAFETY: it's given room for what it writes, and that's only used once
    // it has been written.
    unsafe {
        let mut now = std::mem::MaybeUninit::<libc::termios>::uninit();
        if libc::tcgetattr(libc::STDIN_FILENO, now.as_mut_ptr()) == 0 {
            let mut now = now.assume_init();
            now.c_lflag |= libc::PENDIN;
            libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &raw const now);
        }
    }
}

/// Open, close or draw on the full screen, taking turns with stopping. Once
/// stopping has begun this waits until the program exits.
/// Whether something typed is waiting to be read. If that can't be told,
/// as if it is.
fn crossterm_poll_now() -> bool {
    ratatui::crossterm::event::poll(std::time::Duration::ZERO).unwrap_or(true)
}

pub fn on_screen<R>(f: impl FnOnce() -> R) -> R {
    let _turn = SCREEN.lock().unwrap_or_else(PoisonError::into_inner);
    f()
}

/// Draw on the full screen, keeping a copy of what's drawn for `last_drawn`.
pub fn draw(terminal: &mut DefaultTerminal, f: impl FnOnce(&mut Frame)) -> std::io::Result<()> {
    on_screen(|| {
        let page = |frame: &mut Frame| {
            f(frame);
            crate::look::finish(frame.buffer_mut());
        };
        let drawn = terminal.draw(page)?.buffer.clone();
        *DRAWN.lock().unwrap_or_else(PoisonError::into_inner) = Some(drawn);
        Ok(())
    })
}

/// What's on the full screen, once.
pub fn last_drawn() -> Option<Buffer> {
    let mut drawn = DRAWN.lock().unwrap_or_else(PoisonError::into_inner);
    drawn.take()
}

/// Stop now: put the terminal back if the full screen is up, stop yt-dlp,
/// ffmpeg or curl if one is running (and anything they started), delete
/// what's registered, and exit.
pub fn stop() -> ! {
    stop_after(|| {})
}

/// Stop, as `stop` does, doing `first` once stopping has begun: once nothing
/// more can be copied, printed or saved. For the live screen's Quit key, which
/// puts the screen away and says "Stopped." first, and mustn't leave a moment
/// in between when a file could still be saved.
pub fn stop_after(first: impl FnOnce()) -> ! {
    if STOPPING.swap(true, Ordering::SeqCst) {
        // Already stopping on another thread, which will exit.
        loop {
            std::thread::park();
        }
    }
    // From here on nothing is copied, printed or saved. Something already
    // under way is finished (or given up on, if it's stuck), since half of it
    // would be worse.
    OUTPUT.wait(STUBBORN);
    first();
    // Wait for a frame being drawn to finish, then draw no more.
    let _screen = SCREEN.lock().unwrap_or_else(PoisonError::into_inner);
    put_screen_away();
    put_row_back(false);
    // On the live screen Ctrl-C and q arrive as key presses, and a signal
    // from elsewhere reaches only this program, so pass it on.
    let asked = Instant::now();
    stop_programs(false);
    // Let them stop writing. The work carries on meanwhile, so anything it
    // starts in that time is stopped too.
    std::thread::sleep(Duration::from_millis(300));
    let mut running = stop_programs(false);
    // Time to tidy up after themselves. One still running then would go on
    // writing after what's registered is deleted, so it's made to stop.
    while running && asked.elapsed() < STUBBORN {
        std::thread::sleep(Duration::from_millis(50));
        running = see_programs();
    }
    while running && asked.elapsed() < STUBBORN + Duration::from_secs(1) {
        running = stop_programs(true);
        std::thread::sleep(Duration::from_millis(20));
    }
    remove_registered();
    // Spinners hide the cursor, so show it again, if it's a terminal they
    // were on. After a hang-up there's no terminal, so ignore errors.
    let mut out = std::io::stderr();
    if out.is_terminal() {
        let _ = out.write_all(b"\x1b[?25h");
    }
    let _ = out.write_all(b"\n");
    // At once, not by way of the exit handlers: the speech engine's crash if
    // it's loading its model on another thread at the time.
    #[cfg(unix)]
    // SAFETY: ends the program, nothing else.
    unsafe {
        libc::_exit(130)
    }
    #[cfg(not(unix))]
    std::process::exit(130)
}

fn remove_registered() {
    if let Ok(paths) = PATHS.lock() {
        for p in paths.iter() {
            remove(p);
        }
    }
}

fn remove(p: &Path) {
    // Windows won't delete a file a program still has open, and a program
    // just stopped can take a moment to let go of its files.
    let tries = if cfg!(windows) { 10 } else { 1 };
    for i in 0..tries {
        if i > 0 {
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = if p.is_dir() {
            std::fs::remove_dir_all(p)
        } else {
            std::fs::remove_file(p)
        };
        if !p.exists() {
            return;
        }
    }
}

#[cfg(windows)]
mod windows {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Console::{
        CTRL_CLOSE_EVENT, CTRL_LOGOFF_EVENT, CTRL_SHUTDOWN_EVENT, SetConsoleCtrlHandler,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectBasicProcessIdList, JobObjectExtendedLimitInformation, QueryInformationJobObject,
        SetInformationJobObject,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, INFINITE, OpenEventW, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        PROCESS_TERMINATE, SYNCHRONIZATION_SYNCHRONIZE, TerminateProcess, WaitForSingleObject,
    };

    /// This run's own temporary folder, if it has one.
    static TEMP: std::sync::Mutex<Option<std::path::PathBuf>> = std::sync::Mutex::new(None);

    /// yt-dlp's Windows build unpacks itself into a temporary folder each
    /// time it runs, and leaves it there if it's ended. So the programs this
    /// one starts get a temporary folder of this run's own (TEMP and TMP),
    /// deleted however the run ends.
    pub fn own_temp_folder() {
        let dir = std::env::temp_dir().join(format!("transclip-{}", std::process::id()));
        if std::fs::create_dir_all(&dir).is_err() {
            return;
        }
        super::register(&dir);
        // SAFETY: called near the start of main, before any other thread runs.
        unsafe {
            std::env::set_var("TEMP", &dir);
            std::env::set_var("TMP", &dir);
        }
        if let Ok(mut temp) = TEMP.lock() {
            *temp = Some(dir);
        }
    }

    pub fn finish() {
        let dir = TEMP.lock().ok().and_then(|mut t| t.take());
        if let Some(dir) = dir {
            super::unregister(&dir);
            super::remove(&dir);
        }
    }

    /// Delete what's in this run's own temporary folder, but not the folder.
    pub fn empty_temp() {
        let dir = TEMP.lock().ok().and_then(|t| t.clone());
        let entries = dir.and_then(|d| std::fs::read_dir(d).ok());
        for entry in entries.into_iter().flatten().flatten() {
            super::remove(&entry.path());
        }
    }

    /// Stop when the event with this name is set. If it can't be opened or
    /// waited for, the run just can't be stopped this way.
    pub fn stop_on(event: &str) {
        let name: Vec<u16> = event.encode_utf16().chain([0]).collect();
        // SAFETY: the name ends in a 0, and outlives the call.
        let event = unsafe { OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, 0, name.as_ptr()) } as usize;
        if event == 0 {
            return;
        }
        let _ = std::thread::Builder::new().spawn(move || {
            // SAFETY: the handle opened above, kept for the life of the program.
            if unsafe { WaitForSingleObject(event as HANDLE, INFINITE) } == WAIT_OBJECT_0 {
                super::stop();
            }
        });
    }

    /// The job this program and everything it starts belong to (0: none).
    /// Windows can't tell which programs this one started from their process
    /// ids alone (a finished program's id is reused), but a job knows.
    static JOB: AtomicUsize = AtomicUsize::new(0);

    pub fn install() {
        join_job();
        // SAFETY: a plain function, registered for the life of the program.
        // Called first, as the most recently added handler.
        unsafe { SetConsoleCtrlHandler(Some(on_console_event), 1) };
    }

    /// Put this program in a job of its own. Everything it starts joins too,
    /// and Windows ends them all if this program is ended without warning.
    fn join_job() {
        // SAFETY: the limits struct is zeroed apart from the flag set, and
        // passed with its size; the job handle is kept (on success) for the
        // life of the program, or closed.
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return;
            }
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let limited = SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            ) != 0;
            if !limited || AssignProcessToJobObject(job, GetCurrentProcess()) == 0 {
                CloseHandle(job);
                return;
            }
            JOB.store(job as usize, Ordering::SeqCst);
        }
    }

    /// End every other program in the job: yt-dlp, ffmpeg or curl, and
    /// whatever they started. Without a job, nothing is ended.
    pub fn end_children() {
        let job = JOB.load(Ordering::SeqCst) as HANDLE;
        if job.is_null() {
            return;
        }
        let me = std::process::id();
        for pid in in_job(job) {
            if pid == me {
                continue;
            }
            // The list is ids, and a program that has just finished can
            // have its id reused by another, so end the program this handle
            // opened only if it's in the job. A failed check counts as no.
            // SAFETY: a handle opened for this one process, closed after.
            unsafe {
                let h = OpenProcess(
                    PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION,
                    0,
                    pid,
                );
                if !h.is_null() {
                    let mut in_job = 0;
                    if IsProcessInJob(h, job, &mut in_job) != 0 && in_job != 0 {
                        TerminateProcess(h, 130);
                    }
                    CloseHandle(h);
                }
            }
        }
    }

    /// The process ids in `job` (up to 256 of them; there are a handful).
    fn in_job(job: HANDLE) -> Vec<u32> {
        /// JOBOBJECT_BASIC_PROCESS_ID_LIST, with room for its list.
        #[repr(C)]
        struct List {
            assigned: u32,
            listed: u32,
            ids: [usize; 256],
        }
        // SAFETY: a zeroed struct of the documented layout, passed with its
        // size. Only the ids Windows says it listed are read.
        unsafe {
            let mut list: List = std::mem::zeroed();
            QueryInformationJobObject(
                job,
                JobObjectBasicProcessIdList,
                (&raw mut list).cast(),
                std::mem::size_of::<List>() as u32,
                std::ptr::null_mut(),
            );
            let n = (list.listed as usize).min(list.ids.len());
            list.ids[..n].iter().map(|&id| id as u32).collect()
        }
    }

    /// Closing the window, the SSH connection dropping, signing out or
    /// shutting down: Windows ends the program as soon as this returns (or
    /// after about 5 seconds), so tidy up here and now. Ctrl-C and
    /// Ctrl-Break go on to the usual handler.
    unsafe extern "system" fn on_console_event(event: u32) -> i32 {
        match event {
            CTRL_CLOSE_EVENT | CTRL_LOGOFF_EVENT | CTRL_SHUTDOWN_EVENT => {
                super::STOPPING.store(true, Ordering::SeqCst);
                // Little time, so a moment for what's being saved.
                super::OUTPUT.wait(std::time::Duration::from_secs(1));
                end_children();
                super::remove_registered();
                1
            }
            _ => 0,
        }
    }
}

#[cfg(test)]
mod gate {
    use super::*;
    use std::sync::mpsc;

    fn gate() -> &'static Gate {
        Box::leak(Box::new(Gate {
            shut: Box::leak(Box::new(AtomicBool::new(false))),
            passing: RwLock::new(()),
        }))
    }

    #[test]
    fn lets_things_through_until_it_is_shut_and_then_nothing() {
        let gate = gate();
        assert_eq!(gate.pass(|| 1), Some(1));
        gate.shut.store(true, Ordering::SeqCst);
        let mut ran = false;
        assert_eq!(gate.pass(|| ran = true), None);
        assert!(!ran);
        assert!(gate.wait(Duration::ZERO));
    }

    /// The race in audit B1: a copy that had started when the stop came is
    /// finished before the program ends, and one that comes after isn't
    /// started, though the first is still going.
    #[test]
    fn what_is_going_through_when_it_is_shut_is_waited_for() {
        let gate = gate();
        let done: &'static AtomicBool = Box::leak(Box::new(AtomicBool::new(false)));
        let (inside, is_inside) = mpsc::channel();
        let (go_on, may_go_on) = mpsc::channel::<()>();
        let first = std::thread::spawn(move || {
            gate.pass(|| {
                inside.send(()).unwrap();
                may_go_on.recv().unwrap();
                std::thread::sleep(Duration::from_millis(150));
                done.store(true, Ordering::SeqCst);
            })
        });
        is_inside.recv().unwrap();
        gate.shut.store(true, Ordering::SeqCst);
        // A second can't start, and doesn't wait for the first to find that
        // out: the first is held until after this.
        assert_eq!(gate.pass(|| "second"), None);
        // Stuck, it isn't waited for for ever.
        assert!(!gate.wait(Duration::from_millis(50)));
        go_on.send(()).unwrap();
        // Let go, it's waited for until it has finished.
        assert!(gate.wait(Duration::from_secs(5)));
        assert!(done.load(Ordering::SeqCst));
        assert_eq!(first.join().unwrap(), Some(()));
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// This program and one it starts are in the list, and the started one
    /// isn't once it has ended, before anyone has noticed.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn lists_the_programs_running_with_their_parents() {
        let me = std::process::id() as libc::pid_t;
        let mut child = std::process::Command::new("sleep")
            .arg("60")
            .spawn()
            .unwrap();
        let pid = child.id() as libc::pid_t;
        let find = |list: &[Process], pid| list.iter().find(|p| p.pid == pid).cloned();
        let list = processes();
        assert!(find(&list, me).is_some());
        let first = find(&list, pid).unwrap();
        assert_eq!(first.parent, me);
        assert!(first.started > 0);
        assert!(find(&processes(), pid).unwrap().same_as(&first));
        child.kill().unwrap();
        let start = std::time::Instant::now();
        while find(&processes(), pid).is_some() {
            assert!(start.elapsed() < Duration::from_secs(10), "still listed");
            std::thread::sleep(Duration::from_millis(10));
        }
        child.wait().unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn reads_what_linux_says_of_a_program() {
        let rest = "S 7 42 42 0 -1 4194560 1 0 0 0 0 0 0 0 20 0 1 0 98765 1 2";
        // The last is a name cut short half way through its last letter.
        for name in [&b"yt-dlp"[..], b"a) odd (name", b"t\xc3\xa9l\xc3"] {
            let stat = [b"42 (", name, b") ", rest.as_bytes()].concat();
            let p = read_stat(42, &stat).unwrap();
            assert_eq!((p.pid, p.parent, p.started), (42, 7, 98765));
        }
        let ended = format!("42 (yt-dlp) {}", rest.replace("S 7", "Z 7"));
        assert!(read_stat(42, ended.as_bytes()).is_none());
        assert!(read_stat(42, b"rubbish").is_none());
    }
}
