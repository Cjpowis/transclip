//! What's been sent to ElevenLabs, and so paid for, kept safe until its words
//! are saved.
//!
//! Each request has a private folder of its own, and is made by a curl that
//! doesn't end with Transclip: closing it, or an SSH connection dropping, leaves
//! that to finish. Its answer goes straight into the folder, which is only
//! deleted once the transcript is saved. Whatever's there when Transclip is next
//! opened is finished then (see `finish`).
//!
//! Nothing here can get one back if this computer's own connection drops, or it
//! sleeps, while ElevenLabs is working. That's written down too, so that it's
//! said before the same thing is sent again.
//!
//! In a folder:
//! - `about.json`: what it's of, written before it's sent.
//! - `to-send.flac`: what's sent, until curl's done with it.
//! - `going`: curl's progress. It's locked for as long as curl runs, by curl as
//!   well as by the Transclip that started it, so whether it's still going can be
//!   told by any Transclip, and after a power cut.
//! - `ended`: what curl says as it ends.
//! - `answer.json`: what ElevenLabs answered.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::dates::Day;
use crate::history::{Video, VideoKey};
use crate::keep::Keep;
use crate::library::Library;
use crate::platform::Site;
use crate::saver::{self, Papers};
use crate::saving::Saving;
use crate::scribe::{self, Heard};
use crate::show::{Show, Stage};
use crate::text::{self, Block, Chapter};
use crate::{Source, Transcript, cleanup, media, plain, transcribe};

const ABOUT: &str = "about.json";
const SOUND: &str = "to-send.flac";
const GOING: &str = "going";
const ENDED: &str = "ended";
const ANSWER: &str = "answer.json";
/// Beside the folders: locked by whoever's turn it is to say one's being sent.
const TURN: &str = "turn";

/// How long it's remembered that one may have been paid for and lost.
const REMEMBERED: u64 = 90 * 24 * 60 * 60;

/// What's sent: enough to make its transcript from the answer alone.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct About {
    pub video: Video,
    pub title: String,
    pub channel: Option<String>,
    pub url: String,
    pub length: Option<f64>,
    pub chapters: Vec<Chapter>,
    /// Where it is, if it's a file of theirs.
    pub file: Option<PathBuf>,
    /// As History names what made it.
    pub model: String,
}

impl About {
    fn site(&self) -> Site {
        self.video.id.site(&self.video.link)
    }

    /// The transcript in an answer. None, if nothing's said in it.
    fn transcript(&self, heard: &Heard) -> Option<Transcript> {
        let blocks = text::blocks(&heard.items, &self.chapters);
        let said = blocks.iter().any(|b| matches!(b, Block::Para { .. }));
        said.then(|| Transcript {
            title: self.title.clone(),
            channel: self.channel.clone(),
            url: self.url.clone(),
            duration: self.length,
            source: Source::Online {
                model: self.model.clone(),
                language: heard.language.clone(),
            },
            blocks,
            spoken: heard.spoken.clone(),
        })
    }
}

/// What's written in `about.json`.
#[derive(Serialize, Deserialize)]
struct Written {
    about: About,
    /// In seconds since 1970.
    at: u64,
    /// It may have been paid for, and there's nothing to show for it.
    lost: bool,
}

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |d| d.as_secs())
}

/// One that's being sent, or has been. Its folder stays until `settled`.
#[derive(Debug)]
pub struct Paid {
    folder: PathBuf,
    /// Held so that no other Transclip takes it for one that's been left.
    _lock: File,
}

fn all_in(app: &Path) -> PathBuf {
    app.join("paid")
}

impl Paid {
    /// Somewhere for it. Until it's sent it goes if Transclip is stopped.
    pub fn new() -> Result<Paid> {
        Paid::new_in(&transcribe::app_dir()?)
    }

    pub fn new_in(app: &Path) -> Result<Paid> {
        let all = all_in(app);
        saver::make_private(&all).context("couldn't make a folder for it")?;
        let mut called = tempfile::Builder::new();
        called.prefix("");
        // Only its owner can open it.
        #[cfg(unix)]
        called.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
        let folder = called
            .tempdir_in(&all)
            .context("couldn't make a folder for it")?
            .keep();
        cleanup::register(&folder);
        let lock = File::create(folder.join(GOING))?;
        lock.lock()?;
        Ok(Paid {
            folder,
            _lock: lock,
        })
    }

    pub fn sound(&self) -> PathBuf {
        self.folder.join(SOUND)
    }

    pub fn answer(&self) -> PathBuf {
        self.folder.join(ANSWER)
    }

    /// It's all saved somewhere else, or there's nothing in it to save.
    pub fn settled(&self) {
        cleanup::discard(&self.folder);
    }

    /// Settled, if the transcript made of it is safely in History. If it isn't
    /// yet, or some of its words are nowhere else (`all` is false), it stays for
    /// when Transclip is next opened. With History off, it's settled once what's
    /// given back is dropped: when they've seen it.
    pub fn settle(self, keep: &Keep, video: &VideoKey, t: &Transcript, all: bool) -> Option<Seen> {
        if !all {
            return None;
        }
        if keep.on().is_none() {
            return Some(Seen(self));
        }
        if keep.number_of(video, t).is_some() {
            self.settled();
        }
        None
    }

    /// Send it, as `told` tells curl, and wait. What was answered with: 200 is
    /// well. If it's stopped meanwhile it's left to finish, or if the sound
    /// hasn't all gone yet, it isn't sent.
    pub fn send(&self, about: &About, told: &str, show: &Show) -> Result<u16> {
        let written = Written {
            about: about.clone(),
            at: now(),
            lost: false,
        };
        if let Err(e) = self.claim(&written) {
            self.settled();
            return Err(e);
        }
        cleanup::unregister(&self.folder);
        let started = self.start(told);
        let Ok((mut curl, all_told)) = started else {
            self.settled();
            return Err(plain(NO_CURL));
        };
        stay_awake_for(&curl);
        // What was lost before has been agreed to again.
        forget_lost(&self.folder, &about.video.id);
        *current() = Some(Current {
            pid: curl.id(),
            folder: self.folder.clone(),
            title: about.title.clone(),
        });
        let began = Instant::now();
        let ended = loop {
            {
                // Asked first, as whoever's quitting holds what this waits for.
                let going_on = show.carry_on();
                // Held, so that it isn't ended by its number once that's
                // another program's.
                let mut current = current();
                if let Some(ended) = curl.try_wait()? {
                    *current = None;
                    break ended;
                }
                if let Err(stopped) = going_on {
                    *current = None;
                    if all_sent_by_now(&self.folder) {
                        *left() = Some(about.title.clone());
                        // Noticed as it ends, whenever that is.
                        std::thread::spawn(move || curl.wait());
                    } else {
                        end(curl.id());
                        let _ = curl.wait();
                        self.settled();
                    }
                    return Err(stopped);
                }
            }
            let so_far = text::clock(began.elapsed().as_secs_f64());
            show.progress(Stage::Online, None, &so_far);
            std::thread::sleep(Duration::from_millis(100));
        };
        cleanup::after_helper(ended, false);
        let _ = std::fs::remove_file(self.sound());
        let end = how_it_ended(&self.folder);
        match ended.code() {
            Some(0) if end.status > 0 && all_told => Ok(end.status),
            // As a shell says that it couldn't be found.
            Some(127) if end.status == 0 => {
                self.settled();
                Err(plain(NO_CURL))
            }
            code if never_sent(code, &end) => {
                self.settled();
                Err(plain(why_it_ended(code, &end)))
            }
            code => {
                lose(&self.folder, written);
                Err(plain(why_it_ended(code, &end)))
            }
        }
    }

    /// Write down that it's being sent, safely on the disk before any of it's paid
    /// for. Not if the same thing is on its way already: another Transclip may
    /// have been agreed to at the same time, so this is done by one at a time.
    fn claim(&self, written: &Written) -> Result<()> {
        let all = self.folder.parent().context("no folder for it")?;
        let turn = File::create(all.join(TURN))?;
        turn.lock()?;
        let app = all.parent().context("no folder for it")?;
        if standing_in(app, &written.about.video.id) == Some(Standing::Going) {
            return Err(plain(on_its_way(&written.about.title)));
        }
        write_down(&self.folder, written)
            .context("It wasn't sent, as that couldn't be written down")
    }

    /// Start curl, on its own. And whether it was told all of it.
    fn start(&self, told: &str) -> std::io::Result<(Child, bool)> {
        // --disable: nothing a person has told their own curl to do, such as
        // writing down all that's sent, is done here.
        const CURL: [&str; 3] = ["--disable", "--config", "-"];
        // The sound goes as soon as it's done with, though Transclip may not be
        // there to delete it.
        #[cfg(unix)]
        let mut curl = {
            const THEN_DELETE: &str = r#"curl "$@"; how=$?; rm -f "$0"; exit $how"#;
            let mut shell = crate::program::command("sh")?;
            shell.args(["-c", THEN_DELETE]).arg(self.sound()).args(CURL);
            shell
        };
        #[cfg(not(unix))]
        let mut curl = {
            let mut curl = crate::program::command("curl")?;
            curl.args(CURL);
            curl
        };
        curl.stdin(Stdio::piped())
            .stdout(File::create(self.folder.join(ENDED))?)
            // This is what keeps it locked.
            .stderr(self._lock.try_clone()?);
        let mut curl = cleanup::start_apart(&mut curl)?;
        let input = curl.stdin.take();
        let all = input.is_some_and(|mut input| input.write_all(told.as_bytes()).is_ok());
        Ok((curl, all))
    }
}

const NO_CURL: &str = "curl is needed to reach ElevenLabs, and it isn't here.";

/// End one that's being sent, with no chance to say no. `pid`: of what was
/// started, which nothing has been told the end of, so that it's still its own.
fn end(pid: u32) {
    // SAFETY: a signal to what was started here, in a session of its own.
    #[cfg(unix)]
    unsafe {
        libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
    }
    // All that's been started ends with this program there.
    #[cfg(windows)]
    let _ = pid;
}

/// What curl said as it ended.
struct End {
    /// What was answered with. 0: nothing.
    status: u16,
    /// How many bytes were sent, if it says.
    sent: Option<u64>,
    /// How it ended. Older ones don't say, and nor does one that was made to.
    code: Option<i32>,
}

fn how_it_ended(folder: &Path) -> End {
    let said = std::fs::read_to_string(folder.join(ENDED)).unwrap_or_default();
    let mut said = said.split_whitespace();
    End {
        status: said.next().and_then(|s| s.parse().ok()).unwrap_or(0),
        sent: said.next().and_then(|s| s.parse().ok()),
        code: said.next().and_then(|s| s.parse().ok()),
    }
}

/// Whether none of it went, so it can't have been paid for: ElevenLabs couldn't
/// be found or connected to, or curl says so.
fn never_sent(code: Option<i32>, end: &End) -> bool {
    matches!(code, Some(5..=7)) || (end.status == 0 && end.sent == Some(0))
}

fn why_it_ended(code: Option<i32>, end: &End) -> &'static str {
    match code {
        _ if never_sent(code, end) => "Couldn't reach ElevenLabs. Check the internet connection.",
        Some(28) => "ElevenLabs took too long to answer.",
        _ => {
            "The connection to ElevenLabs was cut off. If the audio had been sent, it may still be charged for."
        }
    }
}

/// A Mac left alone goes to sleep, which would cut it off.
fn stay_awake_for(curl: &Child) {
    if cfg!(target_os = "macos")
        && let Ok(mut awake) = crate::program::command("caffeinate")
    {
        awake
            .args(["-i", "-w", &curl.id().to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Ok(mut awake) = cleanup::start_apart(&mut awake) {
            std::thread::spawn(move || awake.wait());
        }
    }
}

/// One that's only on the screen, and is settled as it's left.
#[derive(Debug)]
pub struct Seen(Paid);

impl Drop for Seen {
    fn drop(&mut self) {
        self.0.settled();
    }
}

/// Written whole or not at all, and on the disk before this goes on.
fn write_down(folder: &Path, written: &Written) -> Result<()> {
    let mut new = tempfile::NamedTempFile::new_in(folder)?;
    serde_json::to_writer(&mut new, written)?;
    new.as_file().sync_all()?;
    new.persist(folder.join(ABOUT)).map_err(|e| e.error)?;
    #[cfg(unix)]
    File::open(folder)?.sync_all()?;
    Ok(())
}

/// It may have been paid for, and there's nothing to show for it: only that is
/// kept. Whether it is.
fn lose(folder: &Path, written: Written) -> bool {
    for gone in [SOUND, ANSWER] {
        let _ = std::fs::remove_file(folder.join(gone));
    }
    let lost = Written {
        lost: true,
        ..written
    };
    write_down(folder, &lost).is_ok()
}

fn read_back(folder: &Path) -> Option<Written> {
    serde_json::from_slice(&std::fs::read(folder.join(ABOUT)).ok()?).ok()
}

/// Whether all of the sound has gone, by how far curl says it is: what it
/// writes starts with how much of it all that is, out of 100. Any other way of
/// saying it is taken to mean that it has, as it may be paid for.
fn all_sent(folder: &Path) -> bool {
    let read = || -> std::io::Result<Vec<u8>> {
        let mut file = File::open(folder.join(GOING))?;
        let long = file.metadata()?.len();
        file.seek(SeekFrom::Start(long.saturating_sub(400)))?;
        let mut end = Vec::new();
        file.read_to_end(&mut end)?;
        Ok(end)
    };
    let end = read().unwrap_or_default();
    let end = String::from_utf8_lossy(&end);
    // Its headings come first, and then each line in place of the one before.
    let Some((_, last)) = end.rsplit_once('\r') else {
        return !end.trim().is_empty() && !end.contains("% Total");
    };
    let share = last.split_whitespace().next().unwrap_or_default();
    share.parse::<f32>().map_or(true, |share| share >= 100.0)
}

/// The same, before it's stopped. Curl only says how far it is once a second, so
/// the last of it can have gone since.
fn all_sent_by_now(folder: &Path) -> bool {
    all_sent(folder) || {
        std::thread::sleep(Duration::from_millis(1200));
        all_sent(folder)
    }
}

// ---- While it's sent ---------------------------------------------------

struct Current {
    pid: u32,
    folder: PathBuf,
    title: String,
}

fn current() -> std::sync::MutexGuard<'static, Option<Current>> {
    static CURRENT: Mutex<Option<Current>> = Mutex::new(None);
    CURRENT.lock().unwrap_or_else(PoisonError::into_inner)
}

fn left() -> std::sync::MutexGuard<'static, Option<String>> {
    static LEFT: Mutex<Option<String>> = Mutex::new(None);
    LEFT.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Transclip is being quit, by someone who means to. One that hasn't all gone
/// isn't sent. What to say of one that has, which is left to finish.
pub fn quitting() -> Option<String> {
    let current = current().take()?;
    if all_sent_by_now(&current.folder) {
        return Some(later(&current.title));
    }
    end(current.pid);
    cleanup::discard(&current.folder);
    None
}

fn later(title: &str) -> String {
    format!(
        "ElevenLabs is still transcribing {title}. It'll be saved when you next open Transclip."
    )
}

/// What to say of one that was just stopped, if it's been left to finish. Once.
pub fn just_left() -> Option<String> {
    let title = left().take()?;
    Some(format!(
        "ElevenLabs is still transcribing {title}, as it's paid for. It'll be saved when it's done."
    ))
}

// ---- What's been left --------------------------------------------------

/// How one that's been sent stands.
#[derive(Debug, PartialEq, Eq)]
pub enum Standing {
    /// It's with ElevenLabs, or its answer's here and not seen to yet.
    Going,
    /// It was cut off then, so it may have been paid for.
    Lost(u64),
}

fn folders(app: &Path) -> Vec<PathBuf> {
    let all = std::fs::read_dir(all_in(app)).into_iter().flatten();
    let all = all.flatten().map(|f| f.path());
    all.filter(|f| f.is_dir()).collect()
}

/// Nothing else has it: curl has ended, and no Transclip is seeing to it. It's
/// this one's for as long as what's given back is kept.
fn take(folder: &Path) -> Option<File> {
    let lock = File::open(folder.join(GOING)).ok()?;
    lock.try_lock().ok().map(|()| lock)
}

/// Whether the same thing has been sent before, and there's no transcript of
/// that yet.
pub fn standing(video: &VideoKey) -> Option<Standing> {
    standing_in(&transcribe::app_dir().ok()?, video)
}

fn standing_in(app: &Path, video: &VideoKey) -> Option<Standing> {
    let mut lost = None;
    for folder in folders(app) {
        match read_back(&folder) {
            Some(w) if w.about.video.id != *video => {}
            Some(w) if w.lost => lost = lost.max(Some(w.at)),
            Some(_) => return Some(Standing::Going),
            None => {}
        }
    }
    lost.map(Standing::Lost)
}

fn forget_lost(but: &Path, video: &VideoKey) {
    let app = but.parent().and_then(Path::parent);
    let all = app.map(folders).unwrap_or_default();
    for folder in all.into_iter().filter(|f| f != but) {
        let lost = read_back(&folder).is_some_and(|w| w.lost && w.about.video.id == *video);
        if lost {
            cleanup::discard(&folder);
        }
    }
}

/// As Transclip ends, with some left to finish.
pub fn still_going() -> Option<String> {
    let what = match going() {
        0 => return None,
        1 => "a transcript".to_string(),
        n => format!("{n} transcripts"),
    };
    Some(format!(
        "ElevenLabs is still working on {what}. It'll be saved when you next open Transclip."
    ))
}

/// Before one is sent: that it's already on its way, so it isn't to be sent
/// again.
pub fn on_its_way(title: &str) -> String {
    format!(
        "ElevenLabs is still transcribing {title} from before, so it wasn't sent again. It'll be saved when it's done."
    )
}

/// Before one is sent: that it may have been paid for already.
pub fn may_be_paid(at: u64) -> String {
    let day = Day::numbered((at / (24 * 60 * 60)) as i64).day_and_month();
    format!(
        "This was sent on {day} and cut off. That may have been charged for, so sending it again could cost twice."
    )
}

/// How many are still going.
pub fn going() -> usize {
    transcribe::app_dir().map_or(0, |app| going_in(&app))
}

fn going_in(app: &Path) -> usize {
    let all = folders(app).into_iter();
    all.filter(|f| read_back(f).is_some_and(|w| !w.lost) && take(f).is_none())
        .count()
}

/// See to those that have ended since they were left: save what they came to,
/// or say what went wrong. What there is to say.
pub fn finish(keep: &Keep, saving: &Saving) -> Vec<String> {
    let all = transcribe::app_dir().map(|app| folders(&app));
    let all = all.unwrap_or_default();
    if all.is_empty() {
        return Vec::new();
    }
    let library = Library::here().ok();
    let library = library.as_ref();
    all.into_iter()
        .filter_map(|folder| {
            let Some(_lock) = take(&folder) else {
                // Transclip ended as it was made, before there was anything in it.
                if !folder.join(GOING).exists() && is_old(&folder) {
                    cleanup::discard(&folder);
                }
                return None;
            };
            let (gone, said) = finish_one(&folder, keep, saving, library);
            if gone {
                cleanup::discard(&folder);
            }
            said
        })
        .collect()
}

fn is_old(folder: &Path) -> bool {
    let made = folder.metadata().and_then(|m| m.modified());
    made.is_ok_and(|at| {
        at.elapsed()
            .is_ok_and(|ago| ago > Duration::from_secs(3600))
    })
}

/// Whether it's done with, and what there is to say.
fn finish_one(
    folder: &Path,
    keep: &Keep,
    saving: &Saving,
    library: Option<&Library>,
) -> (bool, Option<String>) {
    let Some(written) = read_back(folder) else {
        // It was never sent. Or it was by another version, which may have been
        // answered: that's left for one that can read it.
        return (!folder.join(ABOUT).exists(), None);
    };
    let about = &written.about;
    let title = &about.title;
    if written.lost {
        return (now().saturating_sub(written.at) > REMEMBERED, None);
    }
    let _ = std::fs::remove_file(folder.join(SOUND));
    let end = how_it_ended(folder);
    let answer = scribe::read_answer(&folder.join(ANSWER)).unwrap_or_default();
    match (end.status, end.code) {
        _ if never_sent(end.code, &end) => {
            let why = why_it_ended(end.code, &end);
            return (true, Some(format!("{title} wasn't transcribed. {why}")));
        }
        // Half of an answer isn't one that can be read.
        (200, None | Some(0)) if !answer.is_empty() => {}
        (status @ 1.., None | Some(0)) if status != 200 => {
            let why = scribe::refused(status, &answer, scribe::key().as_ref());
            return (true, Some(format!("{title} wasn't transcribed. {why}")));
        }
        _ => {
            let said = format!(
                "The connection to ElevenLabs was cut off while it was transcribing {title}, so there's no transcript. It may still be charged for."
            );
            return (!lose(folder, written), Some(said));
        }
    }
    let site = about.site();
    let of = saver::Of {
        key: &about.video.id,
        title,
        site: &site,
        whose: about.channel.as_deref(),
    };
    let heard = match scribe::read_heard(answer, 0.0) {
        Ok(heard) if !heard.spoken.is_empty() || heard.whole => heard,
        Ok(Heard { answer: all, .. }) | Err(scribe::Unread { all, .. }) => {
            return match of.keep_answer(&all) {
                Ok(file) => (true, Some(unreadable(title, &file))),
                // Tried again next time.
                Err(_) => (false, None),
            };
        }
    };
    let Some(t) = about.transcript(&heard) else {
        if let Some(library) = library {
            let _ = library.nothing_said(about.video.id.as_str(), ELEVENLABS);
        }
        return (true, Some(format!("There's nothing said in {title}.")));
    };
    let Some(_) = keep.on() else {
        // History's off, so they're saved as files: they're nowhere else.
        return match of.keep_words(&t.clipboard_text(false, false), &heard.answer, heard.whole) {
            Ok(file) => (
                true,
                Some(format!(
                    "ElevenLabs finished {title}. It's in {}.",
                    crate::save::display(&file)
                )),
            ),
            Err(_) => (false, None),
        };
    };
    // It was saved, but Transclip ended before it could say so here. Any words of
    // its own may not have been.
    if keep.number_of(&about.video.id, &t).is_some() {
        if heard.whole {
            return (true, None);
        }
        let (said, kept) = of.some_missing(&heard.answer);
        return (kept, kept.then(|| format!("{title}: {said}")));
    }
    let same = |w: &Transcript| w.source == t.source && w.blocks == t.blocks;
    let waiting = |keep: &Keep| {
        let video = keep.key_for(&about.video.id, &t.url);
        keep.waiting(&video).iter().any(same)
    };
    if !waiting(keep) {
        cleanup::deliver(|| keep.save(&t, &about.video));
    }
    if keep.number_of(&about.video.id, &t).is_none() {
        // Another Transclip is saving. It's tried again, and this stays.
        return (false, None);
    }
    let mut said = vec![format!("ElevenLabs finished {title}. It's in History.")];
    let mut kept = true;
    if site == Site::Own {
        let (more, all) = beside(about, &t, &heard, saving, library);
        said.extend(more);
        kept = all;
    } else if !heard.whole {
        let (more, all) = of.some_missing(&heard.answer);
        said.push(more);
        kept = all;
    }
    (kept, Some(said.join(" ")))
}

const ELEVENLABS: &str = scribe::Model::ElevenLabs.name();

pub fn unreadable(title: &str, file: &Path) -> String {
    format!(
        "ElevenLabs answered about {title} in a way that Transclip can't read. What you paid for isn't lost: all of it is in {}.",
        crate::save::display(file)
    )
}

/// The files that go with one of their own, as when it's made there and then.
/// What there is to say, and whether every word that was paid for is somewhere.
fn beside(
    about: &About,
    t: &Transcript,
    heard: &Heard,
    saving: &Saving,
    library: Option<&Library>,
) -> (Vec<String>, bool) {
    let Some(library) = library else {
        return (Vec::new(), heard.whole);
    };
    let key = &about.video.id;
    if let Some(file) = about.file.as_deref().filter(|f| f.exists())
        && let Ok(facts) = media::probe(file)
    {
        let _ = saver::made_from(file, key, &facts, library, None);
    }
    let which = &saving.papers;
    if !(which.text || which.subtitles || which.original || !heard.whole) {
        return (Vec::new(), true);
    }
    let papers = Papers {
        by: ELEVENLABS,
        text: t.clipboard_text(false, false),
        spoken: &t.spoken,
        answer: Some((&heard.answer, None)),
        whole: heard.whole,
    };
    let joined = saver::is_joined(key, library);
    match saver::home_of(key, &about.title, joined, saving, library) {
        Ok(folder) => {
            let (_, said, kept) = papers.save(&folder, which);
            (said, kept)
        }
        Err(e) => (
            vec![format!("Couldn't save its files: {e:#}.")],
            heard.whole,
        ),
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn about(key: &str) -> About {
        About {
            video: Video {
                id: VideoKey::kept_as(key),
                link: "~/Beach day.mp4".into(),
                channel_id: None,
                language: Some("en".into()),
                had_nothing: vec![crate::history::Place::Captions],
            },
            title: "Beach day".into(),
            channel: None,
            url: "~/Beach day.mp4".into(),
            length: Some(60.0),
            chapters: vec![Chapter {
                start: 1.5,
                title: "The sea".into(),
            }],
            file: None,
            model: "elevenlabs/scribe_v3".into(),
        }
    }

    fn sent(app: &Path, key: &str, lost: bool, at: u64) -> Paid {
        let paid = Paid::new_in(app).unwrap();
        cleanup::unregister(&paid.folder);
        let about = about(key);
        write_down(&paid.folder, &Written { about, at, lost }).unwrap();
        paid
    }

    #[test]
    fn only_its_owner_can_open_what_is_kept() {
        let app = tempfile::tempdir().unwrap();
        let paid = sent(app.path(), "file 1", false, 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for folder in [&paid.folder, &all_in(app.path())] {
                let mode = folder.metadata().unwrap().permissions().mode();
                assert_eq!(mode & 0o777, 0o700, "{folder:?}");
            }
        }
        let back = read_back(&paid.folder).unwrap();
        assert_eq!(
            format!("{:?}", back.about),
            format!("{:?}", about("file 1"))
        );
        assert!(!back.lost);
        paid.settled();
        assert!(folders(app.path()).is_empty());
    }

    /// One that's going is told from one that was lost, and from another's.
    #[test]
    fn how_one_stands_is_told_by_what_it_is_of() {
        let app = tempfile::tempdir().unwrap();
        let app = app.path();
        let of = |key| standing_in(app, &VideoKey::kept_as(key));
        assert_eq!(of("file 1"), None);
        let going = sent(app, "file 1", false, 5);
        let _older = sent(app, "file 2", true, 7);
        let _newer = sent(app, "file 2", true, 9);
        assert_eq!(of("file 1"), Some(Standing::Going));
        assert_eq!(of("file 2"), Some(Standing::Lost(9)));
        assert_eq!(of("file 3"), None);
        // It's locked for as long as something has it.
        assert_eq!(going_in(app), 1);
        assert!(take(&going.folder).is_none());
        let folder = going.folder.clone();
        drop(going);
        assert_eq!(going_in(app), 0);
        assert!(take(&folder).is_some());
        // Ended, but not seen to yet: it isn't to be sent again.
        assert_eq!(of("file 1"), Some(Standing::Going));
    }

    /// Agreed to in two at once, it's only sent by the first.
    #[test]
    fn what_is_on_its_way_is_not_sent_by_another() {
        let app = tempfile::tempdir().unwrap();
        let first = sent(app.path(), "file 1", false, 5);
        let second = Paid::new_in(app.path()).unwrap();
        // It isn't even tried, so it doesn't matter that this is no address.
        let said = second.send(&about("file 1"), "url = \"none\"\n", &Show::lines());
        assert!(said.unwrap_err().to_string().contains("wasn't sent again"));
        assert_eq!(folders(app.path()), std::slice::from_ref(&first.folder));
    }

    /// However close together they're agreed to.
    #[test]
    fn only_one_of_many_at_once_is_sent() {
        for _ in 0..40 {
            let app = tempfile::tempdir().unwrap();
            let start = std::sync::Barrier::new(8);
            let claimed = std::thread::scope(|s| {
                let one = || {
                    let paid = Paid::new_in(app.path()).unwrap();
                    let about = about("file 1");
                    start.wait();
                    let done = paid.claim(&Written {
                        about,
                        at: 5,
                        lost: false,
                    });
                    (done.is_ok(), paid)
                };
                let all: Vec<_> = (0..8).map(|_| s.spawn(one)).collect();
                let all: Vec<_> = all.into_iter().map(|t| t.join().unwrap()).collect();
                all.iter().filter(|(done, _)| *done).count()
            });
            assert_eq!(claimed, 1);
        }
    }

    /// What can't be read may have been paid for, so it's left alone.
    #[test]
    fn one_from_another_version_is_not_deleted() {
        let app = tempfile::tempdir().unwrap();
        let paid = sent(app.path(), "file 1", false, 5);
        let keep = Keep::none();
        let saving = Saving::default();
        std::fs::write(paid.folder.join(ABOUT), "{\"new\":1}").unwrap();
        assert!(!finish_one(&paid.folder, &keep, &saving, None).0);
        // With nothing said of it, it never went.
        std::fs::remove_file(paid.folder.join(ABOUT)).unwrap();
        assert!(finish_one(&paid.folder, &keep, &saving, None).0);
    }

    /// As curl writes it, and as anything else might.
    #[test]
    fn how_much_has_gone_is_told_from_what_curl_writes() {
        let head = "  % Total    % Received % Xferd  Average Speed   Time\n                                 Dload  Upload\n";
        let app = tempfile::tempdir().unwrap();
        for (written, all) in [
            ("", false),
            (head, false),
            (&format!("{head}\r  0     0    0     0    0     0"), false),
            (&format!("{head}\r 97 5859k    0     0   97 5696k"), false),
            (
                &format!("{head}\r 97 5859k\r100 5859k    0     0  100 5859k"),
                true,
            ),
            (
                &format!("{head}\r100 5859k    0     2  100\ncurl: (56) cut"),
                true,
            ),
            (&format!("{}\r 12 5859k", "x".repeat(900)), false),
            // It may be paid for, as far as can be told.
            ("sending, in some new way", true),
        ] {
            std::fs::write(app.path().join(GOING), written).unwrap();
            assert_eq!(all_sent(app.path()), all, "{written:?}");
        }
    }

    #[test]
    fn what_never_went_is_not_said_to_be_paid_for() {
        let app = tempfile::tempdir().unwrap();
        for (said, code, never) in [
            ("000 0 6", Some(6), true),
            ("000 0 28", Some(28), true),
            ("000 0 35", Some(35), true),
            ("000 812 56", Some(56), false),
            ("000 812 28", Some(28), false),
            // Older ones say less, and one that's made to end says nothing.
            ("000", Some(7), true),
            ("000", Some(56), false),
            ("", None, false),
            ("200 812 0", Some(0), false),
        ] {
            std::fs::write(app.path().join(ENDED), said).unwrap();
            let end = how_it_ended(app.path());
            assert_eq!(never_sent(code, &end), never, "{said:?}");
            let cut = why_it_ended(code, &end).contains("charged");
            assert!(!(never && cut), "{said:?}");
        }
    }
}
