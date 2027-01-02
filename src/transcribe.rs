//! Local transcription with NVIDIA parakeet-unified-en-0.6b (English,
//! int8) through parakeet-rs. Picked after testing it against Parakeet
//! v2/v3, Cohere Transcribe and Qwen3-ASR on this Mac: most accurate,
//! fastest, and no dropped passages.

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use parakeet_rs::{ParakeetUnified, TimedToken, TimestampMode, Transcriber};

use crate::progress::{MUTED, RESET};
use crate::show::{Show, Stage};
use crate::text::{Timed, ends_sentence};

/// How big the model's files are in all (663,349,302 bytes), for the live
/// screen.
const MODEL_MB: f64 = 663.0;

pub const MODEL: &str = "parakeet-unified-en-0.6b-int8";
/// When transcribing here is spoken of: before it, during it or after.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tense {
    Ahead,
    Now,
    Done,
}

/// What transcribing on this computer is called, on every screen.
pub fn locally(tense: Tense) -> &'static str {
    match tense {
        Tense::Ahead => "Transcribe locally with Parakeet",
        Tense::Now => "Transcribing locally with Parakeet",
        Tense::Done => "Transcribed locally by Parakeet",
    }
}

/// The same, for a transcript in the history, by the speech model that made
/// it: any but Parakeet by the name it was saved under.
pub fn made_locally(model: Option<&str>) -> String {
    if let Some(who) = model.and_then(crate::scribe::who) {
        return format!("{ONLINE}{who}");
    }
    if let Some(files) = model.and_then(joined) {
        return format!("{TOGETHER}{files} files");
    }
    match model {
        Some(other) if !other.starts_with("parakeet") => {
            format!("{BY}{}", crate::text::strip_controls(other))
        }
        _ => locally(Tense::Done).to_string(),
    }
}

/// How `made_locally` starts, before the model.
const BY: &str = "Transcribed locally by ";
/// The same, for one that wasn't made on this computer.
const ONLINE: &str = "Transcribed by ";
/// The same, for one that's made of others.
const TOGETHER: &str = "Put together from ";
/// How a History row's model starts then, before how many files.
const JOINED: &str = "joined/";

/// What History keeps as the model of one put together from so many files.
pub fn joined_model(files: usize) -> String {
    format!("{JOINED}{files}")
}

/// How many files one was put together from, if it was.
pub fn joined(model: &str) -> Option<usize> {
    model.strip_prefix(JOINED)?.parse().ok()
}

/// Just the model, of what `made_locally` says, for where there's little room.
/// Anything else is as it was.
pub fn just_the_model(made: &str) -> &str {
    made.strip_prefix(BY)
        .or_else(|| made.strip_prefix(ONLINE))
        .or_else(|| made.strip_prefix(TOGETHER))
        .unwrap_or(made)
}

/// The model's repo at a fixed commit, so the files can't change under us.
const BASE_URL: &str = "https://huggingface.co/bobNight/parakeet-unified-en-0.6b-onnx/resolve/09e9060322d99c5f070010724786e6ee090fd51d";
/// (file in the repo, name parakeet-rs looks for, SHA-256 at that commit).
/// The encoder's weights keep their original name because the encoder file
/// refers to them by it. Each download is checked before it's used.
const FILES: [(&str, &str, &str); 5] = [
    (
        "tokenizer.model",
        "tokenizer.model",
        "07d4e5a63840a53ab2d4d106d2874768143fb3fbdd47938b3910d2da05bfb0a9",
    ),
    (
        "vocab.txt",
        "vocab.txt",
        "ae61c9b743cb47c04ce6fb130444210646ed0f40c953c77ee1855185960af94f",
    ),
    (
        "decoder_joint.int8.onnx",
        "decoder_joint.onnx",
        "7f76ad5f35035f25630075699c6c942a2c0c05ff42cb398f966f3c256d148e1e",
    ),
    (
        "encoder.int8.onnx.data",
        "encoder.int8.onnx.data",
        "3d54dd04646c15677bd2844a84df3770b12cc1ce183481f7b6e0def31c92114a",
    ),
    (
        "encoder.int8.onnx",
        "encoder.onnx",
        "c81adfab77634e00c1668a221a14f244c5fb3409e7c14eeebaf6ac963425910f",
    ),
];
const SR: usize = 16_000;
/// Pieces aim for this length, cut at the quietest moment within `WINDOW`.
const TARGET: usize = 30 * SR;
const WINDOW: usize = 5 * SR / 2;
const FRAME: usize = 480; // 30 ms
/// Less sound than this isn't worth transcribing.
const TOO_SHORT: usize = SR / 4;
/// No piece `run` cuts is shorter than this, in seconds, except the last.
pub const SHORTEST_PIECE_SECS: f64 = (TARGET - WINDOW - FRAME) as f64 / SR as f64;

/// ~/Library/Application Support/transclip on a Mac; on Windows
/// AppData\Local\transclip, not AppData\Roaming, which some workplaces copy
/// to every computer you sign in to: no place for 650 MB.
///
/// `TRANSCLIP_FOLDER` is used in its place, to try a version out on a copy of
/// what's kept.
pub fn app_dir() -> Result<PathBuf> {
    if let Some(folder) = std::env::var_os("TRANSCLIP_FOLDER").map(PathBuf::from)
        && folder.is_absolute()
    {
        return Ok(folder);
    }
    let base =
        dirs::data_local_dir().ok_or_else(|| anyhow!("couldn't find the app data folder"))?;
    Ok(base.join("transclip"))
}

/// The models folder inside `app_dir`. On Windows that folder also holds the
/// cache (`dirs::cache_dir` is AppData\Local there too), so deleting the model
/// deletes this folder, not the whole of `app_dir`.
fn models_dir() -> Result<PathBuf> {
    Ok(app_dir()?.join("models"))
}

/// ~/Library/Application Support/transclip/models/parakeet-unified-en-0.6b-int8
pub fn model_dir() -> Result<PathBuf> {
    Ok(models_dir()?.join(MODEL))
}

/// The models older versions downloaded, under "yt-transcribe/models": the
/// first, then this one (from the git history).
const OLD_MODELS: [&str; 2] = ["parakeet-tdt-0.6b-v3-int8", MODEL];

/// Before the rename the model lived under "yt-transcribe", on a Mac (the
/// only place it ran then). Move it across rather than download 650 MB again.
fn move_old_model(dir: &Path, show: &Show) {
    if !cfg!(target_os = "macos") {
        return;
    }
    let Some(base) = dirs::data_local_dir() else {
        return;
    };
    let old_app = base.join("yt-transcribe");
    let old = old_app.join("models").join(MODEL);
    if dir.exists() || !old.is_dir() {
        return;
    }
    let moved = dir
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::rename(&old, dir));
    match moved {
        Ok(()) => {
            // Tidy up the old folders if they're now empty.
            let _ = std::fs::remove_dir(old_app.join("models"));
            let _ = std::fs::remove_dir(&old_app);
        }
        Err(e) => show.note(&format!(
            "Couldn't move the speech model from {} ({e}), so it will download again. You can delete that old folder afterwards.",
            old_app.display()
        )),
    }
}

/// Delete the downloaded model (and anything left from before the rename).
/// Returns how many bytes were freed.
pub fn delete_model() -> Result<u64> {
    let mut freed = 0;
    // If the app's folder is itself a link, only the link goes, as before:
    // unless the history or what's chosen in Options is in there, which would
    // go out of reach with it.
    let app = app_dir()?;
    let app_is_link = std::fs::symlink_metadata(&app).is_ok_and(|m| m.file_type().is_symlink());
    // (One that can't be seen might be, on a disk that isn't there now, say.)
    let unseen = app_is_link && !app.exists();
    let there = |file: Option<PathBuf>| file.is_some_and(|f| f.try_exists().unwrap_or(true));
    let kept_there = unseen || there(crate::history::path()) || there(crate::icons::path());
    let mut dirs_to_go = vec![if app_is_link && !kept_there {
        app.clone()
    } else {
        models_dir()?
    }];
    // The models from before the rename, which only ever existed on a Mac:
    // elsewhere a folder of that name would be another program's. Only the
    // models: anything else in that folder isn't Transclip's (audit C3). Not
    // if the app's folder is in it, by a link: then only the link goes.
    let old = dirs::data_local_dir()
        .filter(|_| cfg!(target_os = "macos"))
        .map(|base| base.join("yt-transcribe"))
        .filter(|old| {
            let holds_app = app
                .canonicalize()
                .ok()
                .zip(old.canonicalize().ok())
                .is_some_and(|(app, old)| app.starts_with(old));
            !holds_app
        });
    if let Some(old) = &old {
        let is_link =
            |p: &Path| std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink());
        let models = old.join("models");
        // A link on the way goes, not what it points to, as for the others.
        if is_link(old) {
            dirs_to_go.push(old.clone());
        } else if is_link(&models) {
            dirs_to_go.push(models);
        } else {
            dirs_to_go.extend(OLD_MODELS.iter().map(|m| models.join(m)));
        }
    }
    for dir in dirs_to_go {
        let Ok(meta) = std::fs::symlink_metadata(&dir) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            // Only the link is removed; the files it points to stay put.
            // A link to a folder on Windows (a junction, say) goes with
            // remove_dir; elsewhere a link is a file.
            std::fs::remove_file(&dir)
                .or_else(|_| std::fs::remove_dir(&dir))
                .with_context(|| format!("couldn't remove the link {}", dir.display()))?;
            eprintln!(
                "{MUTED}•{RESET} {} was a link to another folder. The link is gone, but the files it pointed to were left alone.",
                dir.display()
            );
            continue;
        }
        freed += folder_size(&dir);
        std::fs::remove_dir_all(&dir)
            .with_context(|| format!("couldn't delete {}", dir.display()))?;
    }
    // The old folders, if that leaves them empty.
    if let Some(old) = &old {
        let _ = std::fs::remove_dir(old.join("models"));
        let _ = std::fs::remove_dir(old);
    }
    // The app's own folder too, if that leaves it empty (on a Mac it does
    // unless History or what's chosen in Options is kept there). It isn't
    // empty on Windows while the cache is in it.
    // (Not a link to it, which Windows removes whatever it points to.)
    if !app_is_link {
        let _ = std::fs::remove_dir(app_dir()?);
    }
    Ok(freed)
}

fn folder_size(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => folder_size(&e.path()),
            Ok(_) => e.metadata().map(|m| m.len()).unwrap_or(0),
            Err(_) => 0,
        })
        .sum()
}

/// Every model file is in `dir`.
fn complete(dir: &Path) -> bool {
    FILES.iter().all(|(_, local, _)| dir.join(local).is_file())
}

/// Where an installer put the model, when every file is there: a `models`
/// folder beside the program (the Windows installer), or Homebrew's
/// `share/transclip/models` (the program is in `bin`, beside `share`).
fn installed_model_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    // Homebrew links bin/transclip from inside the Cellar, so follow that to
    // the real program. Not on Windows, where canonicalize gives a \\?\ path
    // the speech library has no need of.
    #[cfg(not(windows))]
    let exe = exe.canonicalize().ok()?;
    installed_model_beside(&exe)
}

fn installed_model_beside(exe: &Path) -> Option<PathBuf> {
    let bin = exe.parent()?;
    let mut places = vec![bin.join("models")];
    if let Some(prefix) = bin.parent() {
        places.push(prefix.join("share").join("transclip").join("models"));
    }
    places
        .into_iter()
        .map(|d| d.join(MODEL))
        .find(|d| complete(d))
}

/// Whether the model came with Transclip, put in place by its installer.
pub fn model_installed() -> bool {
    installed_model_dir().is_some()
}

/// The model's size in bytes, and whether it came with Transclip; None if
/// it hasn't been downloaded.
pub fn model_size() -> Option<(u64, bool)> {
    if let Some(dir) = installed_model_dir() {
        return Some((folder_size(&dir), true));
    }
    let dir = model_dir().ok()?;
    complete(&dir).then(|| (folder_size(&dir), false))
}

/// Whether the model still has to be downloaded (the first time).
pub fn model_missing() -> bool {
    installed_model_dir().is_none() && model_dir().map_or(true, |dir| !complete(&dir))
}

/// The model to use: the one that came with Transclip, or else the one
/// downloaded here, downloading any missing files (one time, about 650 MB).
pub fn ensure_model(show: &Show) -> Result<PathBuf> {
    if let Some(dir) = installed_model_dir() {
        return Ok(dir);
    }
    let dir = model_dir()?;
    move_old_model(&dir, show);
    if complete(&dir) {
        // It was there after all (moved across from the old folder, or
        // another run got it first), so the live screen's step is done.
        show.finish(Stage::Model, None, "");
        return Ok(dir);
    }
    show.start(
        Stage::Model,
        "First run: downloading NVIDIA's speech model (about 650 MB, once only)",
    );
    let have = download_model(&dir, show)?;
    show.finish(Stage::Model, None, &format!("{:.0} MB", have as f64 / 1e6));
    Ok(dir)
}

/// For installers (`--fetch-model-into`): download the model into its own
/// folder inside `models`, where `installed_model_dir` finds it. Files
/// already there are kept, so running it again after a failure only fetches
/// what's left.
pub fn fetch_model_into(models: &Path) -> Result<()> {
    let dir = models.join(MODEL);
    if complete(&dir) {
        return Ok(());
    }
    std::fs::create_dir_all(&dir)?;
    // For the installer's progress bar: Windows doesn't update the size a
    // folder lists for a file still being written, so the MB that have
    // arrived are written here twice a second. Deleted at the end.
    let note = models.join("download-progress");
    crate::cleanup::register(&note);
    let done = AtomicBool::new(false);
    let got = std::thread::scope(|s| {
        s.spawn(|| {
            // Not once stopping has begun: it would come back after being
            // deleted.
            while !done.load(Ordering::Relaxed) && !crate::cleanup::stopping() {
                let _ = std::fs::write(&note, (bytes_in(&dir) / 1_000_000).to_string());
                std::thread::sleep(Duration::from_millis(500));
            }
        });
        // Stop the note's thread however this ends, a panic included, or the
        // scope would wait for it for ever (and so would the installer).
        struct Stop<'a>(&'a AtomicBool);
        impl Drop for Stop<'_> {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Relaxed);
            }
        }
        let _stop = Stop(&done);
        let show = Show::lines();
        show.start(
            Stage::Model,
            "Downloading NVIDIA's speech model (about 650 MB)",
        );
        download_model(&dir, &show)
    });
    crate::cleanup::unregister(&note);
    let _ = std::fs::remove_file(&note);
    let have = got?;
    eprintln!(
        "{MUTED}•{RESET} Speech model ready ({:.0} MB)",
        have as f64 / 1e6
    );
    Ok(())
}

/// The bytes in `dir`'s files so far, half-downloaded ones included. Each
/// file's own size (`metadata` opens it), not the folder's listing, which
/// Windows doesn't update while a file is being written.
fn bytes_in(dir: &Path) -> u64 {
    std::fs::read_dir(dir).map_or(0, |entries| {
        entries
            .flatten()
            .filter_map(|e| std::fs::metadata(e.path()).ok())
            .filter(|m| m.is_file())
            .map(|m| m.len())
            .sum()
    })
}

/// Download the model files missing from `dir`. Returns the model's size.
fn download_model(dir: &Path, show: &Show) -> Result<u64> {
    std::fs::create_dir_all(dir)?;
    let missing: Vec<(&str, &str, &str)> = FILES
        .iter()
        .copied()
        .filter(|(_, local, _)| !dir.join(local).is_file())
        .collect();
    // Bytes of the model on disk so far, for the live screen. Only files
    // that aren't about to be downloaded, in case another run has just put
    // one of those in place.
    let mut have: u64 = FILES
        .iter()
        .filter(|(_, local, _)| !missing.iter().any(|(_, m, _)| m == local))
        .filter_map(|(_, local, _)| std::fs::metadata(dir.join(local)).ok())
        .map(|m| m.len())
        .sum();
    for (remote, local, sha256) in missing {
        // A staging file of its own for each run, so two runs downloading at
        // once can't overwrite each other's file before it's moved into
        // place. It's deleted on any error (TempPath) or interruption.
        crate::cleanup::wait_if_stopping();
        show.carry_on()?;
        let prefix = format!(".{local}.");
        let part = tempfile::Builder::new()
            .prefix(&prefix)
            .suffix(".part")
            .tempfile_in(dir)?
            .into_temp_path();
        crate::cleanup::register(&part);
        let url = format!("{BASE_URL}/{remote}");
        let got = download_checked(&url, remote, &part, sha256, show, have);
        // If it was stopped, leave the file to that, which tries again if
        // Windows won't delete it at first.
        crate::cleanup::wait_if_stopping();
        if got.is_err() {
            crate::cleanup::discard(&part);
        }
        got?;
        crate::cleanup::unregister(&part);
        have += std::fs::metadata(&part).map_or(0, |m| m.len());
        // On failure the error is the io::Error alone, so the staging file
        // is dropped (and deleted) here rather than outliving the run.
        part.persist(dir.join(local))
            .map_err(|e| anyhow!(e.error).context(format!("couldn't put {local} in place")))?;
    }
    Ok(have)
}

/// After the connection drops, how long to wait before carrying on, try by
/// try: about a minute and a half in all. A connection gone for longer than
/// that is given up on, and the half-downloaded file deleted as always. A
/// try that got further than the last starts the waits again, so a flaky
/// connection that keeps getting somewhere gets there.
const RETRY_WAITS: [u64; 6] = if cfg!(test) {
    [0; 6]
} else {
    [2, 5, 10, 15, 25, 30]
};

/// How one try with curl ended.
enum Try {
    Done,
    /// The connection dropped or stalled: worth carrying on.
    Dropped(String),
    /// The server won't send part of a file, so it has to start again.
    NoRanges(String),
    /// Anything else (the file is gone from the server, say): give up.
    Failed(String),
}

/// Download one model file into `part`, checking it against its fingerprint.
/// If the connection drops, wait a little and carry on from where it got to,
/// for about a minute and a half. A file pieced together like that that
/// doesn't match is downloaded once more from the start before giving up.
pub(crate) fn download_checked(
    url: &str,
    remote: &str,
    part: &Path,
    sha256: &str,
    show: &Show,
    before: u64,
) -> Result<()> {
    let mut waits = RETRY_WAITS.iter();
    let mut carried_on = false;
    let mut started_again = false;
    let mut no_ranges = false;
    let mut furthest = 0;
    loop {
        show.carry_on()?;
        let got_to = part_len(part);
        if got_to > 0 {
            carried_on = true;
        }
        if got_to > furthest {
            furthest = got_to;
            waits = RETRY_WAITS.iter();
        }
        let why = match curl_once(url, part, show, before)? {
            Try::Done => {
                if file_sha256(part)? == sha256 {
                    return Ok(());
                }
                if carried_on && !started_again {
                    started_again = true;
                    std::fs::File::create(part)?;
                    furthest = 0;
                    continue;
                }
                bail!(
                    "The model file {remote} didn't match its expected fingerprint, so it wasn't used. Try again later."
                );
            }
            Try::Failed(why) => bail!("Couldn't download the model file {remote}{why}"),
            Try::NoRanges(why) => {
                std::fs::File::create(part)?;
                // Only the first time: with a server that never sends part
                // of a file and keeps dropping, every fresh start would
                // count as getting further, for ever.
                if !no_ranges {
                    no_ranges = true;
                    furthest = 0;
                }
                why
            }
            Try::Dropped(why) => {
                // curl can stop with the whole file already written.
                if part_len(part) > 0 && file_sha256(part)? == sha256 {
                    return Ok(());
                }
                why
            }
        };
        let Some(&secs) = waits.next() else {
            bail!("Couldn't download the model file {remote}: the connection kept dropping{why}");
        };
        match show {
            Show::Lines(_) => {
                show.note(&format!("The connection dropped. Carrying on in {secs} s…"))
            }
            Show::Live(_) => show.progress(Stage::Model, None, "connection dropped, carrying on…"),
        }
        show.wait(Duration::from_secs(secs))?;
    }
}

fn part_len(part: &Path) -> u64 {
    std::fs::metadata(part).map_or(0, |m| m.len())
}

/// One try with curl, carrying on from the end of `part` if it has anything
/// in it. In lines, curl draws its own bar, on a terminal. On the live screen
/// it keeps quiet, and the size downloaded so far is shown instead; `before` is how
/// much of the model was already on disk.
fn curl_once(url: &str, part: &Path, show: &Show, before: u64) -> Result<Try> {
    let live = matches!(show, Show::Live(_));
    let mut curl = crate::program::command("curl").context("couldn't find curl")?;
    // -C -: carry on from the end of the file. A connection that hangs
    // (under 1 kB/s for a minute) counts as dropped too.
    curl.args(["-L", "--fail", "-C", "-", "--connect-timeout", "30"])
        .args(["--speed-limit", "1000", "--speed-time", "60"])
        // The HTTP status, on stdout (the file goes to -o), so a busy server
        // (503, say) can be told from a missing file (404).
        .args(["--write-out", "%{http_code}"]);
    if live {
        // Nothing on the screen, but keep curl's reason if it fails.
        curl.args(["--silent", "--show-error"])
            .stderr(Stdio::piped());
    } else if std::io::stderr().is_terminal() {
        curl.arg("--progress-bar").stderr(Stdio::inherit());
    } else {
        // No moving bar in a file or a pipe, but still what went wrong.
        curl.args(["--silent", "--show-error"])
            .stderr(Stdio::inherit());
    }
    curl.arg("-o").arg(part).arg(url);
    let done = AtomicBool::new(false);
    let out = std::thread::scope(|s| {
        if live {
            // If no thread can be started, the screen just shows no size.
            let _ = std::thread::Builder::new().spawn_scoped(s, || {
                while !done.load(Ordering::Relaxed) {
                    let now = before + part_len(part);
                    let mb = now as f64 / 1e6;
                    show.progress(
                        Stage::Model,
                        Some((mb / MODEL_MB).min(0.99)),
                        &format!("{mb:.0}/{MODEL_MB:.0} MB"),
                    );
                    std::thread::sleep(Duration::from_millis(250));
                }
            });
        }
        // In lines curl's stderr is the terminal, so this is empty.
        let out = curl.output();
        done.store(true, Ordering::Relaxed);
        out
    })
    .context("couldn't run curl")?;
    if out.status.success() {
        return Ok(Try::Done);
    }
    // curl can repeat a server's words (where it was sent on to, say).
    let why = match crate::text::strip_controls(String::from_utf8_lossy(&out.stderr).trim()) {
        why if why.is_empty() => String::new(),
        why => format!(" ({why})"),
    };
    let http: u16 = String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse()
        .unwrap_or(0);
    Ok(match out.status.code() {
        // The server was busy or asked us to slow down: worth carrying on.
        Some(22) if http == 408 || http == 429 || http >= 500 => Try::Dropped(why),
        Some(code) => match curl_failure(code) {
            Failure::Dropped => Try::Dropped(why),
            Failure::NoRanges => Try::NoRanges(why),
            Failure::Other => Try::Failed(why),
        },
        // Stopped by a signal: Ctrl-C, which is stopping the whole run.
        None => Try::Failed(why),
    })
}

#[derive(Debug, PartialEq)]
enum Failure {
    Dropped,
    NoRanges,
    Other,
}

/// What a curl exit code means for carrying on.
/// <https://curl.se/docs/manpage.html#EXIT>
fn curl_failure(code: i32) -> Failure {
    match code {
        // Couldn't resolve the proxy or host, couldn't connect, HTTP/2
        // trouble, a transfer cut short, too slow or timed out, the secure
        // connection failing to start, an empty reply, sending or receiving
        // failing, an HTTP/2 stream error.
        5 | 6 | 7 | 16 | 18 | 28 | 35 | 52 | 55 | 56 | 92 => Failure::Dropped,
        // The server doesn't do byte ranges, so carrying on is impossible.
        33 => Failure::NoRanges,
        _ => Failure::Other,
    }
}

pub(crate) fn sha256_of(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(bytes);
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn file_sha256(path: &Path) -> Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// The model only hears what ffmpeg has converted (see `to_wav16k`), so
/// whether it's there is known before the model and the audio are
/// downloaded, not after (audit C13).
pub fn ffmpeg_there() -> Result<()> {
    if crate::program::on_path("ffmpeg") {
        Ok(())
    } else {
        Err(no_ffmpeg())
    }
}

fn no_ffmpeg() -> anyhow::Error {
    anyhow!("ffmpeg isn't on your PATH")
}

/// Convert any audio file to the 16 kHz mono 16-bit WAV the model needs.
pub fn to_wav16k(input: &Path, output: &Path) -> Result<()> {
    to_16k(input, output, "pcm_s16le")
}

/// The same sound in about half the room, with none of it lost, to be sent.
pub fn to_flac16k(input: &Path, output: &Path) -> Result<()> {
    to_16k(input, output, "flac")
}

fn to_16k(input: &Path, output: &Path, codec: &str) -> Result<()> {
    let before = std::fs::metadata(input).map(|m| m.len()).ok();
    let out = crate::program::command("ffmpeg")
        .and_then(|mut ffmpeg| {
            ffmpeg
                .args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y", "-i"])
                .arg(input)
                // Quiet where there's a gap, or before it starts, so that what's
                // said is when it's said.
                .args(["-vn", "-af", "aresample=async=1:first_pts=0"])
                // Only the sound: not what the file says of itself, such as its
                // name, a link, or where it was filmed. It may be sent.
                .args(["-map_metadata", "-1", "-map_metadata:s:a", "-1"])
                .args(["-map_chapters", "-1"])
                .args(["-ar", "16000", "-ac", "1", "-c:a", codec])
                .arg(output)
                .output()
        })
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                no_ffmpeg()
            } else {
                e.into()
            }
        })?;
    // If it was stopped, go no further (audit B1).
    crate::cleanup::after_helper(out.status, false);
    // Half of it isn't transcribed as if it were all of it, or paid for.
    let same = std::fs::metadata(input).is_ok_and(|m| before.is_some_and(|b| b == m.len()));
    if out.status.success()
        && (!same || crate::media::went_away(&String::from_utf8_lossy(&out.stderr)))
    {
        return Err(crate::plain(crate::text::capital(crate::media::WENT)));
    }
    if !out.status.success() {
        // Pictures and no sound at all, as some Reels are: there was nothing
        // for ffmpeg to convert. Said as what came, as yt-dlp could also
        // have found no sound for a video that has some.
        if String::from_utf8_lossy(&out.stderr).contains("does not contain any stream") {
            return Err(crate::plain(
                "No sound came with that video, so there's nothing to transcribe.",
            ));
        }
        bail!(
            "ffmpeg couldn't convert the audio: {}",
            // It repeats any address it finds in a file.
            crate::links::only_sites(&crate::text::strip_controls(
                String::from_utf8_lossy(&out.stderr).trim()
            ))
        );
    }
    Ok(())
}

/// Read a 16 kHz mono 16-bit WAV as samples between -1 and 1.
pub fn read_wav(path: &Path) -> Result<Vec<f32>> {
    let mut reader = hound::WavReader::open(path).context("couldn't open the converted audio")?;
    reader
        .samples::<i16>()
        .map(|s| s.map(|v| v as f32 / 32768.0))
        .collect::<Result<_, _>>()
        .context("couldn't read the converted audio")
}

/// The speech model, ready to listen.
pub type Loaded = ParakeetUnified;

pub fn load(dir: &Path) -> Result<Loaded> {
    ParakeetUnified::from_pretrained(dir, None)
        .map_err(|e| anyhow!("couldn't load the speech model: {e}"))
}

/// Transcribe in roughly 30-second pieces, cutting at the quietest moment
/// near each mark so words aren't split. Testing showed 30-second pieces
/// drop less speech than longer ones. `progress` gets 0.0..=1.0, and ends it
/// between pieces by giving an error.
pub fn run(
    model: &mut ParakeetUnified,
    samples: &[f32],
    progress: impl FnMut(f64) -> Result<()>,
) -> Result<Vec<Timed>> {
    let hear = |piece: &[f32]| {
        let mode = Some(TimestampMode::Tokens);
        let r = model
            .transcribe_samples(piece.to_vec(), SR as u32, 1, mode)
            .map_err(|e| anyhow!("transcription failed: {e}"))?;
        Ok((r.tokens, r.text))
    };
    run_with(hear, samples, progress)
}

/// `run`, with what hears a piece of the audio, and gives its tokens and text.
fn run_with(
    mut hear: impl FnMut(&[f32]) -> Result<(Vec<TimedToken>, String)>,
    samples: &[f32],
    mut progress: impl FnMut(f64) -> Result<()>,
) -> Result<Vec<Timed>> {
    let mut out = Vec::new();
    let mut pos = 0;
    progress(0.0)?;
    while pos < samples.len() {
        let rest = &samples[pos..];
        let len = piece_len(rest);
        if len >= TOO_SHORT {
            let (tokens, text) = hear(&rest[..len])?;
            let (start, secs) = (pos as f32 / SR as f32, len as f32 / SR as f32);
            out.extend(sentences(&tokens, &text, start, secs));
        }
        pos += len;
        progress(pos as f64 / samples.len() as f64)?;
    }
    Ok(out)
}

/// The model's own words for a piece of audio, `secs` long from `offset`: a
/// sentence at a time, with when each is said.
///
/// Put together from its tokens here, as parakeet-rs's own sentences and words
/// leave out a word said twice running ("that that") and take "3.5",
/// "$4.99", "example.com" and "10:30" apart. A word it got stuck on is left
/// out (`unstuck`), and so is its mark for a sound it has no letters for
/// (`UNKNOWN`).
fn sentences(tokens: &[TimedToken], text: &str, offset: f32, secs: f32) -> Vec<Timed> {
    let tokens: Vec<TimedToken> = tokens
        .iter()
        .filter_map(|t| {
            let text = t.text.replace(UNKNOWN, "");
            (!text.is_empty()).then_some(TimedToken {
                text,
                start: t.start,
                end: t.end,
            })
        })
        .collect();
    let text = text.replace(UNKNOWN, "");
    checked(&tokens, &unstuck(&tokens), &text, offset, secs)
}

/// What the model writes for a sound it has no letters for, such as the "ü"
/// of German "über" ("<unk>ber"). The English model meets it mostly in other
/// languages, and it means nothing to a reader.
const UNKNOWN: &str = "<unk>";

/// The sentences made of `kept`, if they hold exactly its words and it only
/// left out repeats (`only_repeats_left_out`). If not, every token's, and if
/// even those disagree with the model's text, the text's words, all in one.
/// So a mistake here, or in `unstuck`, can't lose a word.
fn checked(
    tokens: &[TimedToken],
    kept: &[&TimedToken],
    text: &str,
    offset: f32,
    secs: f32,
) -> Vec<Timed> {
    let words_of = |ts: &mut dyn Iterator<Item = &TimedToken>| -> String {
        ts.map(|t| t.text.as_str()).collect()
    };
    let written = words_of(&mut tokens.iter());
    if written.split_whitespace().eq(text.split_whitespace()) {
        let out = put_together(kept.iter().copied(), offset);
        if same_words(&out, &words_of(&mut kept.iter().copied()))
            && only_repeats_left_out(tokens, kept)
        {
            return out;
        }
        let out = put_together(tokens, offset);
        if same_words(&out, &written) {
            return out;
        }
    }
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.is_empty() {
        return Vec::new();
    }
    vec![Timed {
        start: offset,
        end: offset + secs,
        text: words.join(" "),
        ..Timed::default()
    }]
}

/// Whether `out` holds exactly the words of `text`.
fn same_words(out: &[Timed], text: &str) -> bool {
    out.iter()
        .flat_map(|s| s.text.split_whitespace())
        .eq(text.split_whitespace())
}

/// The tokens put together into sentences, timed from `offset`.
fn put_together<'a>(tokens: impl IntoIterator<Item = &'a TimedToken>, offset: f32) -> Vec<Timed> {
    let mut out: Vec<Timed> = Vec::new();
    let mut cur = String::new();
    // When each of its words is said.
    let mut times: Vec<(f32, f32)> = Vec::new();
    let (mut start, mut end) = (0.0, 0.0);
    let mut finish = |cur: &mut String, times: &mut Vec<_>, start: f32, end: f32| {
        let words: Vec<&str> = cur.split_whitespace().collect();
        let mut times = std::mem::take(times);
        // One for each, or none: a time's never given to another's word.
        if times.len() != words.len() {
            times.clear();
        }
        if !words.is_empty() {
            out.push(Timed {
                start: start + offset,
                end: end + offset,
                text: words.join(" "),
                turn: false,
                words: times,
            });
        }
        cur.clear();
    };
    for t in tokens {
        // A token that starts a word starts with a space.
        let starts_word = t.text.starts_with(char::is_whitespace);
        if starts_word && ends_sentence(&cur) {
            finish(&mut cur, &mut times, start, end);
        }
        if cur.trim().is_empty() {
            start = t.start;
        }
        match times.last_mut().filter(|_| !starts_word) {
            Some(word) => word.1 = t.end + offset,
            None if t.text.trim().is_empty() => {}
            None => times.push((t.start + offset, t.end + offset)),
        }
        cur.push_str(&t.text);
        end = t.end;
    }
    finish(&mut cur, &mut times, start, end);
    out
}

/// Whether all `unstuck` left out of each frame is one run that only repeats
/// what came straight before it, twice or more.
fn only_repeats_left_out(tokens: &[TimedToken], kept: &[&TimedToken]) -> bool {
    let mut kept = kept.iter().peekable();
    for frame in tokens.chunk_by(|a, b| a.start == b.start) {
        let mut gone = Vec::new();
        for (i, t) in frame.iter().enumerate() {
            if kept.peek().is_some_and(|k| std::ptr::eq(**k, t)) {
                kept.next();
            } else {
                gone.push(i);
            }
        }
        let (Some(&a), Some(&last)) = (gone.first(), gone.last()) else {
            continue;
        };
        let b = last + 1;
        let repeats = |step: usize| {
            b - a >= 2 * step && (a..b).all(|i| frame[i].text == frame[i - step].text)
        };
        if gone.len() != b - a || !(1..=a).any(repeats) {
            return false;
        }
    }
    kept.next().is_none()
}

/// The tokens without the repeats of a word the model got stuck on.
///
/// Said quickly several times over ("go go go"), it can write a word up to ten
/// times in one frame, 80 ms: 7 came out as 36. Three or more in a frame, of a
/// word or a short phrase, are written once. A frame is when it was written,
/// not said, so that can be too few for a word really said that fast. Two are
/// left alone.
fn unstuck(tokens: &[TimedToken]) -> Vec<&TimedToken> {
    let starts_word =
        |t: &TimedToken| t.text.starts_with(' ') && t.text.chars().any(char::is_alphabetic);
    let is_mark = |t: &TimedToken| {
        !t.text.is_empty()
            && !t
                .text
                .contains(|c: char| c.is_alphanumeric() || c.is_whitespace())
    };
    let mut out = Vec::new();
    let mut frames = tokens.chunk_by(|a, b| a.start == b.start).peekable();
    while let Some(frame) = frames.next() {
        // A word finished in the next frame ("no", then "body") is another
        // word, not a repeat. Not across a mark (".com" after "go"): on 855
        // recordings that kept one too many more often than it saved one.
        let unfinished = frames.peek().is_some_and(|next| {
            next[0]
                .text
                .starts_with(|c: char| c.is_alphanumeric() || "'’-".contains(c))
        });
        let last_word = frame.iter().rposition(|t| t.text.starts_with(' '));
        let whole = last_word.filter(|_| unfinished).unwrap_or(frame.len());
        let (said, next_word) = frame.split_at(whole);
        let n = said.len();
        // Where a word starts, or the mark before it, and how many tokens on
        // it starts again, for the rest of the frame. (It can be cut off
        // partway, at the tenth.)
        let stuck = (0..n)
            .filter(|&from| {
                starts_word(&said[from])
                    || is_mark(&said[from]) && said.get(from + 1).is_some_and(starts_word)
            })
            .flat_map(|from| (1..=(n - from) / 3).map(move |step| (from, step)))
            .find(|&(from, step)| (from + step..n).all(|i| said[i].text == said[i - step].text));
        let kept = stuck.map_or(n, |(from, step)| from + step + (n - from) % step);
        out.extend(&said[..kept]);
        out.extend(next_word);
    }
    out
}

/// How much of `rest` to transcribe next. What it leaves, if anything, is
/// never too short to be transcribed (`TOO_SHORT`), so nothing is missed.
fn piece_len(rest: &[f32]) -> usize {
    if rest.len() < TARGET + WINDOW + TOO_SHORT {
        rest.len()
    } else {
        quiet_split(rest, TARGET, WINDOW, FRAME)
    }
}

/// Index of the quietest 30 ms frame within `window` of `target`.
fn quiet_split(s: &[f32], target: usize, window: usize, frame: usize) -> usize {
    let start = (target - window) / frame * frame;
    let stop = (target + window).min(s.len());
    let (mut best, mut min) = (target, f32::MAX);
    let mut o = start;
    while o + frame <= stop {
        let f = &s[o..o + frame];
        let rms = (f.iter().map(|x| x * x).sum::<f32>() / frame as f32).sqrt();
        if rms < min {
            min = rms;
            best = o + frame / 2;
        }
        o += frame;
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transcribing_here_is_named_by_when_it_happens() {
        for (tense, words) in [
            (Tense::Ahead, "Transcribe locally with Parakeet"),
            (Tense::Now, "Transcribing locally with Parakeet"),
            (Tense::Done, "Transcribed locally by Parakeet"),
        ] {
            assert_eq!(locally(tense), words);
        }
    }

    /// A copy in the history can have been made by another model.
    #[test]
    fn another_model_is_named_as_it_was_saved() {
        for (model, words) in [
            (Some(MODEL), "Transcribed locally by Parakeet"),
            (
                Some("parakeet-something-newer"),
                "Transcribed locally by Parakeet",
            ),
            (None, "Transcribed locally by Parakeet"),
            (
                Some("whisper-small"),
                "Transcribed locally by whisper-small",
            ),
            (Some("whi\x1b[2Jsper"), "Transcribed locally by whi[2Jsper"),
        ] {
            assert_eq!(made_locally(model), words, "{model:?}");
        }
    }

    /// The real speech model, loaded and heard, twice in one run as the home
    /// screen does for one video after another, on six seconds of
    /// public-domain speech converted by ffmpeg as a download is (see
    /// tests/fixtures/README.md). Run on the Mac runner, where the model is
    /// (TRANSCLIP_REAL_MODEL is its folder), so that a speech library that
    /// builds but can't load or hear the model fails there: as parakeet-rs
    /// 0.5 does without being given ONNX Runtime's environment, which it
    /// allows only once a run.
    #[test]
    #[ignore = "needs the real speech model and ffmpeg: TRANSCLIP_REAL_MODEL is its folder"]
    fn the_real_model_hears_speech() {
        let dir = std::env::var_os("TRANSCLIP_REAL_MODEL")
            .expect("TRANSCLIP_REAL_MODEL should be the speech model's folder");
        let clip = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/four-score.opus");
        let work = tempfile::tempdir().unwrap();
        let wav = work.path().join("four-score.wav");
        to_wav16k(&clip, &wav).unwrap();
        let samples = read_wav(&wav).unwrap();
        for _ in 0..2 {
            let mut model = load(Path::new(&dir)).unwrap();
            let said = run(&mut model, &samples, |_| Ok(())).unwrap();
            let heard = said
                .iter()
                .map(|t| t.text.as_str())
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase();
            for words in [
                "seven years ago",
                "our fathers",
                "brought forth",
                "this continent",
            ] {
                assert!(heard.contains(words), "{words:?} not in {heard:?}");
            }
        }
    }

    /// What a test server sends back: the part of the file asked for (as
    /// `body` says it is) or the whole of it, up to `until`, then it hangs up.
    struct Answer {
        body: Vec<u8>,
        ranges: bool,
        until: usize,
    }

    /// A web server for one file. `answer` is given the request's number
    /// (from 0) and where in the file it asks to start. Returns the server's
    /// address and the Range headers it was sent.
    fn server(
        mut answer: impl FnMut(usize, usize) -> Answer + Send + 'static,
    ) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for (n, stream) in listener.incoming().enumerate() {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut from = 0;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        break;
                    }
                    let line = line.trim_end();
                    if line.is_empty() {
                        break;
                    }
                    if let Some(r) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                        from = r.trim_end_matches('-').parse().unwrap();
                        log.lock().unwrap().push(line.to_string());
                    }
                }
                let Answer {
                    body,
                    ranges,
                    until,
                } = answer(n, from);
                let len = body.len();
                let start = if ranges { from } else { 0 };
                let until = until.clamp(start, len);
                let _ = if start > 0 {
                    write!(
                        stream,
                        "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{}/{len}\r\nConnection: close\r\n\r\n",
                        len - start,
                        len - 1
                    )
                } else {
                    write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n"
                    )
                };
                let _ = stream.write_all(&body[start..until]);
                let _ = stream.flush();
            }
        });
        (format!("http://{addr}/model.bin"), seen)
    }

    /// A file's bytes, and their fingerprint.
    fn some_file(len: u32) -> (Vec<u8>, String) {
        let body: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
        let f = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(f.path(), &body).unwrap();
        let sha = file_sha256(f.path()).unwrap();
        (body, sha)
    }

    #[test]
    fn carries_on_from_where_the_connection_dropped() {
        let (body, sha) = some_file(200_000);
        let served = body.clone();
        // Half of the file the first time.
        let (url, seen) = server(move |n, _| Answer {
            body: served.clone(),
            ranges: true,
            until: if n == 0 {
                served.len() / 2
            } else {
                served.len()
            },
        });
        let part = tempfile::NamedTempFile::new().unwrap();
        download_checked(&url, "model.bin", part.path(), &sha, &Show::lines(), 0).unwrap();
        assert_eq!(std::fs::read(part.path()).unwrap(), body);
        // It asked for the rest, not the whole file again.
        let asked = seen.lock().unwrap().clone();
        assert_eq!(
            asked.last().map(String::as_str),
            Some(format!("Range: bytes={}-", body.len() / 2).as_str()),
            "{asked:?}"
        );
    }

    /// After a file pieced together wrongly, the second go is as patient as
    /// the first was: it can drop more often than there are waits, so long
    /// as it keeps getting further.
    #[test]
    fn starting_again_after_a_mismatch_starts_the_waits_again() {
        let (body, sha) = some_file(200_000);
        let served = body.clone();
        let (url, seen) = server(move |n, from| {
            let len = served.len();
            let mut body = served.clone();
            if n < 2 {
                body[0] ^= 0xff; // wrong, in two goes
            }
            Answer {
                body,
                ranges: true,
                until: match n {
                    0 => len * 3 / 5,
                    1 => len,
                    _ => from + len / 20,
                },
            }
        });
        let part = tempfile::NamedTempFile::new().unwrap();
        download_checked(&url, "model.bin", part.path(), &sha, &Show::lines(), 0).unwrap();
        assert_eq!(std::fs::read(part.path()).unwrap(), body);
        assert!(seen.lock().unwrap().len() > 2 * RETRY_WAITS.len());
    }

    /// The same when the server once wouldn't carry on from the middle.
    #[test]
    fn starting_again_with_no_ranges_starts_the_waits_again() {
        let (body, sha) = some_file(200_000);
        let served = body.clone();
        let (url, _) = server(move |n, from| {
            let len = served.len();
            Answer {
                body: served.clone(),
                ranges: n != 1,
                until: match n {
                    0 => len * 3 / 5,
                    1 => len,
                    _ => from + len / 20,
                },
            }
        });
        let part = tempfile::NamedTempFile::new().unwrap();
        download_checked(&url, "model.bin", part.path(), &sha, &Show::lines(), 0).unwrap();
        assert_eq!(std::fs::read(part.path()).unwrap(), body);
    }

    /// But a server that never carries on, and always drops, is given up on:
    /// it would be the same bytes over and over.
    #[test]
    fn gives_up_on_a_server_that_never_carries_on_and_keeps_dropping() {
        let (body, sha) = some_file(200_000);
        let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = asked.clone();
        let (url, _) = server(move |n, _| {
            count.store(n + 1, Ordering::Relaxed);
            Answer {
                body: body.clone(),
                ranges: false,
                // So that the test fails, rather than hangs, if it isn't.
                until: if n < 100 { body.len() / 2 } else { body.len() },
            }
        });
        let part = tempfile::NamedTempFile::new().unwrap();
        let got = download_checked(&url, "model.bin", part.path(), &sha, &Show::lines(), 0);
        let asked = asked.load(Ordering::Relaxed);
        assert!(got.is_err() && asked < 30, "{asked} requests, {got:?}");
    }

    /// The Windows installer looks for the same files as `complete`.
    #[test]
    fn the_windows_installer_knows_the_model_files_by_name() {
        let iss = include_str!("../packaging/windows/transclip.iss");
        let at = iss.find("function ModelIn(").unwrap();
        let check = &iss[at..at + iss[at..].find("end;").unwrap()];
        for (_, local, _) in FILES {
            assert!(check.contains(&format!(r"'\{local}'")), "{local}");
        }
        assert_eq!(check.matches("FileExists").count(), FILES.len());
        assert!(iss.contains(&format!("#define Model \"{MODEL}\"")));
    }

    #[test]
    fn finds_a_model_an_installer_put_in_place() {
        let put = |dir: &Path| {
            std::fs::create_dir_all(dir).unwrap();
            for (_, local, _) in FILES {
                std::fs::write(dir.join(local), b"x").unwrap();
            }
        };
        // The Windows installer: models\ beside transclip.exe.
        let win = tempfile::tempdir().unwrap();
        let exe = win.path().join("transclip.exe");
        assert_eq!(installed_model_beside(&exe), None);
        put(&win.path().join("models").join(MODEL));
        assert_eq!(
            installed_model_beside(&exe),
            Some(win.path().join("models").join(MODEL))
        );
        // Homebrew: bin/transclip, share/transclip/models.
        let brew = tempfile::tempdir().unwrap();
        let exe = brew.path().join("bin").join("transclip");
        let dir = brew.path().join("share/transclip/models").join(MODEL);
        put(&dir);
        assert_eq!(installed_model_beside(&exe), Some(dir.clone()));
        // A file missing: not used.
        std::fs::remove_file(dir.join(FILES[0].1)).unwrap();
        assert_eq!(installed_model_beside(&exe), None);
    }

    /// Esc, to go back to the home screen: nothing more is asked for.
    #[test]
    fn a_download_being_stopped_does_not_carry_on() {
        use crate::show::{Going, Live};
        let requests = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = requests.clone();
        let (url, seen) = server(move |_, _| {
            count.fetch_add(1, Ordering::SeqCst);
            Answer {
                body: vec![7; 1000],
                ranges: true,
                until: 500,
            }
        });
        let live = std::sync::Mutex::new(Live {
            going: Going::Stopping,
            ..Live::default()
        });
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("x.part");
        let got = download_checked(&url, "x", &part, "none", &Show::Live(&live), 0);
        assert!(got.is_err());
        assert_eq!(requests.load(Ordering::SeqCst), 0);
        assert!(seen.lock().unwrap().is_empty());
    }

    #[test]
    fn carries_on_after_the_server_is_busy() {
        use std::io::{BufRead, BufReader, Write};
        let body: Vec<u8> = (0..50_000u32).map(|i| (i % 241) as u8).collect();
        let want = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(want.path(), &body).unwrap();
        let sha = file_sha256(want.path()).unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/model.bin", listener.local_addr().unwrap());
        let served = body.clone();
        std::thread::spawn(move || {
            for (n, stream) in listener.incoming().enumerate() {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap_or(0) > 0 && line != "\r\n" {
                    line.clear();
                }
                if n == 0 {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                } else {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        served.len()
                    );
                    let _ = stream.write_all(&served);
                }
            }
        });
        let part = tempfile::NamedTempFile::new().unwrap();
        download_checked(&url, "model.bin", part.path(), &sha, &Show::lines(), 0).unwrap();
        assert_eq!(std::fs::read(part.path()).unwrap(), body);
    }

    #[test]
    fn knows_which_curl_failures_to_carry_on_from() {
        for code in [6, 7, 18, 28, 52, 56] {
            assert_eq!(curl_failure(code), Failure::Dropped, "{code}");
        }
        assert_eq!(curl_failure(33), Failure::NoRanges);
        // 22: the server said no (missing file, say). 23: couldn't write.
        for code in [22, 23, 2] {
            assert_eq!(curl_failure(code), Failure::Other, "{code}");
        }
    }

    #[test]
    fn fingerprints_files() {
        let f = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(f.path(), b"abc").unwrap();
        assert_eq!(
            file_sha256(f.path()).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    fn tokens(pieces: &[&str]) -> Vec<TimedToken> {
        pieces
            .iter()
            .enumerate()
            .map(|(i, p)| TimedToken {
                text: p.to_string(),
                start: i as f32,
                end: i as f32 + 1.0,
            })
            .collect()
    }

    fn texts(pieces: &[&str]) -> Vec<String> {
        sentences(&tokens(pieces), &pieces.concat(), 100.0, 30.0)
            .into_iter()
            .map(|t| t.text)
            .collect()
    }

    #[test]
    fn keeps_every_word_the_model_wrote() {
        // Said twice running.
        assert_eq!(
            texts(&[
                " I", " re", "mem", "ber", "ed", " that", " that", " had", " had", " no", " no",
                "."
            ]),
            ["I remembered that that had had no no."]
        );
        // Full stops, commas and colons that don't end anything.
        assert_eq!(
            texts(&[
                " It", "'s", " 3", ".", "5", " not", " $", "10", ",", "000", " or", " 50", "%",
                " at", " 10", ":", "30", "am", " on", " ex", "ample", ".", "com", " and", " AT",
                "&", "T", "."
            ]),
            ["It's 3.5 not $10,000 or 50% at 10:30am on example.com and AT&T."]
        );
    }

    /// The model's mark for a sound it has no letters for never reaches the
    /// transcript: a token of its own, the start of a word, or inside one.
    #[test]
    fn its_mark_for_a_sound_it_has_no_letters_for_is_left_out() {
        assert_eq!(
            texts(&[
                " Heute",
                " sprechen",
                " wir",
                " <unk>",
                "ber",
                " das",
                " Wetter",
                "."
            ]),
            ["Heute sprechen wir ber das Wetter."]
        );
        assert_eq!(
            texts(&[
                " were",
                " <unk>ber",
                "das",
                "wetter",
                ".",
                " Pok",
                "<unk>",
                "mon",
                "."
            ]),
            ["were berdaswetter.", "Pokmon."]
        );
        // Nor when the tokens and the text disagree, and the text's words
        // are used.
        let out = sentences(&tokens(&[" a", "."]), "Pok<unk>mon <unk> go.", 0.0, 1.0);
        let out: Vec<String> = out.into_iter().map(|t| t.text).collect();
        assert_eq!(out, ["Pokmon go."]);
    }

    /// Not only all in one, as when the tokens and the text disagree.
    #[test]
    fn a_full_stop_inside_a_word_ends_no_sentence() {
        assert_eq!(
            texts(&[
                " It", "'s", " 3", ".", "5", " now", ".", " At", " 10", ".", "30", " on", " a",
                ".", "com", ",", " yes", "?", " No", "."
            ]),
            ["It's 3.5 now.", "At 10.30 on a.com, yes?", "No."]
        );
    }

    #[test]
    fn hears_all_of_it_a_piece_at_a_time() {
        let samples = vec![0.0f32; 100 * SR + 7];
        let (mut heard, mut pieces, mut shares) = (0, 0, Vec::new());
        let got = run_with(
            |piece| {
                heard += piece.len();
                pieces += 1;
                let says = [" Piece", &format!(" {pieces}"), "."];
                Ok((tokens(&says), says.concat()))
            },
            &samples,
            |share| {
                shares.push(share);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(heard, samples.len());
        assert!(pieces > 1);
        let says: Vec<&str> = got.iter().map(|s| s.text.as_str()).collect();
        let want: Vec<String> = (1..=pieces).map(|n| format!("Piece {n}.")).collect();
        assert_eq!(says, want);
        assert_eq!(got[0].start, 0.0);
        assert!(got.windows(2).all(|w| w[1].start - w[0].start > 25.0));
        assert_eq!((shares[0], *shares.last().unwrap()), (0.0, 1.0));
        // Stopping between pieces, and not being able to hear, end it.
        assert!(run_with(|_| Ok((vec![], String::new())), &samples, |_| bail!("no")).is_err());
        assert!(run_with(|_| bail!("no"), &samples, |_| Ok(())).is_err());
    }

    /// What's written for these tokens, each with the frame it's in.
    fn unstuck_text(pieces: &[(&str, f32)]) -> String {
        let tokens: Vec<TimedToken> = pieces
            .iter()
            .map(|&(text, start)| TimedToken {
                text: text.to_string(),
                start,
                end: start + 0.08,
            })
            .collect();
        let text: String = pieces.iter().map(|p| p.0).collect();
        let got = sentences(&tokens, &text, 0.0, 30.0);
        let got: Vec<&str> = got.iter().map(|t| t.text.as_str()).collect();
        got.join(" ")
    }

    #[test]
    fn a_word_it_got_stuck_on_is_written_once_a_frame() {
        let mut pieces = vec![(" Go", 0.64), (" on", 0.72)];
        pieces.extend([(" go", 1.28); 10]);
        pieces.extend([(" go", 1.52); 10]);
        pieces.push((".", 1.6));
        assert_eq!(unstuck_text(&pieces), "Go on go go.");
        // Not in the middle of it, and with the mark after it: as it was
        // written, cut off at the tenth, with the rest in the next frame.
        let mut pieces = vec![(" run", 1.2), (",", 1.36)];
        for _ in 0..4 {
            pieces.extend([(" run", 1.36), (",", 1.36)]);
        }
        pieces.extend([(" run", 1.36), (",", 1.52), (" run", 1.6)]);
        assert_eq!(unstuck_text(&pieces), "run, run, run");
        // A word in two pieces.
        let pieces = [(" bye", 1.0), ("-", 1.0), ("o", 1.0)].repeat(3);
        assert_eq!(unstuck_text(&pieces), "bye-o");
    }

    /// What `unstuck` itself keeps, without the check in `sentences` that
    /// would fall back to every word if it kept too few.
    fn kept_by_unstuck(pieces: &[(&str, f32)]) -> String {
        let tokens: Vec<TimedToken> = pieces
            .iter()
            .map(|&(text, start)| TimedToken {
                text: text.to_string(),
                start,
                end: start + 0.08,
            })
            .collect();
        unstuck(&tokens).iter().map(|t| t.text.as_str()).collect()
    }

    #[test]
    fn unstuck_keeps_what_isnt_stuck_and_writes_a_stuck_word_once() {
        let twice = [(" no", 1.0), (" no", 1.0), (" no", 1.08), (" no", 1.08)];
        assert_eq!(kept_by_unstuck(&twice), " no no no no");
        let three_words = [(" go", 1.0), (" on", 1.0), (" now", 1.0)];
        assert_eq!(kept_by_unstuck(&three_words), " go on now");
        assert_eq!(kept_by_unstuck(&[(" go", 1.0); 10]), " go");
        let mut pieces = vec![(" no", 1.0); 3];
        pieces.push(("body", 1.08));
        assert_eq!(kept_by_unstuck(&pieces), " no no nobody");
        assert_eq!(
            kept_by_unstuck(&[(",", 1.0), (" go", 1.0)].repeat(5)),
            ", go"
        );
    }

    fn timed(pieces: &[(&str, f32)]) -> Vec<TimedToken> {
        pieces
            .iter()
            .map(|&(text, start)| TimedToken {
                text: text.to_string(),
                start,
                end: start + 0.08,
            })
            .collect()
    }

    #[test]
    fn only_repeats_may_be_left_out() {
        let t = timed(&[(" go", 1.0); 4]);
        assert!(only_repeats_left_out(&t, &[&t[0]]));
        assert!(only_repeats_left_out(&t, &unstuck(&t)));
        // One repeat left out is too few: two can be real.
        let two = timed(&[(" no", 1.0); 2]);
        assert!(!only_repeats_left_out(&two, &[&two[0]]));
        let t = timed(&[(" go", 1.0); 5]);
        assert!(!only_repeats_left_out(&t, &[&t[0], &t[1], &t[2], &t[3]]));
        // Not two runs, and not a word that isn't a repeat.
        assert!(!only_repeats_left_out(&t, &[&t[0], &t[2]]));
        let t = timed(&[(" go", 1.0), (" on", 1.0), (" now", 1.0)]);
        assert!(!only_repeats_left_out(&t, &[&t[0]]));
        // Nothing that isn't one of the tokens.
        let t = timed(&[(" go", 1.0); 4]);
        let other = timed(&[(" go", 1.0)]);
        assert!(!only_repeats_left_out(&t, &[&t[0], &other[0]]));
        assert!(only_repeats_left_out(&t, &t.iter().collect::<Vec<_>>()));
    }

    #[test]
    fn a_long_sentence_keeps_every_word_and_its_own_time() {
        let long = "This is a long sentence of more than twelve words that has to come out whole";
        let words: Vec<String> = long.split(' ').map(|w| format!(" {w}")).collect();
        let mut pieces: Vec<(&str, f32)> = (0..)
            .zip(&words)
            .map(|(i, w)| (w.as_str(), i as f32 * 0.08))
            .collect();
        pieces.extend([(".", 2.0), (" Next", 2.08), (".", 2.16)]);
        let t = timed(&pieces);
        let text: String = t.iter().map(|t| t.text.as_str()).collect();
        let got = sentences(&t, &text, 0.0, 30.0);
        let got: Vec<(f32, &str)> = got.iter().map(|s| (s.start, s.text.as_str())).collect();
        assert_eq!(
            got,
            [
                (
                    0.0,
                    "This is a long sentence of more than twelve words that has to come out whole."
                ),
                (2.08, "Next.")
            ]
        );
    }

    #[test]
    fn if_unstuck_left_out_too_much_every_word_is_kept_with_its_time() {
        let t = timed(&[
            (" no", 1.0),
            (" no", 1.0),
            (" no", 1.08),
            (" no", 1.08),
            (".", 1.16),
            (" Yes", 1.24),
            (".", 1.32),
        ]);
        let text: String = t.iter().map(|t| t.text.as_str()).collect();
        let too_few = [&t[0], &t[2], &t[4], &t[5], &t[6]];
        let got = checked(&t, &too_few, &text, 100.0, 30.0);
        let got: Vec<(f32, &str)> = got.iter().map(|s| (s.start, s.text.as_str())).collect();
        assert_eq!(got, [(101.0, "no no no no."), (101.24, "Yes.")]);
    }

    #[test]
    fn the_start_of_the_next_word_isnt_a_repeat() {
        let mut pieces = vec![(" no", 1.0); 3];
        pieces.push(("body", 1.08));
        assert_eq!(unstuck_text(&pieces), "no no nobody");
        let mut pieces = vec![(" can", 0.72); 10];
        pieces.push(("not", 0.8));
        assert_eq!(unstuck_text(&pieces), "can cannot");
        let mut pieces = vec![(" I", 1.0); 4];
        pieces.push(("'m", 1.08));
        assert_eq!(unstuck_text(&pieces), "I I'm");
        let mut pieces = [(",", 1.0), (" go", 1.0)].repeat(5);
        pieces.push(("ing", 1.08));
        assert_eq!(unstuck_text(&pieces), ", go, going");
    }

    #[test]
    fn real_repeats_and_numbers_arent_stuck() {
        let twice = [(" no", 1.0), (" no", 1.0), (" no", 1.08), (" no", 1.08)];
        assert_eq!(unstuck_text(&twice), "no no no no");
        let number = [(" $", 1.0), ("1", 1.0), ("0", 1.0), ("0", 1.0), ("0", 1.0)];
        assert_eq!(unstuck_text(&number), "$1000");
        let on_its_own = [(" ", 1.0), ("0", 1.0), ("0", 1.0), ("0", 1.0)];
        assert_eq!(unstuck_text(&on_its_own), "000");
        assert_eq!(unstuck_text(&[("9", 1.0); 10]), "9999999999");
        let spaced = [(" 1", 1.0), (" 1", 1.0), (" 1", 1.0)];
        assert_eq!(unstuck_text(&spaced), "1 1 1");
        let letters = [(" A", 1.0), ("A", 1.0), ("A", 1.0), ("A", 1.0)];
        assert_eq!(unstuck_text(&letters), "AAAA");
    }

    #[test]
    fn times_each_sentence() {
        let got = sentences(
            &tokens(&[
                " Hello", " there", ".", " ", "2", " more", "?\"", " And", " then",
            ]),
            "Hello there. 2 more?\" And then",
            100.0,
            30.0,
        );
        let got: Vec<(f32, f32, &str)> = got
            .iter()
            .map(|t| (t.start, t.end, t.text.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                (100.0, 103.0, "Hello there."),
                (104.0, 107.0, "2 more?\""),
                (107.0, 109.0, "And then"),
            ]
        );
    }

    #[test]
    fn the_model_s_text_wins_if_its_tokens_say_otherwise() {
        let got = sentences(&tokens(&[" Not", " it"]), " All of  it. ", 60.0, 30.0);
        assert_eq!(got.len(), 1);
        assert_eq!(
            (got[0].start, got[0].end, got[0].text.as_str()),
            (60.0, 90.0, "All of it.")
        );
        assert!(sentences(&tokens(&[" "]), " ", 0.0, 1.0).is_empty());
        assert!(sentences(&[], "", 0.0, 1.0).is_empty());
    }

    /// Whatever the length, the pieces cover it all, and none is too short.
    #[test]
    fn no_sound_is_left_out() {
        for extra in (0..=WINDOW + TOO_SHORT).step_by(TOO_SHORT / 4 + 7) {
            // Quietest as late as it can be.
            let total = TARGET + WINDOW + extra;
            let mut s = vec![0.5f32; total];
            for x in &mut s[TARGET + WINDOW - FRAME..TARGET + WINDOW] {
                *x = 0.0;
            }
            let mut pos = 0;
            while pos < total {
                let len = piece_len(&s[pos..]);
                assert!(len >= TOO_SHORT, "{len} of {total} at {pos}");
                pos += len;
            }
            assert_eq!(pos, total);
        }
    }

    #[test]
    fn splits_at_the_quiet_spot() {
        let mut s = vec![0.5f32; 100 * SR];
        let quiet = 31 * SR;
        for x in &mut s[quiet..quiet + 480] {
            *x = 0.0;
        }
        let cut = quiet_split(&s, 30 * SR, 5 * SR / 2, 480);
        assert!(cut >= quiet && cut <= quiet + 480, "cut at {cut}");
    }

    #[test]
    fn no_piece_is_shorter_than_the_bar_assumes() {
        // All silence: the cut lands as early as it ever can.
        let s = vec![0.0f32; 100 * SR];
        let cut = quiet_split(&s, TARGET, WINDOW, FRAME);
        assert!(
            cut as f64 / SR as f64 >= SHORTEST_PIECE_SECS,
            "cut at {cut}"
        );
    }

    /// When each word is said is kept with it, and a mark or the rest of a word
    /// goes with the word it's in.
    #[test]
    fn each_word_has_its_own_time() {
        let t = timed(&[
            (" Bea", 1.0),
            ("ch", 1.08),
            (" day", 1.4),
            (".", 1.48),
            (" Next", 2.0),
        ]);
        let text: String = t.iter().map(|t| t.text.as_str()).collect();
        let got = sentences(&t, &text, 10.0, 30.0);
        assert_eq!(got.len(), 2);
        let near = |got: &[(f32, f32)], want: &[(f32, f32)]| {
            assert_eq!(got.len(), want.len());
            for (g, w) in got.iter().zip(want) {
                assert!(
                    (g.0 - w.0).abs() < 0.001 && (g.1 - w.1).abs() < 0.001,
                    "{got:?}"
                );
            }
        };
        near(&got[0].words, &[(11.0, 11.16), (11.4, 11.56)]);
        near(&got[1].words, &[(12.0, 12.08)]);
        // When its own words can't be trusted, no word's given a time.
        let got = sentences(&t, "Something else entirely", 0.0, 30.0);
        assert!(got.iter().all(|s| s.words.is_empty()));
    }

    /// What a file says of itself stays here: ffmpeg copies it unless it's told
    /// not to.
    #[test]
    fn what_is_sent_is_the_sound_and_nothing_about_it() {
        if !crate::program::on_path("ffmpeg") {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (film, sound) = (dir.path().join("a.mkv"), dir.path().join("a.flac"));
        let chapters = dir.path().join("chapters.txt");
        std::fs::write(
            &chapters,
            ";FFMETADATA1\n[CHAPTER]\nTIMEBASE=1/1\nSTART=0\nEND=1\ntitle=SecretChapter\n",
        )
        .unwrap();
        let made = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-f", "lavfi", "-i", "sine=d=1", "-i"])
            .arg(&chapters)
            .args(["-map", "0:a", "-map_metadata", "1"])
            .args(["-metadata", "title=SecretTitle"])
            .args([
                "-metadata",
                "comment=https://play.site.com/?token=SecretToken",
            ])
            .args(["-metadata", "location=+51.4816-SecretPlace/"])
            .args(["-metadata:s:a:0", "title=SecretTrack"])
            .arg(&film)
            .status()
            .unwrap();
        assert!(made.success());
        let has = |file: &Path| {
            let all = std::fs::read(file).unwrap();
            let all = String::from_utf8_lossy(&all).into_owned();
            all.matches("Secret").count()
        };
        assert!(has(&film) >= 5, "it isn't there to be left out");
        to_flac16k(&film, &sound).unwrap();
        assert_eq!(has(&sound), 0);
    }
}
