//! `transclip --report`: a short description of this setup and the last
//! problem, to paste into a GitHub issue. The home folder's path (it holds
//! the username), links, and the ids of videos, playlists and accounts on
//! any site are left out.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::platform::{self, Platform};

pub const NEW_ISSUE: &str = "https://github.com/Cjpowis/transclip/issues/new";

fn last_error_file() -> Option<PathBuf> {
    Some(dirs::cache_dir()?.join("transclip").join("last-error"))
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Keep a failed run's message for the next report. Best effort.
pub fn record_error(msg: &str) {
    let Some(path) = last_error_file() else {
        return;
    };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&path, format!("{}\n{}", now(), scrub(msg)));
}

/// The report, ready to paste into an issue.
pub fn build() -> String {
    let mut lines = vec![
        "**Transclip report**".to_string(),
        format!("- Transclip {}", env!("CARGO_PKG_VERSION")),
        format!("- {}", system()),
    ];
    let (version, update) = crate::ytdlp::installed();
    lines.push(match version {
        Some(v) => format!("- yt-dlp {v}, updated with `{update}`"),
        None => "- yt-dlp: not found".into(),
    });
    lines.push(match ffmpeg() {
        Some(v) => format!("- ffmpeg {v}"),
        None => "- ffmpeg: not found".into(),
    });
    lines.push(match crate::transcribe::model_size() {
        Some((bytes, true)) => format!(
            "- Speech model: came with Transclip ({} MB)",
            bytes / 1_000_000
        ),
        Some((bytes, false)) => format!("- Speech model: downloaded ({} MB)", bytes / 1_000_000),
        None => "- Speech model: not downloaded".into(),
    });
    if let Some(mins) = crate::cooldown::remaining() {
        lines.push(format!(
            "- Captions paused for {mins} more min (YouTube said too many requests)"
        ));
    }
    lines.push(match last_error() {
        Some((age, msg)) => format!("- Last problem ({age}):\n\n```\n{msg}\n```"),
        None => "- Last problem: none recorded".into(),
    });
    scrub(&lines.join("\n"))
}

fn output(cmd: &str, args: &[&str]) -> Option<String> {
    let out = crate::program::command(cmd)
        .ok()?
        .args(args)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !text.is_empty()).then_some(text)
}

/// "macOS 26.1 (25B78), Apple M2"
#[cfg(target_os = "macos")]
fn system() -> String {
    let Some(version) = output("sw_vers", &["-productVersion"]) else {
        return "macOS (unknown)".into();
    };
    let build = output("sw_vers", &["-buildVersion"])
        .map(|b| format!(" ({b})"))
        .unwrap_or_default();
    let chip = output("sysctl", &["-n", "machdep.cpu.brand_string"])
        .map(|c| format!(", {c}"))
        .unwrap_or_default();
    format!("macOS {version}{build}{chip}")
}

/// "Windows 10.0.19045.3803, Intel(R) Core(TM) i5-4278U CPU @ 2.60GHz"
#[cfg(windows)]
fn system() -> String {
    // `ver` says "Microsoft Windows [Version 10.0.19045.3803]".
    let Some(version) = output("cmd", &["/C", "ver"]).and_then(|v| {
        let v = v.split("Version ").nth(1)?.trim_end_matches(']').trim();
        (!v.is_empty()).then(|| v.to_string())
    }) else {
        return "Windows (unknown)".into();
    };
    let chip = output(
        "reg",
        &[
            "query",
            r"HKLM\HARDWARE\DESCRIPTION\System\CentralProcessor\0",
            "/v",
            "ProcessorNameString",
        ],
    )
    .and_then(|o| {
        let name = o.split("REG_SZ").nth(1)?.trim();
        (!name.is_empty()).then(|| format!(", {name}"))
    })
    .unwrap_or_default();
    format!("Windows {version}{chip}")
}

#[cfg(not(any(target_os = "macos", windows)))]
fn system() -> String {
    format!("{} (unknown)", std::env::consts::OS)
}

/// From "ffmpeg version 8.0 Copyright (c) ...".
fn ffmpeg() -> Option<String> {
    let text = output("ffmpeg", &["-hide_banner", "-version"])?;
    text.lines()
        .next()?
        .split_whitespace()
        .nth(2)
        .map(str::to_string)
}

fn last_error() -> Option<(String, String)> {
    let text = std::fs::read_to_string(last_error_file()?).ok()?;
    let (when, msg) = text.split_once('\n')?;
    let when: u64 = when.trim().parse().ok()?;
    Some((ago(now().saturating_sub(when)), msg.trim().to_string()))
}

fn ago(secs: u64) -> String {
    match secs {
        0..120 => "just now".into(),
        120..5_400 => format!("{} minutes ago", secs / 60),
        5_400..172_800 => format!("{} hours ago", (secs + 1_800) / 3_600),
        _ => format!("{} days ago", secs / 86_400),
    }
}

/// Leave out what could identify the person: the home folder's path,
/// links, and the ids of videos, playlists and accounts.
pub fn scrub(s: &str) -> String {
    let home = dirs::home_dir().map(|h| h.to_string_lossy().into_owned());
    scrub_with(s, home.as_deref())
}

fn scrub_with(s: &str, home: Option<&str>) -> String {
    let mut s = s.to_string();
    if let Some(h) = home.filter(|h| h.len() > 1) {
        // Windows paths also appear with forward slashes, and with doubled
        // backslashes (as Python, so yt-dlp, writes them), in any case.
        for form in [h.to_string(), h.replace('\\', "/"), h.replace('\\', "\\\\")] {
            s = replace_ignoring_case(&s, &form, "~");
        }
    }
    hide_names(&hide_links(&hide_user_names(&s)))
}

/// Replace `find` wherever it's a whole path: not where it's only the start
/// of a longer folder name (/Users/sam in /Users/samantha).
fn replace_ignoring_case(s: &str, find: &str, with: &str) -> String {
    let lower = s.to_ascii_lowercase();
    let find = find.to_ascii_lowercase();
    let mut out = String::with_capacity(s.len());
    let mut from = 0;
    while let Some(i) = lower[from..].find(&find) {
        let end = from + i + find.len();
        let whole = s[end..]
            .chars()
            .next()
            .is_none_or(|c| c == '\\' || c == '/' || c.is_whitespace() || "'\"),;:]>".contains(c));
        out.push_str(&s[from..from + i]);
        out.push_str(if whole { with } else { &s[from + i..end] });
        from = end;
    }
    out.push_str(&s[from..]);
    out
}

/// Any other user's folder name, as in C:\Users\SAMWIS~1 (Windows' short
/// form of a long name, which the home folder's path doesn't match).
fn hide_user_names(s: &str) -> String {
    let lower = s.to_ascii_lowercase();
    let is_sep = |c: char| c == '\\' || c == '/';
    let mut out = String::with_capacity(s.len());
    let mut from = 0;
    while let Some(i) = lower[from..].find("users") {
        let at = from + i;
        let after = at + "users".len();
        let before_ok = s[..at].chars().next_back().is_some_and(is_sep);
        let seps = s[after..].chars().take_while(|&c| is_sep(c)).count();
        // The whole folder name, spaces and apostrophes included (Jane Doe,
        // O'Connor): up to the next separator, or a character no name can
        // have, or the end of the line.
        let name_len = s[after + seps..]
            .find(|c: char| is_sep(c) || "\"\n\r:<>|?*".contains(c))
            .unwrap_or(s.len() - after - seps);
        if before_ok && seps > 0 && name_len > 0 && &s[after + seps..after + seps + name_len] != "~"
        {
            out.push_str(&s[from..after + seps]);
            out.push_str("(user)");
            from = after + seps + name_len;
        } else {
            out.push_str(&s[from..after]);
            from = after;
        }
    }
    out.push_str(&s[from..]);
    out
}

/// Links: those that start "http://" or "https://", and those to a site
/// Transclip names written without that ("tiktok.com/@someone/video/…").
fn hide_links(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    // In any case: "HTTPS://Example.com/…" is a link too.
    while let Some(i) = rest.to_ascii_lowercase().find("http") {
        let (before, from) = rest.split_at(i);
        out.push_str(before);
        let scheme = from.get(..8).unwrap_or(from).to_ascii_lowercase();
        if scheme.starts_with("https://") || scheme.starts_with("http://") {
            let end = from.find(char::is_whitespace).unwrap_or(from.len());
            out.push_str("(link)");
            rest = &from[end..];
        } else {
            out.push_str(&from[..4]);
            rest = &from[4..];
        }
    }
    out.push_str(rest);
    hide_bare_links(&out)
}

/// A word that's a link to a site Transclip names or refuses, written
/// without its "https://": its address and a path after it.
fn hide_bare_links(s: &str) -> String {
    s.split_inclusive(char::is_whitespace)
        .map(|word| {
            let (link, space) = word.split_at(word.trim_end().len());
            let inner = link.trim_matches(|c: char| "'\"()<>[],;".contains(c));
            let host = inner.split('/').next().unwrap_or("");
            let has_path = inner.len() > host.len() + 1;
            let host = host.to_ascii_lowercase();
            let known =
                Platform::from_host(&host).is_some() || platform::refused_host(&host).is_some();
            if has_path && known {
                format!("{}{space}", link.replace(inner, "(link)"))
            } else {
                word.to_string()
            }
        })
        .collect()
}

/// yt-dlp names the video in its messages, after the name of the part of it
/// that reads the site: "[youtube] dQw4w9WgXcQ: …", "[Reddit] 1abcde: …",
/// "[TikTok] 7106594312292453675: …". A playlist or an account is named after
/// a name of its own: "[youtube:tab] PL…: …", "[youtube:tab] @someone: …"
/// (audit C12), "[tiktok:user] @someone: …". What yt-dlp says itself
/// ("[youtube:tab] Downloading webpage") stays. A YouTube video's id is
/// eleven letters, so "[youtube] search: …" is kept too.
fn hide_names(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('[') {
        let (before, from) = rest.split_at(i);
        out.push_str(before);
        // A tag is one word: "[youtube] ", "[youtube:shorts:pivot] ".
        let tag_end = from[1..]
            .find(|c: char| !(c.is_ascii_alphanumeric() || "_-:.".contains(c)))
            .map(|at| 1 + at);
        let Some(end) = tag_end.filter(|&end| end > 1 && from[end..].starts_with("] ")) else {
            out.push('[');
            rest = &from[1..];
            continue;
        };
        let (tag, after) = from.split_at(end + 2);
        out.push_str(tag);
        let tag = &tag[1..end];
        // What it names runs up to a colon, with no space in it, or up to
        // " page 2:" and the like, when yt-dlp goes through it a page at a time.
        let name = after
            .find(|c: char| c == ':' || c.is_whitespace())
            .unwrap_or(after.len());
        let paged = after[name..]
            .strip_prefix(" page ")
            .map(|n| n.trim_start_matches(|c: char| c.is_ascii_digit()))
            .is_some_and(|n| n.starts_with(':') && n.len() < after.len() - name - 6);
        let named = name > 0 && (after[name..].starts_with(':') || paged);
        // A YouTube video's id is eleven of these, whatever follows it.
        let id = after
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .unwrap_or(after.len());
        let hidden = match tag.split_once(':') {
            None if tag == "youtube" => (id == 11).then_some(("(video)", id)),
            Some(("youtube", _)) => named.then_some(("(playlist or channel)", name)),
            _ => named.then_some(("(id)", name)),
        };
        match hidden {
            Some((words, length)) => {
                out.push_str(words);
                rest = &after[length..];
            }
            None => rest = after,
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Audit C12: a playlist's or a channel's id or handle says as much as a
    /// video's does.
    #[test]
    fn leaves_out_playlists_and_channels() {
        let msg = "yt-dlp couldn't read that link: [youtube:tab] PLrAXtmErZgOeiKm4sgNOknGvNjby9efdf: The playlist does not exist. / [youtube:tab] @SomeoneOnYouTube: This channel does not have a videos tab";
        assert_eq!(
            scrub_with(msg, None),
            "yt-dlp couldn't read that link: [youtube:tab] (playlist or channel): The playlist does not exist. / [youtube:tab] (playlist or channel): This channel does not have a videos tab"
        );
        assert_eq!(
            scrub_with(
                "[youtube:tab] UCuAXFkgsw1L7xaCfnd5JJOw: Downloading webpage",
                None
            ),
            "[youtube:tab] (playlist or channel): Downloading webpage"
        );
        assert_eq!(
            scrub_with(
                "[youtube:tab] PLabcdefgh page 2: Downloading API JSON",
                None
            ),
            "[youtube:tab] (playlist or channel) page 2: Downloading API JSON"
        );
        assert_eq!(
            scrub_with("[youtube:shorts:pivot] abcdefghijk: Redirecting", None),
            "[youtube:shorts:pivot] (playlist or channel): Redirecting"
        );
        // What yt-dlp says for itself stays, and so do half tags.
        for kept in [
            "[youtube:tab] YouTube said: The playlist does not exist.",
            "[youtube:tab] Downloading webpage",
            "[youtube:tab]",
            "[youtube:tab]PLx: no space",
            "[youtube:a b] PLx: not a tag",
            "[youtube:tab] PLx page: no number",
            "[youtube:tab] PLx page 2 of them",
        ] {
            assert_eq!(scrub_with(kept, None), kept);
        }
    }

    #[test]
    fn hides_windows_user_folders_however_they_are_written() {
        let home = Some(r"C:\Users\Sam");
        // Python's doubled backslashes, as in a yt-dlp error.
        assert_eq!(
            scrub_with(
                r"used by another process: 'C:\\Users\\Sam\\AppData\\x'",
                home
            ),
            r"used by another process: '~\\AppData\\x'"
        );
        // Any case.
        assert_eq!(scrub_with(r"c:\users\sam\x", home), r"~\x");
        // Windows' short form of a long name, and someone else's folder.
        assert_eq!(
            scrub_with(r"C:\Users\SAMWIS~1\AppData and /Users/other/x", home),
            r"C:\Users\(user)\AppData and /Users/(user)/x"
        );
        // Names with spaces and apostrophes, whole.
        assert_eq!(
            scrub_with(r"open 'C:\Users\Jane Doe\AppData\x'", home),
            r"open 'C:\Users\(user)\AppData\x'"
        );
        assert_eq!(
            scrub_with(r"C:\Users\Sean O'Connor\x", home),
            r"C:\Users\(user)\x"
        );
        // Not a folder name.
        assert_eq!(scrub_with("3 users online", home), "3 users online");
        // Only the whole home folder, not the start of a longer name.
        assert_eq!(
            scrub_with("/Users/samantha/x", Some("/Users/sam")),
            "/Users/(user)/x"
        );
    }

    #[test]
    fn hides_a_windows_home_folder_with_either_slash() {
        let got = scrub_with(
            r"C:\Users\sam\AppData\x and C:/Users/sam/Downloads",
            Some(r"C:\Users\sam"),
        );
        assert_eq!(got, r"~\AppData\x and ~/Downloads");
    }

    #[test]
    fn leaves_out_the_home_folder_links_and_video_ids() {
        let msg = "yt-dlp couldn't read that link: [youtube] dQw4w9WgXcQ: Video unavailable\n  \
                   Try: /Users/sam/venv/bin/python3 -m pip install -U \"yt-dlp[default]\"\n\
                   Unsupported URL: https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=5 (ok)";
        let got = scrub_with(msg, Some("/Users/sam"));
        assert_eq!(
            got,
            "yt-dlp couldn't read that link: [youtube] (video): Video unavailable\n  \
             Try: ~/venv/bin/python3 -m pip install -U \"yt-dlp[default]\"\n\
             Unsupported URL: (link) (ok)"
        );
        assert!(!got.contains("sam") && !got.contains("dQw4w9WgXcQ"));
    }

    #[test]
    fn keeps_ordinary_words() {
        assert_eq!(
            scrub_with("httpd and [youtube] search: no", Some("/Users/sam")),
            "httpd and [youtube] search: no"
        );
    }

    #[test]
    fn says_how_long_ago() {
        assert_eq!(ago(30), "just now");
        assert_eq!(ago(10 * 60), "10 minutes ago");
        assert_eq!(ago(3 * 3_600), "3 hours ago");
        assert_eq!(ago(3 * 86_400), "3 days ago");
    }

    /// A video's id, a playlist's or an account's name, on any site, says as
    /// much as a YouTube video's id does: real error lines from each.
    #[test]
    fn leaves_out_every_sites_ids() {
        for (said, left) in [
            (
                "yt-dlp couldn't read that link: [facebook] 1234567890123456: This video is private",
                "yt-dlp couldn't read that link: [facebook] (id): This video is private",
            ),
            (
                "[TikTok] 7106594312292453675: Video not available, status code 10204",
                "[TikTok] (id): Video not available, status code 10204",
            ),
            (
                "[instagram] C1a2B3c4D5e: Requested content is not available",
                "[instagram] (id): Requested content is not available",
            ),
            (
                "[facebook] 1234567890123456: This video is only available for registered users",
                "[facebook] (id): This video is only available for registered users",
            ),
            (
                "[twitter] 1234567890123456789: Requested tweet is unavailable",
                "[twitter] (id): Requested tweet is unavailable",
            ),
            (
                "[Reddit] 1abcde: No media found",
                "[Reddit] (id): No media found",
            ),
            (
                "[BiliBili] BV1xx411c7mD: Video geo-restricted by the owner",
                "[BiliBili] (id): Video geo-restricted by the owner",
            ),
            (
                "[facebook:reel] 1234567890123456: This reel is only available to friends",
                "[facebook:reel] (id): This reel is only available to friends",
            ),
            (
                "[tiktok:user] @someone.else_99: This account is private",
                "[tiktok:user] (id): This account is private",
            ),
            (
                "[generic] video_of_my_kids: Unable to download webpage",
                "[generic] (id): Unable to download webpage",
            ),
            (
                "[instagram:user] someone page 2: Downloading JSON",
                "[instagram:user] (id) page 2: Downloading JSON",
            ),
        ] {
            assert_eq!(scrub_with(said, None), left, "{said}");
        }
        // What yt-dlp says for itself stays, and so does what isn't a tag.
        for kept in [
            "[instagram] Downloading webpage",
            "[generic] Unable to download webpage: HTTP Error 404: Not Found",
            "<urlopen error [Errno 8] nodename nor servname provided>",
            "[WinError 32] The process cannot access the file",
            "[] nothing",
        ] {
            assert_eq!(scrub_with(kept, None), kept);
        }
    }

    /// The independent review: a link written in capitals was kept.
    #[test]
    fn leaves_out_links_whatever_their_case() {
        assert_eq!(
            scrub_with(
                "no video at HTTPS://Example.com/my-kids/video.mp4: or Https://example.org/x",
                None
            ),
            "no video at (link) or (link)"
        );
        assert_eq!(scrub_with("HTTPD and httpx", None), "HTTPD and httpx");
    }

    /// Links to the sites Transclip names are left out however they're
    /// written; words that only look like an address aren't.
    #[test]
    fn leaves_out_links_written_without_https() {
        assert_eq!(
            scrub_with(
                "couldn't read tiktok.com/@someone/video/7106594312292453675, nor (vm.tiktok.com/ZMabc/) or 'x.com/someone/status/1'",
                None
            ),
            "couldn't read (link), nor ((link)) or '(link)'"
        );
        // Nor those to a site Transclip refuses.
        assert_eq!(
            scrub_with("from vimeo.com/76979871 and twitch.tv/videos/1", None),
            "from (link) and (link)"
        );
        for kept in [
            "x.com and tiktok.com are sites",
            "version 2.3/4 of example.com/page",
            "a/b/c",
        ] {
            assert_eq!(scrub_with(kept, None), kept);
        }
    }
}
