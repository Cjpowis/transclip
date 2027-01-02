//! Copying to the clipboard of whatever device you're looking at.
//!
//! Uses OSC 52: a terminal escape code that asks your terminal app (Termius
//! on the iPhone, for example) to put text on its own clipboard. It travels
//! through SSH untouched, so it reaches the phone, not the computer. When
//! you're sat at the computer itself, its own clipboard is used: pbcopy on a
//! Mac, the Windows clipboard on Windows.

use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Context, Result};
use base64::Engine;

/// Whether this system has a clipboard of its own that Transclip fills.
const HAS_LOCAL_CLIPBOARD: bool = cfg!(any(target_os = "macos", windows));

/// The terminal this program is running in, opened directly so the escape
/// code reaches it even when the output is going somewhere else.
#[cfg(unix)]
const TERMINAL: &str = "/dev/tty";
#[cfg(windows)]
const TERMINAL: &str = "CONOUT$";

/// Copy `text`, unless the run is being stopped: then nothing is copied, and
/// this waits for the program to end (see `cleanup::deliver`).
pub fn copy(text: &str) -> Result<()> {
    crate::cleanup::deliver(|| copy_now(text))
}

fn copy_now(text: &str) -> Result<()> {
    let local = !over_ssh() && HAS_LOCAL_CLIPBOARD;
    if local {
        copy_here(text)?;
        if cfg!(windows) {
            // OSC 52 would only put it on this same clipboard again, through
            // a console that may not understand it and print it instead.
            return Ok(());
        }
    }
    let codes = if std::env::var_os("TMUX").is_some() {
        through_tmux(text)
    } else {
        osc52(text)
    };
    if codes.is_empty() {
        return Ok(());
    }
    match OpenOptions::new().write(true).open(TERMINAL) {
        Ok(mut tty) => {
            tty.write_all(codes.as_bytes())?;
            tty.flush()?;
        }
        Err(e) if !local => return Err(e).context("no terminal to copy through"),
        Err(_) => {}
    }
    Ok(())
}

fn osc52(text: &str) -> String {
    let b64 = base64::engine::general_purpose::STANDARD.encode(text.as_bytes());
    format!("\x1b]52;c;{b64}\x07")
}

/// How tmux lets a copy out to the terminal it's in.
#[derive(Debug, PartialEq)]
enum WayOut {
    /// Wrapped in a code that it passes on as it is.
    Wrapped,
    /// Plain, which it understands.
    Plain,
    /// Neither, as it's set up when it's installed. Then it has to be asked.
    Asked,
}

/// The escape codes to write inside tmux. It drops, unseen, any that it isn't
/// set up to let out. None if tmux has sent the copy on itself.
fn through_tmux(text: &str) -> String {
    let plain = osc52(text);
    let wrapped = format!("\x1bPtmux;\x1b{plain}\x1b\\");
    match tmux_settings().as_deref().map(way_out) {
        Some(WayOut::Wrapped) => wrapped,
        Some(WayOut::Plain) => plain,
        Some(WayOut::Asked) if tmux_sends(text) => String::new(),
        // There's no telling, so both.
        _ => plain + &wrapped,
    }
}

/// tmux's `set-clipboard` and `allow-passthrough`, with a space between.
fn tmux_settings() -> Option<String> {
    let asked = Command::new("tmux")
        .args(["display-message", "-p"])
        .arg("#{set-clipboard} #{allow-passthrough}")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let settings = String::from_utf8(asked.stdout).ok()?;
    (asked.status.success() && settings.contains(' ')).then_some(settings)
}

fn way_out(settings: &str) -> WayOut {
    let (clipboard, passthrough) = settings
        .trim_end_matches('\n')
        .split_once(' ')
        .unwrap_or_default();
    match (clipboard, passthrough) {
        // Before tmux 3.3 there's no such setting, and it passes them all on.
        // In 3.3, "on" is 1.
        (_, "on" | "all" | "1" | "") => WayOut::Wrapped,
        ("on", _) => WayOut::Plain,
        _ => WayOut::Asked,
    }
}

/// Give the text to tmux, to send on to the terminal (which needs tmux 3.2).
/// Whether it took it.
fn tmux_sends(text: &str) -> bool {
    let Ok(mut tmux) = Command::new("tmux")
        .args(["load-buffer", "-w", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let mut stdin = tmux.stdin.take().expect("piped stdin");
    let given = stdin.write_all(text.as_bytes());
    drop(stdin);
    tmux.wait().is_ok_and(|s| s.success()) && given.is_ok()
}

/// Whether `link_here` can look at a clipboard.
pub const CAN_READ: bool = cfg!(any(target_os = "macos", all(test, not(windows))));

/// Apple can take a moment to fetch what was copied on another device.
const FETCHING: Duration = Duration::from_secs(4);

/// The link on this Mac's own clipboard, if a link Transclip can use is all
/// that's there. Over SSH too: with Apple's Universal Clipboard, a link that's
/// copied on an iPhone nearby is on the Mac's. What else is there is never
/// shown, kept or logged.
pub fn link_here() -> Option<String> {
    let mut child = Command::new("pbpaste")
        .env("LC_ALL", "en_US.UTF-8")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let out = child.stdout.take()?;
    let (tell, told) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        // One byte past the longest, which `only_link` then refuses.
        let mut text = Vec::new();
        let read = out.take(LONGEST_LINK as u64 + 1).read_to_end(&mut text);
        let _ = tell.send(read.is_ok().then_some(text));
    });
    let text = told.recv_timeout(FETCHING).ok().flatten();
    let _ = child.kill();
    let _ = child.wait();
    only_link(&String::from_utf8(text?).ok()?)
}

const LONGEST_LINK: usize = 4096;

/// `text`, if it's one supported link and nothing else: a transcript that's
/// been copied has its video's link in it.
fn only_link(text: &str) -> Option<String> {
    let link = text.trim();
    let one =
        text.len() <= LONGEST_LINK && !link.contains(|c: char| c.is_whitespace() || c.is_control());
    (one && link.contains("://") && crate::links::read(link).is_ok()).then(|| link.to_string())
}

fn over_ssh() -> bool {
    ["SSH_CONNECTION", "SSH_TTY", "SSH_CLIENT"]
        .iter()
        .any(|v| std::env::var_os(v).is_some())
}

#[cfg(target_os = "macos")]
fn copy_here(text: &str) -> Result<()> {
    // Without a UTF-8 locale pbcopy reads its input as plain ASCII and
    // mangles accents, curly quotes and symbols. LC_ALL, because it wins
    // over any LC_CTYPE or LANG the shell passes down.
    let mut child = Command::new("pbcopy")
        .env("LC_ALL", "en_US.UTF-8")
        .stdin(Stdio::piped())
        .spawn()
        .context("couldn't run pbcopy")?;
    child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(text.as_bytes())?;
    if !child.wait()?.success() {
        anyhow::bail!("pbcopy failed");
    }
    Ok(())
}

#[cfg(windows)]
fn copy_here(text: &str) -> Result<()> {
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock,
    };
    use windows_sys::Win32::System::Ole::CF_UNICODETEXT;

    let wide = windows_text(text);
    // Another program can have the clipboard open for a moment (a clipboard
    // manager, say), so wait a little for it rather than fail at once.
    let mut opened = false;
    for _ in 0..20 {
        // SAFETY: no window owns the clipboard; this only asks to open it.
        if unsafe { OpenClipboard(std::ptr::null_mut()) } != 0 {
            opened = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    if !opened {
        anyhow::bail!("couldn't open the Windows clipboard (another program is using it)");
    }
    // SAFETY: the clipboard is open (and closed below whatever happens). The
    // memory is sized for `wide`, locked while it's copied in, and freed here
    // unless SetClipboardData succeeds, after which Windows owns it.
    let put = unsafe {
        let bytes = wide.len() * std::mem::size_of::<u16>();
        let mem = GlobalAlloc(GMEM_MOVEABLE, bytes);
        if EmptyClipboard() == 0 || mem.is_null() {
            if !mem.is_null() {
                GlobalFree(mem);
            }
            false
        } else {
            let dst = GlobalLock(mem).cast::<u16>();
            if dst.is_null() {
                GlobalFree(mem);
                false
            } else {
                std::ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
                GlobalUnlock(mem);
                if SetClipboardData(u32::from(CF_UNICODETEXT), mem).is_null() {
                    GlobalFree(mem);
                    false
                } else {
                    true
                }
            }
        }
    };
    // SAFETY: opened above.
    unsafe { CloseClipboard() };
    if !put {
        anyhow::bail!("couldn't put the transcript on the Windows clipboard");
    }
    Ok(())
}

#[cfg(not(any(target_os = "macos", windows)))]
fn copy_here(_text: &str) -> Result<()> {
    Ok(())
}

/// Text as Windows programs expect it on the clipboard: UTF-16, lines
/// ending in CR LF (older programs run them together otherwise), and a
/// zero at the end.
#[cfg(any(windows, test))]
fn windows_text(text: &str) -> Vec<u16> {
    text.replace("\r\n", "\n")
        .replace('\n', "\r\n")
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_text_uses_crlf_and_ends_in_zero() {
        let w = windows_text("one\ntwo\r\nthree – é");
        assert_eq!(w.last(), Some(&0));
        let back = String::from_utf16(&w[..w.len() - 1]).unwrap();
        assert_eq!(back, "one\r\ntwo\r\nthree – é");
    }

    #[test]
    fn only_one_supported_link_counts_as_a_copied_link() {
        let short = "https://youtube.com/shorts/SJd3pggpdS4?is=qt50G85H__AyAhPf";
        assert_eq!(only_link(&format!(" {short}\n")).as_deref(), Some(short));
        for no in [
            "",
            "hunter2",
            "jNQXAC9IVRw",
            "https://example.com/a",
            &format!("A title\n{short}\n\nThe words"),
            &format!("{short}{}", "a".repeat(LONGEST_LINK)),
            &format!("{short}\u{1b}[31m"),
        ] {
            assert_eq!(only_link(no), None, "{no:?}");
        }
    }

    #[test]
    fn goes_the_way_tmux_lets_it() {
        for (settings, way) in [
            ("on off\n", WayOut::Plain),
            ("external on\n", WayOut::Wrapped),
            ("off all\n", WayOut::Wrapped),
            ("on on\n", WayOut::Wrapped),
            ("external off\n", WayOut::Asked),
            ("off off\n", WayOut::Asked),
            // tmux 3.3, and before it.
            ("external 1\n", WayOut::Wrapped),
            ("external 0\n", WayOut::Asked),
            ("external \n", WayOut::Wrapped),
        ] {
            assert_eq!(way_out(settings), way, "{settings:?}");
        }
    }
}
