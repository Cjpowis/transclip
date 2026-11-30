//! Two things only Windows needs: finding yt-dlp, ffmpeg and Deno, and
//! keeping an error on screen when Transclip was started from the Start menu
//! or a desktop shortcut.

use std::io::{BufRead, IsTerminal, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

/// Set when this run is the installer's, which waits for no one.
pub static NO_PAUSE: AtomicBool = AtomicBool::new(false);

/// Where Transclip finds yt-dlp, ffmpeg and Deno: first the `tools` folder
/// the installer put beside transclip.exe (so the copies it installed and
/// knows about are the ones used), then this run's PATH, then anything a
/// program installed since this run's parent started: entries of the PATH
/// saved in the registry, and winget's Links folders, which a program
/// already running (the installer that opens Transclip at the end, say)
/// doesn't see yet. Call before any thread starts.
pub fn find_helper_programs() {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
    let mut changed = false;
    if let Some(tools) = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.join("tools")))
        .filter(|t| t.is_dir())
    {
        dirs.retain(|d| d != &tools);
        dirs.insert(0, tools);
        changed = true;
    }
    let mut later: Vec<PathBuf> = Vec::new();
    for saved in [saved_path(true), saved_path(false)].into_iter().flatten() {
        later.extend(std::env::split_paths(&saved).filter(|p| p.is_absolute()));
    }
    if let Some(local) = dirs::data_local_dir() {
        later.push(local.join("Microsoft").join("WinGet").join("Links"));
    }
    if let Some(pf) = std::env::var_os("ProgramFiles") {
        later.push(PathBuf::from(pf).join("WinGet").join("Links"));
    }
    for place in later {
        if place.is_dir() && !dirs.contains(&place) {
            dirs.push(place);
            changed = true;
        }
    }
    if changed && let Ok(joined) = std::env::join_paths(dirs) {
        // SAFETY: called first thing in main, before any other thread runs.
        unsafe { std::env::set_var("PATH", joined) };
    }
}

/// The PATH saved in the registry, for this user or for everyone, with
/// %VARIABLES% filled in.
fn saved_path(user: bool) -> Option<std::ffi::OsString> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW,
    };
    let wide = |s: &str| -> Vec<u16> {
        std::ffi::OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    };
    let (key, sub) = if user {
        (HKEY_CURRENT_USER, wide("Environment"))
    } else {
        (
            HKEY_LOCAL_MACHINE,
            wide(r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment"),
        )
    };
    let name = wide("Path");
    let read = |buf: *mut u16, bytes: &mut u32| -> bool {
        // SAFETY: `buf` is null (asking only for the size) or has room for
        // `bytes`. RRF_RT_REG_SZ also reads REG_EXPAND_SZ values, expanded.
        unsafe {
            RegGetValueW(
                key,
                sub.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buf.cast(),
                bytes,
            ) == 0
        }
    };
    let mut bytes = 0u32;
    if !read(std::ptr::null_mut(), &mut bytes) {
        return None;
    }
    let mut buf = vec![0u16; (bytes as usize).div_ceil(2)];
    if !read(buf.as_mut_ptr(), &mut bytes) {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(std::ffi::OsString::from_wide(&buf[..len]))
}

/// Whether this program has the console window to itself: started from the
/// Start menu or a shortcut, rather than typed into a terminal that stays
/// open afterwards.
fn own_window() -> bool {
    use windows_sys::Win32::System::Console::GetConsoleProcessList;
    let mut ids = [0u32; 2];
    // SAFETY: room for two process ids, and its length, are passed.
    let n = unsafe { GetConsoleProcessList(ids.as_mut_ptr(), ids.len() as u32) };
    n == 1
}

/// A window of its own (from the Start menu or a shortcut) is titled with
/// transclip.exe's whole path unless told otherwise.
pub fn name_own_window() {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::Console::SetConsoleTitleW;
    if own_window() {
        // Through the console itself, not an escape code that would land in
        // stdout if that's going somewhere else.
        let title: Vec<u16> = std::ffi::OsStr::new("Transclip")
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: a NUL-terminated wide string that outlives the call.
        unsafe { SetConsoleTitleW(title.as_ptr()) };
    }
}

/// A window of its own closes the moment the program ends, taking an error
/// message with it, so wait for Enter first. Not for ever: a window nobody
/// can see (a scheduled task, say) would otherwise wait for good.
pub fn pause_before_closing() {
    if NO_PAUSE.load(Ordering::Relaxed) || !std::io::stdin().is_terminal() || !own_window() {
        return;
    }
    eprint!("\nPress Enter to close this window.");
    let _ = std::io::stderr().flush();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = std::io::stdin().lock().read_line(&mut line);
        let _ = tx.send(());
    });
    let _ = rx.recv_timeout(std::time::Duration::from_secs(10 * 60));
}
