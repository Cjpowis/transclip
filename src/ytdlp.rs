//! Everything that talks to yt-dlp.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;

use crate::links;
use crate::platform::{self, Platform, Site};
use crate::show::{Show, Stage};

#[derive(Deserialize, Debug)]
pub struct VideoInfo {
    /// The extractor's id for the video: text, but other sites may give a
    /// number.
    pub id: Option<serde_json::Value>,
    /// The key of the part of yt-dlp that read it: "Youtube", "TikTok",
    /// "Generic" for a file or a page it only looked through.
    pub extractor_key: Option<String>,
    pub title: Option<String>,
    pub channel: Option<String>,
    /// Text from YouTube, but other sites may give anything.
    pub channel_id: Option<serde_json::Value>,
    pub uploader: Option<String>,
    /// A podcast episode's show.
    pub series: Option<String>,
    pub duration: Option<f64>,
    pub language: Option<String>,
    pub webpage_url: Option<String>,
    /// Captions uploaded with the video, made by a person or not.
    pub subtitles: Option<HashMap<String, serde_json::Value>>,
    /// The site's automatic transcripts. YouTube lists the video's own
    /// language as e.g. "en-orig"; its other languages are machine
    /// translations.
    pub automatic_captions: Option<HashMap<String, serde_json::Value>>,
    #[serde(rename = "_type")]
    pub kind: Option<String>,
    /// "is_live" and "is_upcoming" are streams with nothing to transcribe yet.
    pub live_status: Option<String>,
    pub chapters: Option<Vec<ChapterInfo>>,
}

impl VideoInfo {
    /// The extractor's id for the video, as text.
    pub fn id(&self) -> Option<String> {
        match self.id.as_ref()? {
            serde_json::Value::String(id) => Some(id.clone()),
            serde_json::Value::Number(id) => Some(id.to_string()),
            _ => None,
        }
    }
}

#[derive(Deserialize, Debug)]
pub struct ChapterInfo {
    pub start_time: Option<f64>,
    pub title: Option<String>,
}

/// What a link points at, where that can be told from the link alone
/// (asking YouTube about a playlist takes several seconds).
#[derive(Debug, PartialEq)]
pub enum Link {
    /// A YouTube Mix: an endless playlist that starts from one video. The
    /// Mix's ID is "RD" and that video's ID, which this holds.
    Mix(String),
    /// A playlist with no one video to pick.
    Playlist,
    /// Anything else, a video or not, for yt-dlp to look up.
    Other,
}

pub fn read_link(link: &str) -> Link {
    let link = link.split('#').next().unwrap_or("");
    let (place, query) = link.split_once('?').unwrap_or((link, ""));
    let place = place.trim_end_matches('/');
    let on_youtube = place.contains("youtube.com/") || place.contains("youtube-nocookie.com/");
    // A link with a video in it (watch?v=…&list=…) is that video; yt-dlp is
    // told to ignore the list.
    if !on_youtube || !place.ends_with("/playlist") {
        return Link::Other;
    }
    let list = query
        .split('&')
        .find_map(|pair| pair.strip_prefix("list="))
        .unwrap_or("");
    let video = list
        .strip_prefix("RDAMVM")
        .or_else(|| list.strip_prefix("RD"))
        .filter(|id| {
            id.len() == 11
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        });
    match video {
        Some(id) => Link::Mix(id.to_string()),
        None => Link::Playlist,
    }
}

fn yt_dlp() -> Result<Command> {
    let mut c = crate::program::command("yt-dlp").map_err(not_found)?;
    c.args(["--no-playlist", "--no-warnings", "--color", "never"]);
    Ok(c)
}

fn not_found(e: std::io::Error) -> anyhow::Error {
    if e.kind() == std::io::ErrorKind::NotFound {
        anyhow!("yt-dlp isn't on your PATH")
    } else {
        e.into()
    }
}

/// A yt-dlp failure. Sites change often and yt-dlp's fixes follow within
/// days, so if the installed yt-dlp is more than a week old, say so and give
/// the command that updates it the way it was installed.
fn failed(msg: impl std::fmt::Display, stderr: &str) -> anyhow::Error {
    match update_hint(stderr) {
        Some(hint) => anyhow!("{msg}\n  {hint}"),
        None => anyhow!("{msg}"),
    }
}

fn update_hint(stderr: &str) -> Option<String> {
    if not_a_yt_dlp_problem(stderr) {
        return None;
    }
    let real = installed_path();
    let (age, when) = if real.contains("/Cellar/yt-dlp/HEAD-") {
        // A Homebrew HEAD build reports the last release's date, not when it
        // was built, so go by when it was installed.
        let built = std::fs::metadata(&real).ok()?.modified().ok()?;
        let age = SystemTime::now().duration_since(built).ok()?.as_secs() as i64 / 86_400;
        (age, format!("was built {age} days ago"))
    } else {
        let out = crate::program::command("yt-dlp")
            .ok()?
            .arg("--version")
            .output()
            .ok()?;
        let version = crate::text::strip_controls(String::from_utf8_lossy(&out.stdout).trim());
        let (y, m, d) = release_date(&version)?;
        let today = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs() as i64 / 86_400;
        let age = today - days_from_civil(y, m, d);
        (age, format!("is from {d} {} {y}", MONTHS[(m - 1) as usize]))
    };
    if age < 7 {
        return None;
    }
    // The site, if the error says which.
    let site = errors(stderr)
        .find_map(|line| tagged(line).and_then(|(tag, _)| Platform::from_extractor(tag)))
        .map_or_else(
            || "sites change".to_string(),
            |p| format!("{} changes", p.name()),
        );
    Some(format!(
        "Your yt-dlp {when}, and {site} often. Try updating it: {}",
        update_command_for(&real, interpreter(&real).as_deref())
    ))
}

/// Errors about the video itself, or about the connection, which a newer
/// yt-dlp wouldn't fix.
fn not_a_yt_dlp_problem(stderr: &str) -> bool {
    const SIGNS: [&str; 31] = [
        "http error 429",
        "too many requests",
        "private video",
        "video unavailable",
        "this video is unavailable",
        "has been removed",
        "members-only",
        "join this channel",
        "sign in to confirm your age",
        "not available in your country",
        "blocked it in your country",
        "copyright",
        "premieres in",
        "unsupported url",
        "is not a valid url",
        "failed to resolve",
        "getaddrinfo failed",
        "nodename nor servname",
        "name or service not known",
        "network is unreachable",
        "timed out",
        // Other sites' reasons.
        "registered users",
        "login required",
        "log in",
        "logged in",
        "requires authentication",
        "geo restriction",
        "geo-restricted",
        "not available from your location",
        "password",
        "is private",
    ];
    let s = stderr.to_lowercase();
    SIGNS.iter().any(|sign| s.contains(sign))
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// yt-dlp versions are release dates: 2026.11.16, or 2026.11.16.232655.dev0
/// for a nightly.
fn release_date(version: &str) -> Option<(i64, i64, i64)> {
    let mut parts = version.split('.');
    let y = parts.next()?.parse().ok()?;
    let m: i64 = parts.next()?.parse().ok()?;
    let d: i64 = parts.next()?.parse().ok()?;
    ((1..=12).contains(&m) && (1..=31).contains(&d)).then_some((y, m, d))
}

/// Days since 1970-01-01 for a calendar date (Howard Hinnant's algorithm).
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The installed yt-dlp's version (None if it isn't found) and the command
/// that updates it, for `--report`.
pub fn installed() -> (Option<String>, String) {
    let real = installed_path();
    let version = crate::program::command("yt-dlp")
        .ok()
        .and_then(|mut c| c.arg("--version").output().ok())
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|v| !v.is_empty());
    (
        version,
        update_command_for(&real, interpreter(&real).as_deref()),
    )
}

/// Where the yt-dlp on the PATH really lives, with symlinks resolved.
fn installed_path() -> String {
    // On Windows, the one program::command would run (absolute PATH entries
    // only), so the advice is for the yt-dlp actually used.
    #[cfg(windows)]
    let found = crate::program::locate("yt-dlp");
    #[cfg(not(windows))]
    let found = std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|p| p.join("yt-dlp"))
            .find(|p| p.is_file())
    });
    found
        .and_then(|p| std::fs::canonicalize(p).ok())
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The Python a pip-installed yt-dlp script runs with, from its first line.
/// None for the standalone build (which uses /usr/bin/env) or a binary.
fn interpreter(path: &str) -> Option<String> {
    use std::io::Read;
    let mut head = [0u8; 256];
    let n = std::fs::File::open(path).ok()?.read(&mut head).ok()?;
    let first = String::from_utf8_lossy(&head[..n]);
    let program = first
        .strip_prefix("#!")?
        .lines()
        .next()?
        .split_whitespace()
        .next()?;
    (program.starts_with('/') && program.contains("python") && !program.ends_with("/env"))
        .then(|| program.to_string())
}

fn update_command_for(real_path: &str, python: Option<&str>) -> String {
    // Windows paths use backslashes, and their folder names' case varies.
    let path = real_path.replace('\\', "/");
    let lower = path.to_lowercase();
    if path.contains("/Cellar/yt-dlp/HEAD-") {
        "brew upgrade --fetch-HEAD yt-dlp".into()
    } else if path.contains("/Cellar/yt-dlp/") {
        "brew upgrade yt-dlp".into()
    } else if lower.contains("/microsoft/winget/") {
        "winget upgrade yt-dlp.yt-dlp".into()
    } else if lower.contains("/scoop/") {
        "scoop update yt-dlp".into()
    } else if lower.contains("/uv/tools/") {
        "uv tool upgrade yt-dlp".into()
    } else if lower.contains("/pipx/") {
        "pipx upgrade yt-dlp".into()
    } else if lower.contains("/transclip/tools/yt-dlp.exe") {
        // The copy Transclip's Windows installer put in its tools folder,
        // which isn't on PATH, so it's named in full. It updates itself.
        let shown = real_path.strip_prefix(r"\\?\").unwrap_or(real_path);
        crate::program::as_typed(shown, "-U")
    } else if lower.ends_with("/scripts/yt-dlp.exe") {
        // pip on Windows puts a small yt-dlp.exe in Python's Scripts folder.
        // Update with that Python, not whichever "python" comes first on PATH.
        match windows_pip_python(real_path) {
            Some(py) => crate::program::as_typed(&py, "-m pip install -U \"yt-dlp[default]\""),
            None => "python -m pip install -U \"yt-dlp[default]\"".into(),
        }
    } else if let Some(python) = python {
        format!("{python} -m pip install -U \"yt-dlp[default]\"")
    } else {
        "yt-dlp -U".into()
    }
}

/// The Python a Windows pip launcher (Scripts\yt-dlp.exe) belongs to: in a
/// virtual environment, Scripts\python.exe beside it; otherwise python.exe in
/// the folder above Scripts.
fn windows_pip_python(launcher: &str) -> Option<String> {
    let launcher = launcher.strip_prefix(r"\\?\").unwrap_or(launcher);
    let scripts = std::path::Path::new(launcher).parent()?;
    [
        scripts.join("python.exe"),
        scripts.parent()?.join("python.exe"),
    ]
    .into_iter()
    .find(|p| p.is_file())
    .map(|p| p.to_string_lossy().into_owned())
}

/// yt-dlp has finished. If that's because the run is being stopped, it goes
/// no further (see `cleanup::after_helper`). yt-dlp catches Ctrl-C itself,
/// says so, and ends as if it had failed.
fn stopped_or_on(status: std::process::ExitStatus, stderr: &[u8]) {
    let interrupted =
        !status.success() && String::from_utf8_lossy(stderr).contains("Interrupted by user");
    crate::cleanup::after_helper(status, interrupted);
}

/// The last couple of meaningful lines of yt-dlp's error output, without
/// control codes: it can repeat what a web server said. Nor with yt-dlp's
/// advice on signing in, which Transclip doesn't do.
fn last_lines(b: &[u8]) -> String {
    let s = crate::text::strip_controls(&String::from_utf8_lossy(b));
    let lines: Vec<&str> = s
        .lines()
        .map(|l| without_sign_in_advice(l.trim()))
        .filter(|l| !l.is_empty())
        .collect();
    let tail = &lines[lines.len().saturating_sub(2)..];
    tail.join(" / ").replace("ERROR: ", "")
}

/// A line of yt-dlp's without its advice on signing in ("Use
/// --cookies-from-browser or --cookies for the authentication. See …"),
/// which would have Transclip's users hand it their browser's cookies.
fn without_sign_in_advice(line: &str) -> &str {
    let lower = line.to_ascii_lowercase();
    let advice = ["use --cookies", "use --username", "--cookies-from-browser"]
        .iter()
        .filter_map(|sign| lower.find(sign))
        .min();
    match advice {
        Some(at) => line[..at].trim_end(),
        None => line,
    }
}

/// yt-dlp worked but saved no file of captions that can be read, as when it
/// fell back to another format: asking again gets the same answer.
pub fn nothing_saved(e: &anyhow::Error) -> bool {
    let e = format!("{e:#}");
    e.starts_with("no json3") || e.starts_with("no usable")
}

/// The site refused the request for coming too often (HTTP 429).
pub fn too_many_requests(e: &anyhow::Error) -> bool {
    let s = format!("{e:#}").to_lowercase();
    s.contains("http error 429") || s.contains("too many requests")
}

/// Where a download starts. `Lookup` is the answer `probe` got, saved to a
/// file: yt-dlp downloads straight away instead of asking YouTube about the
/// whole video again. `Link` makes a fresh lookup. `Stream` is a file with the
/// address of an episode's stream (see `EpisodeSound`): in a file, as any
/// program can see what another was started with.
#[derive(Clone, Copy)]
pub enum Origin<'a> {
    Link(&'a str),
    Lookup(&'a Path),
    Stream(&'a Path),
}

impl Origin<'_> {
    fn add_to(self, cmd: &mut Command) {
        match self {
            Origin::Link(url) => cmd.args(["--", url]),
            Origin::Lookup(json) => cmd.arg("--load-info-json").arg(json),
            // Left to itself, yt-dlp skips a piece that can't be had, and
            // the words in it would be missing without a sign.
            // The others are so that yt-dlp always counts the pieces (see
            // `all_came`), whatever its owner's own settings say.
            Origin::Stream(address) => cmd
                .args(["--progress", "--progress-delta", "0"])
                .args(["--downloader", "m3u8:native"])
                .args(["--abort-on-unavailable-fragments", "--batch-file"])
                .arg(address),
        };
    }
}

/// Where Apple Podcasts says an episode's sound is.
#[derive(Debug, PartialEq)]
pub enum EpisodeSound {
    /// A file, which yt-dlp can download from its saved lookup.
    File,
    /// A stream, at this address, as an episode with video has. What's there
    /// is a list of its versions (one is only sound), which yt-dlp has to be
    /// given to read: from its lookup it takes the list for the sound.
    Stream(String),
    /// A stream from Apple itself, which is how it serves what's only for a
    /// show's subscribers. yt-dlp would download it all the same.
    ForSubscribers,
}

/// Where an episode's sound is, by yt-dlp's `answer` when it was looked up.
/// Read apart from `VideoInfo`, so that nothing here can stop another site's
/// answer being read.
pub fn episode_sound(answer: &[u8]) -> EpisodeSound {
    let said: serde_json::Value = serde_json::from_slice(answer).unwrap_or_default();
    let formats = said["formats"].as_array().map_or(&[][..], Vec::as_slice);
    // Where the list was, from a yt-dlp that has read it itself, comes first.
    let streams: Vec<&str> = std::iter::once(&said)
        .chain(formats)
        .map(|of| &of["manifest_url"])
        .chain([&said["url"]])
        .chain(formats.iter().map(|of| &of["url"]))
        .filter_map(serde_json::Value::as_str)
        .filter(|address| is_stream(address))
        .collect();
    let from_apple =
        |address: &&str| platform::host_of(address).is_some_and(|host| platform::is_apples(&host));
    match streams.first() {
        None => EpisodeSound::File,
        Some(_) if streams.iter().any(from_apple) => EpisodeSound::ForSubscribers,
        Some(address) => EpisodeSound::Stream(address.to_string()),
    }
}

/// When an episode came out, in seconds since 1970, and the address of its
/// sound, by yt-dlp's `answer` when it was looked up. Read apart from
/// `VideoInfo`, as `episode_sound` is.
pub fn released_and_address(answer: &[u8]) -> (Option<i64>, Option<String>) {
    let said: serde_json::Value = serde_json::from_slice(answer).unwrap_or_default();
    let released = said["timestamp"].as_f64().map(|at| at as i64);
    (released, said["url"].as_str().map(str::to_string))
}

/// Whether an address is a stream's: one web address and nothing more, that
/// ends ".m3u8".
fn is_stream(address: &str) -> bool {
    let place = address.split(['?', '#']).next().unwrap_or("");
    platform::host_of(address).is_some()
        && !address.contains(|c: char| c.is_whitespace() || c.is_control())
        && place.to_ascii_lowercase().ends_with(".m3u8")
}

/// YouTube's reasons for not playing a video to us, as yt-dlp passes them on
/// (in lower case), and the plain answer to each. The first that fits is used.
const ANSWERS: &[(&str, &str)] = &[
    ("private video", "That video is private."),
    ("video is private", "That video is private."),
    (
        "members-only",
        "That video is only for the channel's members.",
    ),
    (
        "this channel's members",
        "That video is only for the channel's members.",
    ),
    (
        "join this channel",
        "That video is only for the channel's members.",
    ),
    (
        "confirm your age",
        "YouTube only shows that video to signed-in adults.",
    ),
    (
        "age-restricted",
        "YouTube only shows that video to signed-in adults.",
    ),
    ("has been removed", "That video has been removed."),
    ("no longer available", "That video has been removed."),
    ("premieres in", "That premiere hasn't started yet."),
    (
        "live event will begin in",
        "This is a scheduled livestream that hasn't started yet.",
    ),
    (
        "copyright grounds",
        "That video is blocked for copyright reasons.",
    ),
    (
        "music premium",
        "That video requires YouTube Music Premium.",
    ),
];

/// What YouTube says when it gives no reason, and the plain answer to that, the
/// first that's there. Only when there's nothing more to it: it puts these in
/// front of a reason too ("in the United Kingdom", "on this app"), and that may
/// be one not known here.
const NO_REASON: &[(&str, &str)] = &[
    (
        "video unavailable",
        "That video is unavailable. Please check the link.",
    ),
    (
        "this video is unavailable",
        "That video is unavailable. Please check the link.",
    ),
    (
        "this video is not available",
        "This video isn't available to Transclip. It may have been removed, restricted, or require signing in to YouTube.",
    ),
];

/// YouTube refusing us, not the video: asked too often, taken for a program,
/// or not playing it to the kind of player yt-dlp asked as. It says "Video
/// unavailable" then too, but the link is fine.
const REFUSING_US: [&str; 8] = [
    "content isn't available",
    "try again later",
    "rate-limited",
    "captcha",
    "not a bot",
    "playback on other websites",
    "on this app",
    "on this device",
];

/// The plain answer when yt-dlp can't read a link at all: it isn't to a
/// site yt-dlp knows, and there's no video on the page.
pub const UNSUPPORTED: &str = "Transclip can't find a video at that link.";

/// What other sites say about a video they won't play to us (in lower case),
/// and the plain answer to each, the first that fits. `{site}` is the site's
/// name, or "That site".
const SITE_ANSWERS: &[(&[&str], &str)] = &[
    (
        &[
            "not available from your location",
            "geo restriction",
            "geo-restricted",
            "not available in your country",
            "not available in your region",
        ],
        "That video isn't available in your country.",
    ),
    (&["private"], "That video is private."),
    (&["password"], "That video needs a password."),
    (
        &["subscribers", "subscription"],
        "That video is only for the channel's subscribers.",
    ),
    // Before signing in in general: it's said with it ("age-restricted and
    // requires authentication").
    (
        &["age-restricted", "age restricted"],
        "{site} only shows that video to signed-in adults, and Transclip doesn't sign in.",
    ),
    (
        &[
            "registered users",
            "login required",
            "log in",
            "logged in",
            "logged-in",
            "sign in",
            "signed in",
            "authentication",
            "--cookies",
        ],
        "{site} only shows that video to people who are signed in, and Transclip doesn't sign in.",
    ),
    (
        &[
            "no video could be found",
            "no video was found",
            "no media found",
            "does not contain any video",
        ],
        "There's no video at that link.",
    ),
    (
        &[
            "has been removed",
            "been deleted",
            "no longer available",
            "does not exist",
            "doesn't exist",
            "not found",
            "404",
            "unavailable",
            "not available",
        ],
        "That video has been removed, or isn't there.",
    ),
];

/// What yt-dlp says (in lower case) when Facebook shows someone who isn't
/// signed in no video at a link: it's the same for one that was deleted, one
/// made private, and one only signed-in people may see. It ends by asking
/// for a bug report, which would otherwise make it look like yt-dlp going
/// wrong (see `NOT_THE_VIDEO`).
const FACEBOOK_SHOWED_NONE: &str = "no video found. check if this post is accessible";

/// The plain answer to that.
const FACEBOOK_NO_VIDEO: &str = "Facebook didn't show a video at that link. It may have been deleted or made private, or need signing in, which Transclip doesn't do.";

/// The plain answer when yt-dlp finds the episode but no sound for it. (Its
/// "No video formats found!" asks for a bug report too.)
pub const EPISODE_WITHOUT_SOUND: &str =
    "Apple Podcasts didn't give the sound of that episode. It may be for subscribers only.";

/// Not about the video: the site refusing us for now (asked too often, say),
/// or yt-dlp not making sense of it. What's said might also fit one of the
/// answers above.
const NOT_THE_VIDEO: [&str; 10] = [
    "429",
    // The site itself in trouble: "HTTP Error 503: Service Unavailable".
    "http error 5",
    "too many requests",
    "try again later",
    "captcha",
    "not a bot",
    "requested format",
    "formats found",
    "unable to extract",
    "please report",
];

/// The lines of yt-dlp's error output that are errors.
fn errors(stderr: &str) -> impl Iterator<Item = &str> {
    stderr
        .lines()
        .map(str::trim_start)
        .filter(|l| l.starts_with("ERROR: "))
}

/// An error about a video from one of yt-dlp's extractors, in parts: its name
/// ("instagram", "facebook:reel"), and what it says after the video's id, if it
/// gives one: "ERROR: [instagram] C1a2B3c4D5e: Requested content is not
/// available".
fn tagged(line: &str) -> Option<(&str, &str)> {
    let rest = line.strip_prefix("ERROR: [")?;
    let (tag, said) = rest.split_once("] ")?;
    if tag.is_empty() || tag.contains(char::is_whitespace) {
        return None;
    }
    let reason = said.split_once(": ").map_or(said, |(_, reason)| reason);
    Some((tag, reason))
}

/// The plain answer to what yt-dlp says about a video a site won't play to
/// us, or a link it can't read. None if it's something going wrong.
fn plain_answer(stderr: &str) -> Option<String> {
    let stderr = crate::text::strip_controls(stderr);
    if errors(&stderr).any(|l| l.to_ascii_lowercase().contains("unsupported url: ")) {
        return Some(UNSUPPORTED.to_string());
    }
    // A site Transclip doesn't get videos from, that another link led to.
    if let Some(answer) = errors(&stderr)
        .find_map(|line| tagged(line).and_then(|(tag, _)| platform::refused_extractor(tag)))
    {
        return Some(answer.to_string());
    }
    // Only a site's own reason about a video, not a link repeated back.
    if let Some(said) = errors(&stderr).find(|l| l.starts_with("ERROR: [youtube] ")) {
        return youtube_answer(&said.replace('’', "'"));
    }
    errors(&stderr).find_map(|line| {
        let (tag, reason) = tagged(line)?;
        site_answer(tag, reason)
    })
}

/// A plain answer to what yt-dlp said (`stderr`). Facebook showing no video,
/// or Apple Podcasts no sound, is also what a yt-dlp too old for the site's
/// pages gets, so with those goes the advice to update one more than a week
/// old.
fn answered(answer: String, stderr: &str) -> anyhow::Error {
    // Only then: finding out how old yt-dlp is means running it again.
    let hint = [FACEBOOK_NO_VIDEO, EPISODE_WITHOUT_SOUND]
        .contains(&answer.as_str())
        .then(|| update_hint(stderr))
        .flatten();
    match hint {
        Some(hint) => crate::plain(format!("{answer}\n  {hint}")),
        None => crate::plain(answer),
    }
}

/// The plain answer to what another site says about a video, by the
/// extractor that read it. Not for a page yt-dlp only looked through (the
/// generic extractor), whose words may be anything, nor for YouTube, whose
/// own are known (`youtube_answer`).
fn site_answer(tag: &str, reason: &str) -> Option<String> {
    let platform = Platform::from_extractor(tag);
    if tag.eq_ignore_ascii_case("generic") || platform == Some(Platform::YouTube) {
        return None;
    }
    let lower = reason.to_ascii_lowercase().replace('’', "'");
    if platform == Some(Platform::Facebook) && lower.starts_with(FACEBOOK_SHOWED_NONE) {
        return Some(FACEBOOK_NO_VIDEO.to_string());
    }
    let podcast = platform == Some(Platform::ApplePodcasts);
    if podcast && lower.starts_with("no video formats found") {
        return Some(EPISODE_WITHOUT_SOUND.to_string());
    }
    if NOT_THE_VIDEO.iter().any(|sign| lower.contains(sign)) {
        return None;
    }
    let (_, answer) = SITE_ANSWERS
        .iter()
        .find(|(signs, _)| signs.iter().any(|sign| lower.contains(sign)))?;
    let answer = match podcast {
        true => answer.replace("video", "episode"),
        false => answer.to_string(),
    };
    let site = platform.map_or("That site", Platform::name);
    Some(answer.replace("{site}", site))
}

/// The plain answer to what yt-dlp says about a video YouTube won't play to
/// us (its line of error output, the first with "[youtube]"). None if it's
/// something going wrong.
fn youtube_answer(said: &str) -> Option<String> {
    let lower = said.to_ascii_lowercase();
    if REFUSING_US.iter().any(|sign| lower.contains(sign)) {
        return None;
    }
    if let Some(place) = not_shown_in(said, &lower) {
        return Some(format!("That video isn't available in {place}."));
    }
    if let Some((_, answer)) = ANSWERS.iter().find(|(sign, _)| lower.contains(sign)) {
        return Some(answer.to_string());
    }
    // "ERROR: [youtube] the video's id: the reason"
    let reason = lower.trim().splitn(3, ": ").nth(2)?;
    let sentences = || reason.split('.').map(str::trim).filter(|s| !s.is_empty());
    if sentences().any(|s| NO_REASON.iter().all(|(words, _)| *words != s)) {
        return None;
    }
    NO_REASON
        .iter()
        .find(|(words, _)| sentences().any(|s| s == *words))
        .map(|(_, answer)| answer.to_string())
}

/// The country a video isn't available in, when that's the reason: as yt-dlp
/// names it, which is nearly always "your country".
fn not_shown_in<'a>(said: &'a str, lower: &str) -> Option<&'a str> {
    let at = [
        "not made this video available in ",
        "not available in ",
        "blocked it in ",
    ]
    .iter()
    .find_map(|sign| lower.find(sign).map(|at| at + sign.len()))?;
    let place = said[at..].split(['.', ',', ';']).next()?;
    let place = place.split(" on copyright").next()?.trim();
    match place.trim_start_matches("the ") {
        "your country" => Some("your country"),
        "United Kingdom" => Some("the UK"),
        "United States" => Some("the US"),
        other => other
            .starts_with(|c: char| c.is_ascii_uppercase())
            .then_some(place),
    }
}

/// Look the video up once. Returns what we need from the answer, and the
/// answer itself so the downloads can reuse it (see `Origin::Lookup`).
pub fn probe(url: &str) -> Result<(VideoInfo, Vec<u8>)> {
    let out = yt_dlp()?
        // --flat-playlist: for a playlist or channel link, just list it
        // (so it can be refused quickly) instead of looking up every video.
        .args(["-J", "--skip-download", "--flat-playlist", "--", url])
        .output()
        .map_err(not_found)?;
    stopped_or_on(out.status, &out.stderr);
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        if let Some(answer) = plain_answer(&stderr) {
            return Err(answered(answer, &stderr));
        }
        let mut said = last_lines(&out.stderr);
        let host = platform::host_of(url).unwrap_or_default();
        if Platform::from_host(&host) == Some(Platform::ApplePodcasts) {
            said = without_the_address(&said);
        }
        return Err(failed(
            format!("yt-dlp couldn't read that link: {said}"),
            &stderr,
        ));
    }
    let info = serde_json::from_slice(&out.stdout).context("yt-dlp gave unexpected output")?;
    Ok((info, out.stdout))
}

/// Tracks that aren't captions: a chat replayed beside the video (YouTube's
/// "live_chat") and comments drawn over it ("danmaku").
const NOT_CAPTIONS: [&str; 2] = ["live_chat", "danmaku"];

/// Pick an uploaded caption track: the wanted language first (exact, then
/// regional variants like en-GB), then the video's own language, or English
/// when that isn't known.
pub fn pick_caption_lang(info: &VideoInfo, want: &str) -> Option<String> {
    pick_track(info.subtitles.as_ref()?, info.language.as_deref(), want)
}

/// The same, among any `tracks`, for a video in `video_lang`.
fn pick_track(
    tracks: &HashMap<String, serde_json::Value>,
    video_lang: Option<&str>,
    want: &str,
) -> Option<String> {
    let keys: Vec<&String> = tracks
        .keys()
        .filter(|k| !NOT_CAPTIONS.contains(&k.as_str()))
        .collect();
    // Exactly, or else the first in the same language: "en-GB", "en_US" or
    // "eng-US" for "en", and YouTube's own codes, like "iw" for Hebrew ("he").
    let find = |lang: &str| -> Option<String> {
        if let Some(k) = keys.iter().find(|k| k.as_str() == lang) {
            return Some((*k).clone());
        }
        let base = base_lang(lang);
        let mut variants: Vec<&String> = keys
            .iter()
            .copied()
            .filter(|k| base_lang(k) == base)
            .collect();
        variants.sort();
        variants.first().map(|k| (*k).clone())
    };
    let wanted = base_lang(want);
    find(want).or_else(|| match video_lang {
        Some(lang) => {
            let base = base_lang(lang);
            if base == wanted { None } else { find(&base) }
        }
        // With no language to go on, English captions uploaded
        // with the video come before this Mac's model, which only does
        // English anyway.
        None if wanted != "en" => find("en"),
        None => None,
    })
}

/// The files of captions asked for. YouTube's are json3, which says how its
/// automatic transcripts roll up a line at a time; other sites' are WebVTT
/// or SRT, whichever the site has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Captions {
    Json3,
    Text,
}

impl Captions {
    pub fn for_site(site: &Site) -> Captions {
        if site.is_youtube() {
            Captions::Json3
        } else {
            Captions::Text
        }
    }

    /// As yt-dlp is asked for them.
    fn asked(self) -> &'static str {
        match self {
            Captions::Json3 => "json3",
            Captions::Text => "vtt/srt/best",
        }
    }

    /// Whether a file of this name can be read.
    fn readable(self, name: &str) -> bool {
        match self {
            Captions::Json3 => name.ends_with(".json3"),
            Captions::Text => name.ends_with(".vtt") || name.ends_with(".srt"),
        }
    }

    /// What's said when none that can be read was saved.
    fn none_saved(self, what: &str) -> anyhow::Error {
        match self {
            Captions::Json3 => anyhow!("no json3 {what} saved"),
            Captions::Text => anyhow!("no usable {what} saved"),
        }
    }
}

pub fn download_captions(from: Origin, lang: &str, dir: &Path, kind: Captions) -> Result<PathBuf> {
    let mut cmd = yt_dlp()?;
    cmd.args(["--skip-download", "--write-subs", "--sub-langs", lang])
        .args(["--sub-format", kind.asked(), "-o"])
        .arg(dir.join("captions.%(ext)s"));
    from.add_to(&mut cmd);
    let out = cmd.output().map_err(not_found)?;
    stopped_or_on(out.status, &out.stderr);
    if !out.status.success() {
        bail!("{}", last_lines(&out.stderr));
    }
    find_file(dir, "captions.", |n| kind.readable(n))
        .ok_or_else(|| kind.none_saved("captions were"))
}

/// Pick YouTube's automatic transcript in the language the video is spoken
/// in, not a machine translation of it.
///
/// YouTube marks that transcript "-orig" (e.g. "en-orig"). A video it has
/// dubbed with AI voices has an "-orig" transcript for every dubbed voice
/// too, so the right one is in the video's own language, which yt-dlp reads
/// from the original audio track. If yt-dlp doesn't know that language, a
/// lone "-orig" is taken, and of several only one in the wanted language is
/// trusted. Falls back to the wanted language when nothing is marked
/// "-orig".
///
/// Other sites mark nothing so: theirs is picked as captions are. But
/// Facebook makes its automatic transcript from what's said, so a lone one
/// is in the video's own language, as an "-orig" is, though Facebook
/// doesn't say which that is: taken rather than this Mac's model, which only
/// knows English. (yt-dlp files every track of a past live broadcast as
/// automatic, and doesn't say it was one, so there a lone track could be
/// one the uploader added in another language: rare, and its language is
/// shown with the transcript.)
pub fn pick_auto_caption_lang(info: &VideoInfo, want: &str, site: &Site) -> Option<String> {
    let auto = info.automatic_captions.as_ref()?;
    if !site.is_youtube() {
        let picked = pick_track(auto, info.language.as_deref(), want);
        let mut tracks = auto.keys().filter(|k| !NOT_CAPTIONS.contains(&k.as_str()));
        let lone = match (tracks.next(), tracks.next()) {
            (Some(only), None) => Some(only.clone()),
            _ => None,
        };
        return match site {
            Site::Known(Platform::Facebook) => picked.or(lone),
            _ => picked,
        };
    }
    let mut originals: Vec<&str> = auto
        .keys()
        .filter_map(|k| k.strip_suffix("-orig"))
        .collect();
    originals.sort();
    if originals.is_empty() {
        return auto.contains_key(want).then(|| want.to_string());
    }
    let pick = match info.language.as_deref() {
        // The video's own language, or nothing rather than a dub.
        Some(lang) => matching(&originals, lang),
        None if originals.len() == 1 => Some(originals[0]),
        None => matching(&originals, want),
    };
    pick.map(|l| format!("{l}-orig"))
}

/// The track in `lang` among `langs`: exactly, or else the first in the same
/// language whatever its region or script ("zh-Hans" for "zh-CN").
fn matching<'a>(langs: &[&'a str], lang: &str) -> Option<&'a str> {
    let wanted = base_lang(lang);
    langs
        .iter()
        .find(|l| **l == lang)
        .or_else(|| langs.iter().find(|l| base_lang(l) == wanted))
        .copied()
}

/// A language without its region or script, in the codes YouTube uses for
/// transcripts: "zh" for "zh-Hans", and the older "iw" for Hebrew ("he")
/// and "no" for Norwegian ("nb"). The three-letter codes some sites use
/// ("eng-US" on TikTok) are made two for the languages most spoken.
pub fn base_lang(code: &str) -> String {
    let base = code
        .split(['-', '_'])
        .next()
        .unwrap_or(code)
        .to_ascii_lowercase();
    let two = match base.as_str() {
        "he" => "iw",
        "nb" => "no",
        "eng" => "en",
        "spa" => "es",
        "fra" | "fre" => "fr",
        "deu" | "ger" => "de",
        "ita" => "it",
        "por" => "pt",
        "rus" => "ru",
        "jpn" => "ja",
        "kor" => "ko",
        "zho" | "chi" | "cmn" => "zh",
        "ara" => "ar",
        "hin" => "hi",
        "ind" => "id",
        "tur" => "tr",
        "vie" => "vi",
        "tha" => "th",
        "nld" | "dut" => "nl",
        "pol" => "pl",
        "ukr" => "uk",
        "swe" => "sv",
        _ => return base,
    };
    two.to_string()
}

pub fn download_auto_captions(
    from: Origin,
    lang: &str,
    dir: &Path,
    kind: Captions,
) -> Result<PathBuf> {
    let mut cmd = yt_dlp()?;
    cmd.args(["--skip-download", "--write-auto-subs", "--sub-langs", lang])
        .args(["--sub-format", kind.asked(), "-o"])
        .arg(dir.join("auto.%(ext)s"));
    from.add_to(&mut cmd);
    let out = cmd.output().map_err(not_found)?;
    stopped_or_on(out.status, &out.stderr);
    if !out.status.success() {
        bail!("{}", last_lines(&out.stderr));
    }
    find_file(dir, "auto.", |n| kind.readable(n)).ok_or_else(|| kind.none_saved("transcript was"))
}

/// A Facebook video's title, from the title yt-dlp reads off its page. For
/// many videos Facebook puts how many have watched and reacted first, and
/// the Page's name last ("996K views · 38K reactions | A title | Page"):
/// neither is the title, and the counts change from one look to the next.
/// The Page's name only goes after counts, and only when it's `page`, which
/// is shown beside the title anyway. Anything else is left as it is.
pub fn facebook_title<'a>(title: &'a str, page: Option<&str>) -> &'a str {
    let Some((counts, rest)) = title.split_once(" | ") else {
        return title;
    };
    if rest.trim().is_empty() || !counts.split(" · ").all(is_count) {
        return title;
    }
    let without = match (rest.rsplit_once(" | "), page) {
        (Some((before, last)), Some(page)) if last.trim() == page.trim() => before,
        _ => rest,
    };
    // Nothing left of it: as it was, rather than no title.
    if without.trim().is_empty() {
        title
    } else {
        without
    }
}

/// "996K views", "1 reaction", "1,234 plays" and the like.
fn is_count(s: &str) -> bool {
    let Some((number, what)) = s.split_once(' ') else {
        return false;
    };
    let number = number.strip_suffix(['K', 'M', 'B']).unwrap_or(number);
    number.starts_with(|c: char| c.is_ascii_digit())
        && number
            .bytes()
            .all(|b| b.is_ascii_digit() || b == b'.' || b == b',')
        && matches!(
            what,
            "view"
                | "views"
                | "reaction"
                | "reactions"
                | "comment"
                | "comments"
                | "share"
                | "shares"
                | "play"
                | "plays"
        )
}

/// Which of a video's streams to download for listening to, as yt-dlp's
/// format (`-f`) and its order of preference (`-S`).
///
/// The model only hears 16 kHz mono, so the top-quality track is wasted
/// download. We pick the original-language track (not a dubbed one), prefer
/// Opus because it holds speech up well at low bitrates, then take the
/// lowest bitrate: on YouTube that's format 249, about 50 kbps, roughly a
/// third the size of the default.
///
/// Facebook's were chosen by looking at the streams of about 40 public
/// videos and having Parakeet transcribe each stream of 16 of them, on the
/// owner's Mac (18 December 2026):
///
/// - Most have one track of only sound, HE-AAC at 45-91 kbps. It's taken
///   first: 9 to 28 times smaller than "hd", and its transcripts came
///   within a few words in a hundred of hd's, with neither more often
///   right. A higher bitrate wasn't better.
/// - Facebook also makes 20-32 kbps encodes, and at 20 kbps the speech was
///   lost entirely. So a track of only sound under 32 kbps, or one that
///   can't carry 16 kHz, is passed over for "hd" (and taken only if there's
///   nothing else), and of several tracks the smallest at 48 kbps or more
///   is taken (`+abr:48`: one below that only if none reaches it).
/// - Some (a third of those reached by share links) have no track of only
///   sound, just "sd" and "hd" with pictures, which yt-dlp knows nothing
///   more about. Their sound is a separate encode in each. So sd's own
///   sound is read from its file's header first (`sd_will_do`): taken when
///   it's as good as a track of only sound has to be (32 kbps and 16 kHz),
///   as sd is 2 to 13 times smaller than hd and its transcripts came within
///   1.5% of hd's (seen on 18 more videos, 18 December 2026). sd at 20 kbps,
///   as about half are, lost 8-78% of the words, so then hd is asked for by
///   name, as when sd's sound couldn't be read. Without hd, the rest go as
///   before: the smallest with pictures and sound.
///
/// Sites not enabled here keep what they had.
pub fn audio_choice(site: &Site) -> (&'static str, &'static str) {
    match site {
        _ if site.is_youtube() => ("ba/b", "lang,acodec:opus,+abr"),
        Site::Known(Platform::Facebook) => (
            "ba[asr>=?16000][abr>=?32]/hd/b/ba",
            "lang,acodec:opus,+abr:48,+res,+size",
        ),
        _ => ("ba/b", "lang,acodec:opus,+abr,+res,+size"),
    }
}

/// The same for an episode's stream: its version of only sound, or all there
/// is when it's one list of pieces (which has no bitrate given, as each of
/// several versions does), but never one that may have pictures. One in
/// English, or that doesn't say, comes before any other, as that's all the
/// speech model knows and yt-dlp can take a dub for the original. Then the
/// smallest at 48 kbps or more, as for Facebook. (Six hosts looked at on 27
/// December 2026 each had one of only sound, at 96-194 kbps.)
const STREAM_CHOICE: (&str, &str) = (
    "ba[language^=?en]/ba/b[vcodec=?none][height<=?0][tbr<=?0]",
    "lang,acodec:opus,+abr:48,+res,+size",
);

/// The plain answer to what yt-dlp says (`stderr`) of an episode's stream it
/// can't have the sound of. None if it's something else going wrong.
fn stream_answer(stderr: &str) -> Option<String> {
    let lower = stderr.to_ascii_lowercase();
    if lower.contains("requested format is not available") {
        return Some("That podcast doesn't give the episode's sound on its own, and Transclip doesn't download video.".into());
    }
    if !lower.contains("giving up after") && !lower.contains("unable to continue") {
        return None;
    }
    // "HTTP Error 404", if that's why.
    const SAYS: &str = "http error ";
    let why = lower
        .find(SAYS)
        .and_then(|at| lower.get(at + SAYS.len()..at + SAYS.len() + 3))
        .filter(|code| code.bytes().all(|b| b.is_ascii_digit()))
        .map_or(String::new(), |code| format!(" (HTTP Error {code})"));
    Some(format!(
        "Part of that episode's sound couldn't be downloaded{why}, so it wasn't transcribed. Try again later."
    ))
}

/// One of a video's streams, as the lookup lists it.
#[derive(Deserialize, Debug, Default)]
struct Format {
    format_id: Option<String>,
    url: Option<String>,
    vcodec: Option<String>,
    acodec: Option<String>,
    abr: Option<f64>,
    asr: Option<f64>,
}

/// What a stream's file says of its sound.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Sound {
    kbps: f64,
    hz: u32,
}

/// Whether a Facebook video's "sd" is the stream to listen to: when it has no
/// track of only sound good enough for speech (as `audio_choice` asks:
/// 32 kbps and 16 kHz, or not saying), and `hear` finds sd's own sound is
/// that good. ffprobe gives a 32 kbps encode as 31.8-32, so 30 is the bar.
fn sd_will_do(formats: &[Format], hear: impl FnOnce(&str) -> Option<Sound>) -> bool {
    let only_sound = |f: &&Format| {
        f.vcodec.as_deref() == Some("none") && f.acodec.as_deref().is_some_and(|a| a != "none")
    };
    let good_enough = |f: &&Format| {
        f.asr.is_none_or(|hz| hz >= 16_000.0) && f.abr.is_none_or(|kbps| kbps >= 32.0)
    };
    if formats.iter().filter(only_sound).any(|f| good_enough(&f)) {
        return false;
    }
    let Some(url) = formats
        .iter()
        .find(|f| f.format_id.as_deref() == Some("sd"))
        .and_then(|f| f.url.as_deref())
    else {
        return false;
    };
    hear(url).is_some_and(|sound| sound.kbps >= 30.0 && sound.hz >= 16_000)
}

/// The streams the saved lookup lists, or none if it can't be read.
fn formats_in(lookup: &Path) -> Vec<Format> {
    #[derive(Deserialize, Default)]
    struct Listed {
        #[serde(default)]
        formats: Vec<Format>,
    }
    std::fs::read(lookup)
        .ok()
        .and_then(|json| serde_json::from_slice::<Listed>(&json).ok())
        .unwrap_or_default()
        .formats
}

/// Whether ffprobe may be given `url`: only https. The address is from the
/// internet, and ffprobe, unlike yt-dlp, would read a local file ("file:",
/// "concat:") or take an address starting with "-" for an option.
fn may_probe(url: &str) -> bool {
    url.starts_with("https://")
}

/// The sound in the file at `url`, from its header, read by ffprobe (which
/// comes with ffmpeg). None if it can't be read, ffprobe isn't there, or a
/// read waits more than 15 seconds: then `audio_choice` decides as before.
fn sound_of(url: &str) -> Option<Sound> {
    if !may_probe(url) {
        return None;
    }
    #[derive(Deserialize)]
    struct Probe {
        streams: Vec<Stream>,
    }
    #[derive(Deserialize)]
    struct Stream {
        bit_rate: Option<String>,
        sample_rate: Option<String>,
    }
    let out = crate::program::command("ffprobe")
        .ok()?
        .args([
            "-v",
            "error",
            "-rw_timeout",
            "15000000",
            "-select_streams",
            "a:0",
        ])
        .args([
            "-show_entries",
            "stream=bit_rate,sample_rate",
            "-of",
            "json",
        ])
        .args(["-protocol_whitelist", "https,tls,tcp", "-i"])
        .arg(url)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    crate::cleanup::after_helper(out.status, false);
    if !out.status.success() {
        return None;
    }
    let probe: Probe = serde_json::from_slice(&out.stdout).ok()?;
    let stream = probe.streams.first()?;
    Some(Sound {
        kbps: stream.bit_rate.as_deref()?.parse::<f64>().ok()? / 1000.0,
        hz: stream.sample_rate.as_deref()?.parse().ok()?,
    })
}

/// Run a download, saying how far it's got. How it ended, what it said, and
/// how many of how many pieces came, for one that comes in pieces.
type Followed = (std::process::ExitStatus, String, Option<(f64, f64)>);

fn follow(mut cmd: Command, show: &Show) -> Result<Followed> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(not_found)?;

    let mut stderr = child.stderr.take().expect("piped stderr");
    let err_reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stderr.read_to_string(&mut s);
        s
    });

    let stdout = BufReader::new(child.stdout.take().expect("piped stdout"));
    let mut pieces = None;
    for line in stdout.lines().map_while(Result::ok) {
        let Some(rest) = line.strip_prefix("YTT|") else {
            continue;
        };
        let f: Vec<&str> = rest.split('|').collect();
        let num = |i: usize| f.get(i).and_then(|v| v.trim().parse::<f64>().ok());
        pieces = num(4).zip(num(5)).or(pieces);
        let Some(got) = num(0) else { continue };
        let total = num(1).or(num(2)).filter(|t| *t > 0.0);
        let share = total.map(|t| (got / t).min(1.0));
        let mut info = match total {
            Some(t) => format!("{:.1}/{:.1} MB", got / 1e6, t / 1e6),
            None => format!("{:.1} MB", got / 1e6),
        };
        if let Some(speed) = num(3) {
            info.push_str(&format!(" · {:.1} MB/s", speed / 1e6));
        }
        show.progress(Stage::Audio, share, &info);
    }

    let status = child.wait()?;
    let err = err_reader.join().unwrap_or_default();
    stopped_or_on(status, err.as_bytes());
    Ok((status, err, pieces))
}

/// How big the audio and the video are that `download_kept` would get: None if
/// there isn't one, and 0 if there is but it isn't said.
pub fn sizes(answer: &[u8], lines: Option<u32>) -> [Option<u64>; 2] {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Said {
        duration: Option<f64>,
        formats: Vec<One>,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct One {
        vcodec: Option<String>,
        acodec: Option<String>,
        width: Option<f64>,
        height: Option<f64>,
        filesize: Option<f64>,
        filesize_approx: Option<f64>,
        tbr: Option<f64>,
    }
    let said: Said = serde_json::from_slice(answer).unwrap_or_default();
    let has = |codec: &Option<String>| codec.as_deref().is_none_or(|c| c != "none");
    let bytes = |f: &One| {
        let by_rate = f.tbr.zip(said.duration).map(|(kbps, s)| kbps * 125.0 * s);
        f.filesize.or(f.filesize_approx).or(by_rate).unwrap_or(0.0)
    };
    let most = |all: Vec<&One>| all.into_iter().map(bytes).fold(0.0, f64::max);
    // Storyboards have neither.
    let (sound, pictures): (Vec<&One>, Vec<&One>) = said
        .formats
        .iter()
        .filter(|f| has(&f.vcodec) || has(&f.acodec))
        .partition(|f| !has(&f.vcodec));
    let any_sound = said.formats.iter().any(|f| has(&f.acodec)) || said.formats.is_empty();
    let sound_alone = most(sound);
    // The most lines that's asked for, or else the fewest there are: by the
    // shorter side, as yt-dlp's "res" goes, for videos that are upright.
    let tall = |f: &One| match (f.width, f.height) {
        (Some(w), Some(h)) => w.min(h),
        (w, h) => h.or(w).unwrap_or(0.0),
    };
    let limit = lines.map_or(f64::INFINITY, f64::from);
    let all = || pictures.iter().map(|f| tall(f));
    let best = all()
        .filter(|h| *h <= limit)
        .reduce(f64::max)
        .or_else(|| all().reduce(f64::min))
        .unwrap_or(0.0);
    let chosen: Vec<&One> = pictures.into_iter().filter(|f| tall(f) == best).collect();
    let h264 = |f: &&One| f.vcodec.as_deref().is_some_and(|c| c.starts_with("avc"));
    let with_h264: Vec<&One> = chosen.iter().copied().filter(h264).collect();
    let chosen = if with_h264.is_empty() {
        chosen
    } else {
        with_h264
    };
    let video = (!chosen.is_empty()).then(|| {
        let alone = chosen.iter().all(|f| !has(&f.acodec));
        let picture = most(chosen);
        match picture {
            0.0 => 0,
            p => (p + if alone { sound_alone } else { 0.0 }) as u64,
        }
    });
    [any_sound.then_some(sound_alone as u64), video]
}

/// Download the best audio there is, or the video, to be kept: unlike
/// `download_audio`, which gets the least that can be transcribed. An audio
/// file may still have pictures in it, if the site has none without.
pub fn download_kept(
    from: Origin,
    video: bool,
    lines: Option<u32>,
    dir: &Path,
    show: &Show,
    site: &Site,
) -> Result<PathBuf> {
    const TEMPLATE: &str = "download:YTT|%(progress.downloaded_bytes)s|%(progress.total_bytes)s\
                            |%(progress.total_bytes_estimate)s|%(progress.speed)s";
    let stream = matches!(from, Origin::Stream(_));
    let mut cmd = yt_dlp()?;
    if video {
        let sort = match lines {
            Some(n) => format!("res:{n},vcodec:h264,acodec:aac"),
            None => "res".into(),
        };
        cmd.args([
            "-f",
            "bv*+ba/b",
            "-S",
            &sort,
            "--merge-output-format",
            "mp4/mkv",
        ]);
    } else if stream {
        cmd.args(["-f", STREAM_CHOICE.0, "-S", "lang,abr"]);
    } else {
        cmd.args(["-f", "ba/hd/b", "-S", "lang,abr"]);
    }
    // All of it, or it isn't kept.
    cmd.arg("--abort-on-unavailable-fragments");
    cmd.args(["--newline", "--progress-template", TEMPLATE, "-o"])
        .arg(dir.join("kept.%(ext)s"));
    from.add_to(&mut cmd);
    show.start(Stage::Audio, "Downloading ");
    let (status, err, _) = follow(cmd, show)?;
    if !status.success() {
        show.clear();
        if let Some(answer) = plain_answer(&err) {
            return Err(answered(answer, &err));
        }
        let mut said = last_lines(err.as_bytes());
        if *site == Site::Known(Platform::ApplePodcasts) {
            said = without_the_address(&said);
        }
        return Err(failed(format!("Couldn't download it: {said}"), &err));
    }
    let done = |n: &str| !n.ends_with(".part") && !n.ends_with(".ytdl") && !n.contains(".f");
    let Some(path) = find_file(dir, "kept.", done) else {
        bail!("yt-dlp finished but no file was saved");
    };
    if is_list(&path) {
        bail!("a list of its pieces came, not the file");
    }
    show.finish(Stage::Audio, None, "");
    Ok(path)
}

/// Download the stream `audio_choice` picks (or a Facebook video's "sd", see
/// `sd_will_do`), showing size and speed as it goes.
pub fn download_audio(from: Origin, dir: &Path, show: &Show, site: &Site) -> Result<PathBuf> {
    const TEMPLATE: &str = "download:YTT|%(progress.downloaded_bytes)s|%(progress.total_bytes)s\
                            |%(progress.total_bytes_estimate)s|%(progress.speed)s";
    let podcast = *site == Site::Known(Platform::ApplePodcasts);
    let stream = matches!(from, Origin::Stream(_));
    let (mut format, sort) = if stream {
        STREAM_CHOICE
    } else {
        audio_choice(site)
    };
    if *site == Site::Known(Platform::Facebook)
        && let Origin::Lookup(lookup) = from
        && sd_will_do(&formats_in(lookup), sound_of)
    {
        format = "sd";
    }
    let template = match stream {
        true => format!("{TEMPLATE}|%(progress.fragment_index)s|%(progress.fragment_count)s"),
        false => TEMPLATE.to_string(),
    };
    let mut cmd = yt_dlp()?;
    cmd.args([
        "-f",
        format,
        "-S",
        sort,
        "--newline",
        "--progress-template",
        &template,
        "-o",
    ])
    .arg(dir.join("audio.%(ext)s"));
    from.add_to(&mut cmd);
    show.start(Stage::Audio, "Downloading ");
    let (status, err, pieces) = follow(cmd, show)?;
    if !status.success() {
        show.clear();
        // The site can say so here too, when the video is looked up afresh.
        // But of a stream, "not found" isn't the episode, nor "unsupported"
        // the link that was given.
        if stream {
            if let Some(answer) = stream_answer(&err) {
                return Err(crate::plain(answer));
            }
        } else if let Some(answer) = plain_answer(&err) {
            return Err(answered(answer, &err));
        }
        let mut said = last_lines(err.as_bytes());
        if podcast {
            said = without_the_address(&said);
        }
        return Err(failed(format!("Couldn't download the audio: {said}"), &err));
    }
    let Some(path) = find_file(dir, "audio.", |n| {
        !n.ends_with(".part") && !n.ends_with(".ytdl")
    }) else {
        show.clear();
        bail!("yt-dlp finished but no audio file was saved");
    };
    // ffmpeg would open whatever a list like that names.
    if podcast && is_list(&path) {
        show.clear();
        bail!("Couldn't download the audio: a list of its pieces came, not the sound");
    }
    if stream && !all_came(pieces) {
        show.clear();
        bail!("Couldn't download the audio: yt-dlp didn't say that every piece of it came");
    }
    let mb = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0) as f64 / 1e6;
    show.finish(
        Stage::Audio,
        Some(format!("Downloaded audio ({mb:.1} MB)")),
        &format!("{mb:.1} MB"),
    );
    Ok(path)
}

/// Whether every piece of a stream came: how many yt-dlp last said it had, and
/// of how many. It says neither when it leaves a stream to ffmpeg, as it does
/// some that are encrypted, and ffmpeg goes past any piece it can't open.
fn all_came(pieces: Option<(f64, f64)>) -> bool {
    pieces.is_some_and(|(came, of)| came >= of)
}

/// What yt-dlp says of a podcast (its `last_lines`), without the address of
/// its sound. yt-dlp also calls a stream by a part of that ("[generic]
/// master: Unable to download webpage").
fn without_the_address(said: &str) -> String {
    let lines: Vec<String> = said
        .split(" / ")
        .map(|line| {
            let reason = line
                .strip_prefix("[generic] ")
                .and_then(|named| named.split_once(": "))
                .map_or(line, |(_, reason)| reason);
            links::only_sites(reason)
        })
        .collect();
    lines.join(" / ")
}

/// Whether a file is a stream's list of pieces or versions, by how it starts.
fn is_list(path: &Path) -> bool {
    let mut start = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(64).read_to_end(&mut start))
        .is_ok_and(|_| {
            let start = start.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&start);
            start.trim_ascii_start().starts_with(b"#EXTM3U")
        })
}

fn find_file(dir: &Path, prefix: &str, ok: impl Fn(&str) -> bool) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(prefix) && ok(n))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn youtube() -> Site {
        Site::Known(Platform::YouTube)
    }

    #[test]
    fn how_big_it_would_be_is_told_from_the_lookup() {
        let answer = br#"{"duration": 100, "formats": [
          {"vcodec":"none","acodec":"none","height":90},
          {"vcodec":"none","acodec":"opus","filesize":900000},
          {"vcodec":"none","acodec":"mp4a.40.2","filesize":1600000},
          {"vcodec":"avc1.64","acodec":"none","height":720,"filesize_approx":10000000},
          {"vcodec":"avc1.64","acodec":"none","height":1080,"tbr":2000},
          {"vcodec":"vp9","acodec":"none","height":1080,"filesize":90000000},
          {"vcodec":"vp9","acodec":"none","height":2160,"filesize":200000000}]}"#;
        assert_eq!(sizes(answer, Some(1080)), [Some(1600000), Some(26600000)]);
        assert_eq!(sizes(answer, Some(720)), [Some(1600000), Some(11600000)]);
        assert_eq!(sizes(answer, None), [Some(1600000), Some(201600000)]);
        // An episode: only sound, however big.
        let episode = br#"{"formats":[{"vcodec":"none","acodec":"mp3"}]}"#;
        assert_eq!(sizes(episode, None), [Some(0), None]);
        // One with both together, as Facebook has.
        let both = br#"{"formats":[{"height":720,"filesize":5000000}]}"#;
        assert_eq!(sizes(both, Some(1080)), [Some(0), Some(5000000)]);
        assert_eq!(sizes(b"nonsense", None), [Some(0), None]);
        // Upright, it's as good as one on its side.
        let upright = br#"{"formats":[{"width":1080,"height":1920,"filesize":9000000},
            {"width":360,"height":640,"filesize":1000000}]}"#;
        assert_eq!(sizes(upright, Some(1080))[1], Some(9000000));
        assert_eq!(sizes(upright, Some(720))[1], Some(1000000));
        // Better than was asked for, if that's all there is.
        let only = br#"{"formats":[{"width":3840,"height":2160,"filesize":9000000}]}"#;
        assert_eq!(sizes(only, Some(1080))[1], Some(9000000));
    }

    #[test]
    fn a_mix_link_gives_the_video_it_starts_from() {
        let mix = Link::Mix("JWoYy4Ah81s".into());
        for link in [
            "https://youtube.com/playlist?list=RDJWoYy4Ah81s&playnext=1&si=6QxaM3NmoFJNiU-1",
            "https://www.youtube.com/playlist?list=RDJWoYy4Ah81s",
            "https://music.youtube.com/playlist?list=RDAMVMJWoYy4Ah81s",
            "https://m.youtube.com/playlist/?si=x&list=RDJWoYy4Ah81s#top",
        ] {
            assert_eq!(read_link(link), mix, "{link}");
        }
    }

    #[test]
    fn a_playlist_link_is_known_without_asking_youtube() {
        for link in [
            "https://www.youtube.com/playlist?list=PLx0sYbCqOb8TBPRdmBHs5Iftvv9TPboYG",
            "https://youtube.com/playlist?list=OLAK5uy_kDk9xu6YkU8vV4R6ZbYc7aK9eb0hYrwQs",
            // An album radio and My Mix: no one video to start from.
            "https://music.youtube.com/playlist?list=RDCLAK5uy_kmPRjHDECIcuVwnKsx2Ng7fyNgFKWNJFs",
            "https://www.youtube.com/playlist?list=RDMM",
            "https://www.youtube.com/playlist",
        ] {
            assert_eq!(read_link(link), Link::Playlist, "{link}");
        }
    }

    #[test]
    fn a_link_with_a_video_in_it_is_left_alone() {
        for link in [
            "https://www.youtube.com/watch?v=JWoYy4Ah81s&list=RDJWoYy4Ah81s&start_radio=1",
            "https://youtu.be/JWoYy4Ah81s?list=PLx0sYbCqOb8TBPRdmBHs5Iftvv9TPboYG",
            "https://www.youtube.com/shorts/JWoYy4Ah81s",
            "https://example.com/playlist?list=RDJWoYy4Ah81s",
            "JWoYy4Ah81s",
        ] {
            assert_eq!(read_link(link), Link::Other, "{link}");
        }
    }

    fn info(langs: &[&str], video_lang: Option<&str>) -> VideoInfo {
        VideoInfo {
            id: None,
            extractor_key: None,
            channel_id: None,
            title: None,
            channel: None,
            uploader: None,
            series: None,
            duration: None,
            language: video_lang.map(String::from),
            webpage_url: None,
            subtitles: Some(
                langs
                    .iter()
                    .map(|l| (l.to_string(), serde_json::Value::Null))
                    .collect(),
            ),
            automatic_captions: None,
            kind: None,
            live_status: None,
            chapters: None,
        }
    }

    fn auto(langs: &[&str]) -> VideoInfo {
        auto_in(langs, None)
    }

    fn auto_in(langs: &[&str], video_lang: Option<&str>) -> VideoInfo {
        let mut i = info(&[], video_lang);
        i.automatic_captions = Some(
            langs
                .iter()
                .map(|l| (l.to_string(), serde_json::Value::Null))
                .collect(),
        );
        i
    }

    #[test]
    fn reads_yt_dlp_release_dates() {
        assert_eq!(release_date("2026.11.16"), Some((2026, 11, 16)));
        assert_eq!(release_date("2026.11.16.232655.dev0"), Some((2026, 11, 16)));
        assert_eq!(release_date("rubbish"), None);
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(
            days_from_civil(2026, 11, 17) - days_from_civil(2026, 10, 26),
            22
        );
    }

    #[test]
    fn suggests_the_right_update_command() {
        let brew = "/opt/homebrew/Cellar/yt-dlp/2026.10.26/libexec/bin/yt-dlp";
        assert_eq!(update_command_for(brew, None), "brew upgrade yt-dlp");
        let head = "/opt/homebrew/Cellar/yt-dlp/HEAD-abc123/libexec/bin/yt-dlp";
        assert_eq!(
            update_command_for(head, None),
            "brew upgrade --fetch-HEAD yt-dlp"
        );
        let uv = "/Users/me/.local/share/uv/tools/yt-dlp/bin/yt-dlp";
        let uv_python = Some("/Users/me/.local/share/uv/tools/yt-dlp/bin/python");
        assert_eq!(update_command_for(uv, uv_python), "uv tool upgrade yt-dlp");
        let venv = "/Users/me/venv/bin/yt-dlp";
        assert_eq!(
            update_command_for(venv, Some("/Users/me/venv/bin/python3")),
            "/Users/me/venv/bin/python3 -m pip install -U \"yt-dlp[default]\""
        );
        assert_eq!(
            update_command_for("/usr/local/bin/yt-dlp", None),
            "yt-dlp -U"
        );
    }

    #[test]
    fn suggests_the_right_update_command_on_windows() {
        let winget = r"\\?\C:\Users\me\AppData\Local\Microsoft\WinGet\Packages\yt-dlp.yt-dlp_Microsoft.Winget.Source_8wekyb3d8bbwe\yt-dlp.exe";
        assert_eq!(
            update_command_for(winget, None),
            "winget upgrade yt-dlp.yt-dlp"
        );
        let scoop = r"C:\Users\me\scoop\apps\yt-dlp\current\yt-dlp.exe";
        assert_eq!(update_command_for(scoop, None), "scoop update yt-dlp");
        // No python.exe beside it (not a real install here): plain python.
        let pip = r"C:\Users\me\AppData\Local\Programs\Python\Python313\Scripts\yt-dlp.exe";
        assert_eq!(
            update_command_for(pip, None),
            "python -m pip install -U \"yt-dlp[default]\""
        );
        let ours = r"\\?\C:\Users\me\AppData\Local\Programs\Transclip\tools\yt-dlp.exe";
        assert_eq!(
            update_command_for(ours, None),
            r"C:\Users\me\AppData\Local\Programs\Transclip\tools\yt-dlp.exe -U"
        );
        let spaced = r"\\?\C:\Users\Jane Doe\AppData\Local\Programs\Transclip\tools\yt-dlp.exe";
        assert_eq!(
            update_command_for(spaced, None),
            r#"powershell -Command "& 'C:\Users\Jane Doe\AppData\Local\Programs\Transclip\tools\yt-dlp.exe' -U""#
        );
        let standalone = r"C:\Tools\yt-dlp.exe";
        assert_eq!(update_command_for(standalone, None), "yt-dlp -U");
    }

    #[test]
    fn finds_the_python_a_windows_pip_launcher_belongs_to() {
        // Python312's yt-dlp.exe, whichever python comes first on PATH.
        let dir = tempfile::tempdir().unwrap();
        let py312 = dir.path().join("Python312");
        std::fs::create_dir_all(py312.join("Scripts")).unwrap();
        std::fs::write(py312.join("python.exe"), b"").unwrap();
        let launcher = py312.join("Scripts").join("yt-dlp.exe");
        let launcher = launcher.to_str().unwrap();
        assert_eq!(
            windows_pip_python(launcher).as_deref(),
            py312.join("python.exe").to_str()
        );
        // A virtual environment: Scripts\python.exe beside the launcher.
        let venv = dir.path().join("venv").join("Scripts");
        std::fs::create_dir_all(&venv).unwrap();
        std::fs::write(venv.join("python.exe"), b"").unwrap();
        assert_eq!(
            windows_pip_python(venv.join("yt-dlp.exe").to_str().unwrap()).as_deref(),
            venv.join("python.exe").to_str()
        );
    }

    #[test]
    fn reads_the_python_a_script_runs_with() {
        let dir = tempfile::tempdir().unwrap();
        let pip = dir.path().join("pip-yt-dlp");
        std::fs::write(&pip, "#!/Users/me/venv/bin/python3\nimport yt_dlp\n").unwrap();
        assert_eq!(
            interpreter(pip.to_str().unwrap()).as_deref(),
            Some("/Users/me/venv/bin/python3")
        );
        let zip = dir.path().join("zip-yt-dlp");
        std::fs::write(&zip, "#!/usr/bin/env python3\nPK...").unwrap();
        assert_eq!(interpreter(zip.to_str().unwrap()), None);
        let bin = dir.path().join("bin-yt-dlp");
        std::fs::write(&bin, [0xcf, 0xfa, 0xed, 0xfe, 0, 1, 2]).unwrap();
        assert_eq!(interpreter(bin.to_str().unwrap()), None);
    }

    #[test]
    fn leaves_out_the_hint_when_updating_would_not_help() {
        assert!(not_a_yt_dlp_problem(
            "ERROR: [youtube] abc: Private video. Sign in if you've been granted access"
        ));
        assert!(not_a_yt_dlp_problem(
            "ERROR: [youtube] abc: Video unavailable"
        ));
        assert!(not_a_yt_dlp_problem(
            "ERROR: Unable to download webpage: <urlopen error [Errno 8] nodename nor servname provided>"
        ));
        assert!(not_a_yt_dlp_problem(
            "ERROR: Unable to download video subtitles for 'en': HTTP Error 429: Too Many Requests"
        ));
        assert!(!not_a_yt_dlp_problem(
            "ERROR: unable to download video data: HTTP Error 403: Forbidden"
        ));
    }

    /// Audit C1: what yt-dlp repeats of a web server's answer can't set the
    /// terminal's title or clear its screen.
    #[test]
    fn error_text_comes_without_control_codes() {
        let said = b"ERROR: [generic] Unable to download webpage: HTTP Error 404: Not\x1b]0;SET\x07 Found\x1b[2J\n";
        let got = last_lines(said);
        assert!(!got.contains(['\x1b', '\x07']), "{got:?}");
        assert!(got.starts_with("[generic] Unable to download webpage: HTTP Error 404: Not"));
        let place = "ERROR: [youtube] abcdefghijk: The uploader has not made this video available in Fr\x1b]0;x\x07ance";
        let got = plain_answer(place).unwrap();
        assert!(!got.contains(['\x1b', '\x07']), "{got:?}");
    }

    #[test]
    fn says_plainly_why_youtube_will_not_play_a_video() {
        for (said, answer) in [
            (
                "Private video. Sign in if you've been granted access to this video",
                "That video is private.",
            ),
            (
                "Join this channel to get access to members-only content like this video",
                "That video is only for the channel's members.",
            ),
            (
                "This video is available to this channel’s members on level: Friend",
                "That video is only for the channel's members.",
            ),
            (
                "Sign in to confirm your age. This video may be inappropriate for some users",
                "YouTube only shows that video to signed-in adults.",
            ),
            (
                "Video unavailable. This video has been removed by the uploader",
                "That video has been removed.",
            ),
            (
                "This video is no longer available because the YouTube account associated with this video has been terminated.",
                "That video has been removed.",
            ),
            (
                "The uploader has not made this video available in your country\nThis video is available in United States, Canada.\nYou might want to use a VPN",
                "That video isn't available in your country.",
            ),
            (
                "Video unavailable. This video contains content from SME, who has blocked it in your country on copyright grounds",
                "That video isn't available in your country.",
            ),
            (
                "Video unavailable. This video is not available in the United Kingdom.",
                "That video isn't available in the UK.",
            ),
        ] {
            let stderr = format!("ERROR: [youtube] abc123XYZ_0: {said}\n");
            assert_eq!(plain_answer(&stderr).as_deref(), Some(answer), "{said}");
        }
    }

    fn answer(said: &str) -> Option<String> {
        plain_answer(&format!("ERROR: [youtube] abc123XYZ_0: {said}\n"))
    }

    #[test]
    fn an_unavailable_video_may_be_a_mistyped_link() {
        for said in [
            "This video is unavailable",
            "Video unavailable",
            "Video unavailable. This video is not available",
            "Video unavailable. This video is unavailable",
        ] {
            assert_eq!(
                answer(said).as_deref(),
                Some("That video is unavailable. Please check the link."),
                "{said}"
            );
        }
    }

    /// Its reason might be one worth hearing about.
    #[test]
    fn a_reason_not_known_here_is_kept() {
        for said in [
            "Video unavailable. Something new",
            "Something new. Video unavailable",
            "This video is unavailable. Something new.",
            "Video unavailable. This video is not available. Something new",
            "Video unavailable: something new",
            "Video unavailable; please report this issue on GitHub",
            "This video is unavailable in a new way",
        ] {
            assert_eq!(answer(said), None, "{said}");
        }
    }

    #[test]
    fn a_premiere_has_not_started() {
        for said in ["Premieres in 2 hours", "Premieres in 45 seconds"] {
            assert_eq!(
                answer(said).as_deref(),
                Some("That premiere hasn't started yet."),
                "{said}"
            );
        }
    }

    #[test]
    fn a_livestream_has_not_started() {
        for said in [
            "This live event will begin in 5 hours.",
            "This live event will begin in a few moments.",
            "Video unavailable. This live event will begin in 2 days.",
        ] {
            assert_eq!(
                answer(said).as_deref(),
                Some("This is a scheduled livestream that hasn't started yet."),
                "{said}"
            );
        }
    }

    #[test]
    fn a_video_can_be_unavailable_without_a_reason() {
        for said in [
            "This video is not available",
            "This video is not available.",
            "This video is not available \nWARNING: something else",
        ] {
            assert_eq!(
                answer(said).as_deref(),
                Some(
                    "This video isn't available to Transclip. It may have been removed, restricted, or require signing in to YouTube."
                ),
                "{said}"
            );
        }
        // With a reason, that reason.
        for (said, want) in [
            (
                "This video is not available in your country",
                "That video isn't available in your country.",
            ),
            (
                "This video is not available in the United Kingdom.",
                "That video isn't available in the UK.",
            ),
            (
                "This video is not available. This video has been removed by the uploader",
                "That video has been removed.",
            ),
            (
                "Video unavailable. This video is not available",
                "That video is unavailable. Please check the link.",
            ),
        ] {
            assert_eq!(answer(said).as_deref(), Some(want), "{said}");
        }
        // And with one that isn't known, what it says is kept.
        for said in [
            "This video is not available on this app",
            "This video is not available on this device.",
            "This video is not available. Something new",
            "This video is not available; please report this issue on GitHub",
            "Unable to download API page: This video is not available",
        ] {
            assert_eq!(answer(said), None, "{said}");
        }
    }

    #[test]
    fn a_video_can_be_blocked_for_copyright() {
        assert_eq!(
            answer("This video contains content from SME, who has blocked it on copyright grounds")
                .as_deref(),
            Some("That video is blocked for copyright reasons.")
        );
    }

    #[test]
    fn a_video_can_need_music_premium() {
        assert_eq!(
            answer("This video is only available to Music Premium members").as_deref(),
            Some("That video requires YouTube Music Premium.")
        );
    }

    /// Whichever comes first in what's said.
    #[test]
    fn a_better_reason_wins_over_unavailable() {
        for (sign, want) in ANSWERS {
            for said in [
                format!("Video unavailable. {sign}"),
                format!("This video is unavailable. {sign}"),
                format!("{sign}. Video unavailable"),
                format!("{sign}. This video is unavailable"),
            ] {
                assert_eq!(answer(&said).as_deref(), Some(*want), "{said}");
            }
        }
        assert!(ANSWERS.len() >= 13);
        // And where it's blocked is better still than why.
        for said in [
            "Video unavailable. This video contains content from SME, who has blocked it in your country on copyright grounds",
            "Video unavailable. The uploader has not made this video available in your country",
        ] {
            assert_eq!(
                answer(said).as_deref(),
                Some("That video isn't available in your country."),
                "{said}"
            );
        }
    }

    #[test]
    fn something_going_wrong_gets_no_plain_answer() {
        for stderr in [
            "ERROR: [youtube] abc123XYZ_0: Sign in to confirm you’re not a bot. Use --cookies",
            "ERROR: [youtube] abc123XYZ_0: Unable to download API page: HTTP Error 403: Forbidden",
            "ERROR: [youtube] abc123XYZ_0: Failed to extract any player response",
            "ERROR: [generic] 'my private video' is not a valid URL",
            // YouTube refusing us, in words that also mean a missing video.
            "ERROR: [youtube] abc123XYZ_0: Video unavailable. This content isn't available, try again later. The current session has been rate-limited by YouTube for up to an hour.",
            "ERROR: [youtube] abc123XYZ_0: Video unavailable. YouTube is requiring a captcha challenge before playback",
            "ERROR: [youtube] abc123XYZ_0: Video unavailable. This content isn’t available.",
            "ERROR: [youtube] abc123XYZ_0: Video unavailable. Playback on other websites has been disabled by the video owner",
            "ERROR: [youtube] abc123XYZ_0: Video unavailable. The following content is not available on this app",
            "ERROR: [generic] 'this video is unavailable' is not a valid URL",
            "",
        ] {
            assert_eq!(plain_answer(stderr), None, "{stderr}");
        }
    }

    #[test]
    fn spots_youtube_refusing_too_many_requests() {
        assert!(too_many_requests(&anyhow!(
            "Unable to download video subtitles for 'en': HTTP Error 429: Too Many Requests"
        )));
        assert!(!too_many_requests(&anyhow!(
            "unable to download video data: HTTP Error 403: Forbidden"
        )));
    }

    #[test]
    fn picks_the_original_language_transcript_not_a_translation() {
        assert_eq!(
            pick_auto_caption_lang(&auto(&["de", "en", "en-orig", "fr"]), "en", &youtube())
                .as_deref(),
            Some("en-orig")
        );
        assert_eq!(
            pick_auto_caption_lang(&auto(&["en", "fr", "fr-orig"]), "en", &youtube()).as_deref(),
            Some("fr-orig")
        );
        assert_eq!(
            pick_auto_caption_lang(&auto(&["de", "en"]), "en", &youtube()).as_deref(),
            Some("en")
        );
        assert_eq!(
            pick_auto_caption_lang(&auto(&["de"]), "en", &youtube()),
            None
        );
        assert_eq!(
            pick_auto_caption_lang(&info(&[], None), "en", &youtube()),
            None
        );
        // A lone original in another language than the video's audio is a
        // dub's, so it isn't used.
        assert_eq!(
            pick_auto_caption_lang(&auto_in(&["en", "es-orig"], Some("en")), "en", &youtube()),
            None
        );
        assert_eq!(
            pick_auto_caption_lang(&auto_in(&["en-orig"], Some("en-GB")), "fr", &youtube())
                .as_deref(),
            Some("en-orig")
        );
    }

    #[test]
    fn matches_languages_written_differently() {
        let zh = auto_in(&["ar-orig", "zh-Hans", "zh-Hans-orig"], Some("zh-CN"));
        assert_eq!(
            pick_auto_caption_lang(&zh, "en", &youtube()).as_deref(),
            Some("zh-Hans-orig")
        );
        let he = auto_in(&["ar-orig", "iw-orig"], Some("he"));
        assert_eq!(
            pick_auto_caption_lang(&he, "en", &youtube()).as_deref(),
            Some("iw-orig")
        );
        let pt = auto_in(&["ar-orig", "pt-orig"], Some("pt-BR"));
        assert_eq!(
            pick_auto_caption_lang(&pt, "en", &youtube()).as_deref(),
            Some("pt-orig")
        );
    }

    /// The layout of a real dubbed video (-0uvPVwPFgM, November 2026): an
    /// "-orig" transcript for each AI-dubbed voice as well as the speaker's.
    /// Taking the first alphabetically gave the Arabic dub.
    #[test]
    fn picks_the_speakers_transcript_on_a_dubbed_video() {
        let dubbed = [
            "ar-orig", "ar", "bn-orig", "de-orig", "en", "en-orig", "fr-orig", "hi-orig",
            "iw-orig", "ja-orig", "nl-orig", "pt-orig",
        ];
        let video = auto_in(&dubbed, Some("en-US"));
        assert_eq!(
            pick_auto_caption_lang(&video, "en", &youtube()).as_deref(),
            Some("en-orig")
        );
        // Someone whose language is French still gets what was said.
        assert_eq!(
            pick_auto_caption_lang(&video, "fr", &youtube()).as_deref(),
            Some("en-orig")
        );
        // An exact match wins over the language alone.
        let exact = auto_in(&["en-US-orig", "en-orig", "fr-orig"], Some("en-US"));
        assert_eq!(
            pick_auto_caption_lang(&exact, "en", &youtube()).as_deref(),
            Some("en-US-orig")
        );
        // The video's language has no transcript: no dub is used instead.
        let missing = auto_in(&["ar-orig", "fr-orig"], Some("es"));
        assert_eq!(pick_auto_caption_lang(&missing, "fr", &youtube()), None);
        // Language unknown: only one in the wanted language is trusted.
        let unknown = auto(&dubbed);
        assert_eq!(
            pick_auto_caption_lang(&unknown, "en", &youtube()).as_deref(),
            Some("en-orig")
        );
        assert_eq!(pick_auto_caption_lang(&unknown, "es", &youtube()), None);
    }

    #[test]
    fn picks_exact_then_variant_then_video_language() {
        assert_eq!(
            pick_caption_lang(&info(&["fr", "en"], None), "en").as_deref(),
            Some("en")
        );
        assert_eq!(
            pick_caption_lang(&info(&["en-US", "en-GB"], None), "en").as_deref(),
            Some("en-GB")
        );
        assert_eq!(
            pick_caption_lang(&info(&["fr"], Some("fr")), "en").as_deref(),
            Some("fr")
        );
        assert_eq!(pick_caption_lang(&info(&["de"], Some("fr")), "en"), None);
        assert_eq!(pick_caption_lang(&info(&["live_chat"], None), "en"), None);
        // Someone reading French, a video of unknown language: English
        // captions uploaded with it are still used.
        assert_eq!(
            pick_caption_lang(&info(&["en"], None), "fr").as_deref(),
            Some("en")
        );
        assert_eq!(pick_caption_lang(&info(&["de"], None), "fr"), None);
        // YouTube's older code for Hebrew, whether it's the wanted language
        // or the video's.
        assert_eq!(
            pick_caption_lang(&info(&["en", "iw"], None), "he").as_deref(),
            Some("iw")
        );
        assert_eq!(
            pick_caption_lang(&info(&["iw"], Some("he")), "en").as_deref(),
            Some("iw")
        );
    }

    fn site(platform: Platform) -> Site {
        Site::Known(platform)
    }

    fn said(line: &str) -> Option<String> {
        plain_answer(&format!("{line}\n"))
    }

    /// The words are each site's own, as yt-dlp 2026.12.12 passes them on.
    #[test]
    fn says_plainly_why_another_site_will_not_play_a_video() {
        for (line, answer) in [
            (
                "ERROR: [instagram] C1a2B3c4D5e: Requested content is not available, rate-limit reached or login required. Use --cookies-from-browser or --cookies for the authentication. See  https://github.com/yt-dlp/yt-dlp/wiki/FAQ#how-do-i-pass-cookies-to-yt-dlp  for how to manually pass cookies",
                "Instagram only shows that video to people who are signed in, and Transclip doesn't sign in.",
            ),
            (
                "ERROR: [facebook] 1234567890: This video is only available for registered users. Use --cookies-from-browser or --cookies for the authentication.",
                "Facebook only shows that video to people who are signed in, and Transclip doesn't sign in.",
            ),
            (
                "ERROR: [twitter] 1234567890123456789: NSFW tweet requires authentication. Use --cookies",
                "X only shows that video to people who are signed in, and Transclip doesn't sign in.",
            ),
            (
                "ERROR: [facebook] 1234567890123456: This video is private",
                "That video is private.",
            ),
            (
                "ERROR: [BiliBili] BV1xx411c7mD: This video is protected by a password, use the --video-password option",
                "That video needs a password.",
            ),
            (
                "ERROR: [TikTok] 7106594312292453675: Video not available, status code 10204",
                "That video has been removed, or isn't there.",
            ),
            (
                "ERROR: [twitter] 1234567890123456789: Requested tweet is unavailable",
                "That video has been removed, or isn't there.",
            ),
            (
                "ERROR: [twitter] 1234567890123456789: No video could be found in this tweet",
                "There's no video at that link.",
            ),
            (
                "ERROR: [Reddit] 1abcde: Video geo-restricted by the owner",
                "That video isn't available in your country.",
            ),
            (
                "ERROR: [BiliBili] BV1xx411c7mD: This video is not available from your location due to geo restriction",
                "That video isn't available in your country.",
            ),
            (
                "ERROR: [BiliBili] BV1xx411c7mD: This video is only available for subscribers",
                "That video is only for the channel's subscribers.",
            ),
            (
                "ERROR: [BiliBili] BV1xx411c7mD: This video is only available for registered users",
                "That site only shows that video to people who are signed in, and Transclip doesn't sign in.",
            ),
            (
                "ERROR: Unsupported URL: https://example.com/a/page",
                "Transclip can't find a video at that link.",
            ),
            (
                "ERROR: [generic] Unsupported URL: https://example.com/a/private-page",
                "Transclip can't find a video at that link.",
            ),
        ] {
            assert_eq!(said(line).as_deref(), Some(answer), "{line}");
        }
    }

    /// What Facebook said, through yt-dlp 2026.12.12, to a video that was
    /// deleted, one that only signed-in people may see, and an id that was
    /// never a video's (live, 18 December 2026): the same words for each.
    /// They end by asking for a bug report, but nothing's gone wrong.
    #[test]
    fn facebook_showing_no_video_is_said_plainly() {
        let line = "ERROR: [facebook] 3676516585958356: No video found. Check if this post is accessible in your browser without being logged-in. If it is not, then use --cookies-from-browser or --cookies for the authentication. See  https://github.com/yt-dlp/yt-dlp/wiki/FAQ#how-do-i-pass-cookies-to-yt-dlp  for how to manually pass cookies. Otherwise, if the post is accessible in browser without being logged-in, please report this issue on  https://github.com/yt-dlp/yt-dlp/issues?q= , filling out the appropriate issue template. Confirm you are on the latest version using  yt-dlp -U";
        assert_eq!(
            said(line).as_deref(),
            Some(
                "Facebook didn't show a video at that link. It may have been deleted or made private, or need signing in, which Transclip doesn't do."
            )
        );
        // Not from another site's words, which may mean something else.
        assert_eq!(
            said(
                "ERROR: [TikTok] 1: No video found. Check if this post is accessible; please report this issue on  https://github.com/yt-dlp/yt-dlp/issues"
            ),
            None
        );
    }

    /// A Reel Facebook only shows to signed-in adults, as it said live (18
    /// December 2026): said as YouTube's are, not as any sign-in.
    #[test]
    fn an_age_restricted_video_is_said_to_be_for_signed_in_adults() {
        let line = "ERROR: [facebook] 1388064706077874: This video is age-restricted and requires authentication. Use --cookies-from-browser or --cookies for the authentication. See  https://github.com/yt-dlp/yt-dlp/wiki/FAQ#how-do-i-pass-cookies-to-yt-dlp  for how to manually pass cookies";
        assert_eq!(
            said(line).as_deref(),
            Some(
                "Facebook only shows that video to signed-in adults, and Transclip doesn't sign in."
            )
        );
    }

    /// Another link that leads to a site Transclip doesn't get videos from is
    /// refused too, whatever that site says.
    #[test]
    fn a_site_transclip_does_not_get_videos_from_is_said_so() {
        for (line, site) in [
            ("ERROR: [vimeo] 76979871: This video is private", "Vimeo"),
            (
                "ERROR: [dailymotion] x8abcde: Video geo-restricted by the owner",
                "Dailymotion",
            ),
            (
                "ERROR: [twitch:vod] v1234567890: This video is only available for subscribers",
                "Twitch",
            ),
        ] {
            let answer = format!("Transclip doesn't get videos from {site}.");
            assert_eq!(said(line), Some(answer), "{line}");
        }
    }

    #[test]
    fn what_apple_podcasts_says_is_about_an_episode() {
        for (line, answer) in [
            (
                "ERROR: [apple:podcasts] 1000482637777: No video formats found!; please report this issue on  https://github.com/yt-dlp/yt-dlp/issues",
                EPISODE_WITHOUT_SOUND,
            ),
            (
                "ERROR: [apple:podcasts] 1000000000001: Unable to download JSON metadata: HTTP Error 404: Not Found (caused by <HTTPError 404: Not Found>)",
                "That episode has been removed, or isn't there.",
            ),
        ] {
            assert_eq!(said(line).as_deref(), Some(answer), "{line}");
        }
        let line = "ERROR: [apple:podcasts] 1000482637777: Unable to extract JS asset path";
        assert_eq!(said(line), None);
    }

    /// Something going wrong, or a site refusing us for now, isn't said to be
    /// the video's fault.
    #[test]
    fn another_site_going_wrong_gets_no_plain_answer() {
        for line in [
            "ERROR: [instagram] C1a2B3c4D5e: HTTP Error 429: Too Many Requests",
            "ERROR: [facebook] 1234567890123456: Requested format is not available. Use --list-formats for a list of available formats",
            "ERROR: [TikTok] 7106594312292453675: No video formats found!; please report this issue on  https://github.com/yt-dlp/yt-dlp/issues",
            "ERROR: [facebook] 1234567890: Cannot parse data; please report this issue on  https://github.com/yt-dlp/yt-dlp/issues",
            "ERROR: [TikTok] 7106594312292453675: Unable to extract universal data for rehydration",
            "ERROR: [apple:podcasts] 1000482637777: Unable to download webpage: HTTP Error 503: Service Unavailable (caused by <HTTPError 503: Service Unavailable>)",
            "ERROR: [generic] Unable to download webpage: HTTP Error 404: Not Found",
            "ERROR: [generic] 'my private video' is not a valid URL",
            "ERROR: [youtube:tab] PLx: The playlist does not exist.",
            "ERROR: unable to download video data: HTTP Error 403: Forbidden",
        ] {
            assert_eq!(said(line), None, "{line}");
        }
    }

    /// Transclip doesn't sign in, so it doesn't pass on yt-dlp's advice to
    /// hand it your browser's cookies.
    #[test]
    fn what_yt_dlp_says_about_signing_in_is_left_out() {
        let stderr = b"ERROR: [youtube] abc123XYZ_0: Sign in to confirm you\xe2\x80\x99re not a bot. Use --cookies-from-browser or --cookies for the authentication. See  https://github.com/yt-dlp/yt-dlp/wiki/FAQ#how-do-i-pass-cookies-to-yt-dlp  for how to manually pass cookies\n";
        let got = last_lines(stderr);
        assert_eq!(
            got,
            "[youtube] abc123XYZ_0: Sign in to confirm you\u{2019}re not a bot."
        );
        assert!(!got.contains("cookies"), "{got}");
        assert_eq!(
            without_sign_in_advice("[x] 1: Login required. Use --username and --password"),
            "[x] 1: Login required."
        );
        assert_eq!(
            without_sign_in_advice("[x] 1: Something"),
            "[x] 1: Something"
        );
    }

    #[test]
    fn an_error_says_which_extractor_it_is_from() {
        assert_eq!(
            tagged("ERROR: [facebook:reel] 1: Gone: for good"),
            Some(("facebook:reel", "Gone: for good"))
        );
        assert_eq!(
            tagged("ERROR: [instagram] Something with no id"),
            Some(("instagram", "Something with no id"))
        );
        assert_eq!(tagged("ERROR: Unsupported URL: https://x"), None);
        assert_eq!(tagged("ERROR: [a b] c: d"), None);
    }

    /// Facebook names languages as places do ("en_US"), TikTok in three
    /// letters ("eng-US"), and comments drawn over a video aren't captions.
    #[test]
    fn picks_captions_however_a_site_names_their_languages() {
        assert_eq!(
            pick_caption_lang(&info(&["fr_FR", "en_US"], None), "en").as_deref(),
            Some("en_US")
        );
        assert_eq!(
            pick_caption_lang(&info(&["eng-US"], Some("eng-US")), "fr").as_deref(),
            Some("eng-US")
        );
        assert_eq!(
            pick_caption_lang(&info(&["spa-ES", "eng-US"], None), "en").as_deref(),
            Some("eng-US")
        );
        assert_eq!(pick_caption_lang(&info(&["danmaku"], None), "en"), None);
    }

    /// sd, when a Facebook video has no track of only sound good enough for
    /// speech and sd's own sound is: on the owner's Mac (18 December 2026)
    /// sd at 32 or 48 kbps lost 0-1.5% of hd's words, at 20 kbps 8-78%.
    #[test]
    fn facebooks_sd_is_taken_when_its_sound_will_do() {
        let format =
            |id: &str, vcodec: &str, acodec: &str, abr: Option<f64>, asr: Option<f64>| Format {
                format_id: Some(id.into()),
                url: Some(format!("https://video.example/{id}")),
                vcodec: Some(vcodec.into()),
                acodec: Some(acodec.into()),
                abr,
                asr,
            };
        let sd = || format("sd", "h264", "aac", None, None);
        let hd = || format("hd", "h264", "aac", None, None);
        let sounds = |kbps: f64, hz: u32| {
            move |url: &str| {
                assert_eq!(url, "https://video.example/sd");
                Some(Sound { kbps, hz })
            }
        };
        assert!(sd_will_do(&[hd(), sd()], sounds(47.968, 48_000)));
        assert!(sd_will_do(&[hd(), sd()], sounds(31.9, 44_100)));
        assert!(!sd_will_do(&[hd(), sd()], sounds(20.0, 48_000)));
        assert!(!sd_will_do(&[hd(), sd()], sounds(48.0, 8_000)));
        // Couldn't tell (no ffprobe, the link gone): as before.
        assert!(!sd_will_do(&[hd(), sd()], |_| None));
        assert!(!sd_will_do(&[hd()], sounds(48.0, 48_000)));
        // A track of only sound good enough, or not saying, is taken as
        // before, and sd isn't looked at.
        for good in [
            format("1a", "none", "mp4a.40.5", Some(49.0), Some(48_000.0)),
            format("1a", "none", "mp4a.40.5", None, None),
        ] {
            assert!(!sd_will_do(&[good, sd()], |_| panic!("looked")));
        }
        // One too poor for speech doesn't count.
        for poor in [
            format("1a", "none", "mp4a.40.5", Some(20.0), Some(48_000.0)),
            format("1a", "none", "mp4a.40.5", Some(48.0), Some(8_000.0)),
        ] {
            assert!(sd_will_do(&[poor, sd()], sounds(48.0, 48_000)));
        }
    }

    /// Facebook's titles as yt-dlp read them on 18 December 2026: how many
    /// watched and reacted first, and the Page's name last.
    #[test]
    fn facebooks_counts_and_page_name_are_not_the_title() {
        for (title, page, want) in [
            (
                "996K views · 38K reactions | 🥺❤️ #usareels #reflection | Reflections on the road",
                Some("Reflections on the road"),
                "🥺❤️ #usareels #reflection",
            ),
            (
                "9.9K views · 339 reactions | When your trying to help | Beast Camp Training",
                Some("Beast Camp Training"),
                "When your trying to help",
            ),
            (
                "4.8K reactions · 1K shares | Free community college | The Obama White House",
                Some("The Obama White House"),
                "Free community college",
            ),
            (
                "26K views · 1.2K reactions | The Boys on Reels",
                Some("The Boys"),
                "The Boys on Reels",
            ),
            (
                "119 reactions · 1.4K shares | Asif Nawab Butt on Reels",
                None,
                "Asif Nawab Butt on Reels",
            ),
            (
                "1 view · 1 reaction · 2 comments | A title | Someone else",
                Some("Me"),
                "A title | Someone else",
            ),
            ("1,234 plays | A title", None, "A title"),
            ("1.2M views | A | B | Page", Some("Page"), "A | B"),
        ] {
            assert_eq!(facebook_title(title, page), want, "{title}");
        }
        // Not counts, or nothing after them: left as it is.
        for title in [
            "Holocaust survivor becomes US citizen",
            "Top 10 views | Paris",
            "10 views of Paris | Travel",
            "996K views · 38K reactions",
            "996K views · 38K reactions | ",
            "views | A title",
            "K views | A title",
            "Red | Blue | Page",
            // Nothing left once the counts and the Page are off (the review).
            "1K views |  | Page",
        ] {
            assert_eq!(facebook_title(title, Some("Page")), title);
        }
    }

    /// The fresh review: a format's address is from the internet, and ffprobe,
    /// unlike yt-dlp, would read a local file ("file:", "concat:") or take
    /// one starting with "-" for an option. Only https is looked at.
    #[test]
    fn only_an_https_address_is_probed() {
        for url in [
            "file:///etc/passwd",
            "concat:/etc/passwd|/etc/hosts",
            "-version",
            "http://video.example/sd.mp4",
            "/etc/passwd",
        ] {
            assert!(!may_probe(url), "{url}");
        }
        assert!(may_probe(
            "https://video-iad3-1.xx.fbcdn.net/v/t42/sd.mp4?oh=1"
        ));
    }

    /// Only YouTube marks the speaker's own with "-orig": another site's
    /// automatic transcript is picked as its captions are.
    #[test]
    fn picks_another_sites_automatic_transcript_as_captions_are() {
        let facebook = site(Platform::Facebook);
        assert_eq!(
            pick_auto_caption_lang(&auto_in(&["en_US", "es_LA"], Some("en")), "en", &facebook)
                .as_deref(),
            Some("en_US")
        );
        assert_eq!(
            pick_auto_caption_lang(&auto_in(&["es_LA"], Some("es")), "en", &facebook).as_deref(),
            Some("es_LA")
        );
        assert_eq!(
            pick_auto_caption_lang(&auto(&["de_DE", "fr_FR"]), "en", &facebook),
            None
        );
        let other = Site::Other("example.com".into());
        assert_eq!(
            pick_auto_caption_lang(&auto(&["en", "en-orig"]), "en", &other).as_deref(),
            Some("en")
        );
        assert_eq!(
            pick_auto_caption_lang(&auto(&["de_DE"]), "fr", &other),
            None
        );
    }

    /// Facebook makes its automatic transcript from what's said, so a lone
    /// one is in the video's own language, as YouTube's "-orig" is, though
    /// Facebook doesn't say which that is. A Vietnamese video (seen 18
    /// December 2026) went to this Mac's model, which only knows English,
    /// and "No speech found" came back.
    #[test]
    fn facebooks_lone_automatic_transcript_is_in_the_videos_own_language() {
        let facebook = site(Platform::Facebook);
        assert_eq!(
            pick_auto_caption_lang(&auto(&["vi_VN"]), "en", &facebook).as_deref(),
            Some("vi_VN")
        );
        assert_eq!(
            pick_auto_caption_lang(&auto(&["de_DE"]), "fr", &facebook).as_deref(),
            Some("de_DE")
        );
    }

    #[test]
    fn captions_are_asked_for_as_each_site_has_them() {
        assert_eq!(Captions::for_site(&youtube()), Captions::Json3);
        assert_eq!(Captions::for_site(&site(Platform::TikTok)), Captions::Text);
        assert!(Captions::Json3.readable("captions.en.json3"));
        assert!(!Captions::Json3.readable("captions.en.vtt"));
        for name in ["captions.en.vtt", "captions.eng-US.srt"] {
            assert!(Captions::Text.readable(name), "{name}");
        }
        assert!(!Captions::Text.readable("captions.en.ttml"));
        assert!(nothing_saved(&Captions::Text.none_saved("captions were")));
        assert!(nothing_saved(&Captions::Json3.none_saved("captions were")));
    }

    /// YouTube's stays as it was; Facebook's comes from listening to real
    /// videos' streams (see `audio_choice`).
    #[test]
    fn the_sound_is_chosen_as_each_site_has_it() {
        assert_eq!(audio_choice(&youtube()), ("ba/b", "lang,acodec:opus,+abr"));
        assert_eq!(
            audio_choice(&site(Platform::Facebook)),
            (
                "ba[asr>=?16000][abr>=?32]/hd/b/ba",
                "lang,acodec:opus,+abr:48,+res,+size"
            )
        );
        // Sites not enabled on this branch keep what they had.
        for other in [site(Platform::TikTok), Site::Other("example.com".into())] {
            assert_eq!(
                audio_choice(&other),
                ("ba/b", "lang,acodec:opus,+abr,+res,+size")
            );
        }
    }

    /// Seen on 27 December 2026: a sound file for most episodes, and for one
    /// with video a list of the versions there are, by six hosts. What Apple
    /// serves that way itself is for a show's subscribers.
    #[test]
    fn an_episodes_sound_is_a_file_a_stream_or_for_subscribers() {
        let stream = |address: &str| EpisodeSound::Stream(address.to_string());
        for (answer, sound) in [
            (
                r#"{"url":"https://audio.example/e.mp3?x=.m3u8"}"#,
                EpisodeSound::File,
            ),
            // Only Apple's streams: a file is as it was.
            (
                r#"{"url":"https://podcasts.apple.com/e.mp3"}"#,
                EpisodeSound::File,
            ),
            (
                r#"{"url":"https://hls.example/a/master.m3u8"}"#,
                stream("https://hls.example/a/master.m3u8"),
            ),
            (
                r#"{"url":"https://hls.example/a/Master.M3U8?k=1#x","formats":[]}"#,
                stream("https://hls.example/a/Master.M3U8?k=1#x"),
            ),
            (
                r#"{"url":"https://play.itunes.apple.com/hls/playlist.m3u8?a=1"}"#,
                EpisodeSound::ForSubscribers,
            ),
            (
                r#"{"url":"https://x@PLAY.itunes.apple.com.:443/p.m3u8"}"#,
                EpisodeSound::ForSubscribers,
            ),
            (
                r#"{"url":"https://notapple.com/p.m3u8"}"#,
                stream("https://notapple.com/p.m3u8"),
            ),
            // A yt-dlp that has read the list itself says where that was.
            (
                r#"{"url":"https://hls.example/7.m3u8","formats":[{"url":"https://hls.example/7.m3u8","manifest_url":"https://hls.example/master.m3u8"},{"url":"https://hls.example/1.m3u8","manifest_url":"https://hls.example/master.m3u8"}]}"#,
                stream("https://hls.example/master.m3u8"),
            ),
            (
                r#"{"formats":[{"url":"https://cdn.example/7.mp4","manifest_url":"https://play.itunes.apple.com/p.m3u8"},{"url":3}]}"#,
                EpisodeSound::ForSubscribers,
            ),
            // Nothing that isn't one web address goes in a list of them.
            (
                r#"{"url":"https://hls.example/a.m3u8\nhttps://other.example/b.m3u8"}"#,
                EpisodeSound::File,
            ),
            (r#"{"url":"file:///etc/a.m3u8"}"#, EpisodeSound::File),
            (
                r#"{"url":["https://hls.example/a.m3u8"]}"#,
                EpisodeSound::File,
            ),
            (r#"{"url":null,"formats":"none"}"#, EpisodeSound::File),
            ("{}", EpisodeSound::File),
            ("[]", EpisodeSound::File),
            ("not JSON", EpisodeSound::File),
        ] {
            assert_eq!(episode_sound(answer.as_bytes()), sound, "{answer}");
        }
    }

    #[test]
    fn when_an_episode_came_out_and_where_its_sound_is_are_read_loosely() {
        let address = Some("https://a.example/e.mp3".to_string());
        for (answer, read) in [
            (
                r#"{"timestamp":1797321600,"url":"https://a.example/e.mp3"}"#,
                (Some(1797321600), address.clone()),
            ),
            (
                r#"{"timestamp":1797321600.0,"url":3}"#,
                (Some(1797321600), None),
            ),
            (
                r#"{"timestamp":"soon","url":"https://a.example/e.mp3"}"#,
                (None, address),
            ),
            ("{}", (None, None)),
            ("not JSON", (None, None)),
        ] {
            assert_eq!(released_and_address(answer.as_bytes()), read, "{answer}");
        }
    }

    /// yt-dlp counts a stream's pieces as they come, unless it left them to
    /// ffmpeg, which goes past any it can't open.
    #[test]
    fn every_piece_of_a_stream_has_to_come() {
        assert!(all_came(Some((7.0, 7.0))));
        assert!(all_came(Some((8.0, 7.0))));
        assert!(!all_came(Some((6.0, 7.0))));
        assert!(!all_came(None));
    }

    /// What yt-dlp 2026.12.12 said on the owner's Mac (27 December 2026) of
    /// streams made to go wrong.
    #[test]
    fn says_plainly_what_is_wrong_with_an_episodes_stream() {
        let part = |why: &str| {
            Some(format!(
                "Part of that episode's sound couldn't be downloaded{why}, so it wasn't transcribed. Try again later."
            ))
        };
        for (said, answer) in [
            (
                "ERROR: [download] Got error: HTTP Error 404: Not Found. Giving up after 10 retries\nERROR: fragment 5 not found, unable to continue\n",
                part(" (HTTP Error 404)"),
            ),
            (
                "ERROR: [download] Got error: HTTP Error 403: Forbidden. Giving up after 10 retries\n",
                part(" (HTTP Error 403)"),
            ),
            (
                "ERROR: [download] Got error: The read operation timed out. Giving up after 10 retries\n",
                part(""),
            ),
            (
                "ERROR: [generic] master: Requested format is not available. Use --list-formats for a list of available formats\n",
                Some("That podcast doesn't give the episode's sound on its own, and Transclip doesn't download video.".into()),
            ),
            (
                "ERROR: [generic] master: Unable to download webpage: HTTP Error 403: Forbidden (caused by <HTTPError 403: Forbidden>)\n",
                None,
            ),
        ] {
            assert_eq!(stream_answer(said), answer, "{said}");
        }
    }

    #[test]
    fn a_videos_id_can_be_text_or_a_number() {
        let read = |json: &str| serde_json::from_str::<VideoInfo>(json).unwrap().id();
        assert_eq!(
            read(r#"{"id":"abc123XYZ_0"}"#).as_deref(),
            Some("abc123XYZ_0")
        );
        assert_eq!(read(r#"{"id":76979871}"#).as_deref(), Some("76979871"));
        assert_eq!(read(r#"{"id":null}"#), None);
        assert_eq!(read(r#"{}"#), None);
    }
}
