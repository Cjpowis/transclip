//! The history as a run uses it: open if it can be, done without if not, and
//! what went wrong said once, at the end.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::Transcript;
use crate::again::{self, Choice, Now};
use crate::dates::Day;
use crate::history::{self, History, Keeping, Late, Listed, Made, Mark, Trouble, Video, VideoKey};
use crate::home::{RECENT, Recent};
use crate::platform::Site;
use crate::progress::{AMBER, RESET};
use crate::question::Question;

/// Said when an answer couldn't be written down, and by the time it could,
/// another copy of Transclip had been answered since.
const SAID_ELSEWHERE: &str = "Another Transclip was answered at the same time, so its answer about a history is the one kept";

pub struct Keep {
    history: Option<History>,
    /// What was said in this run about keeping one. It's written down as well,
    /// if it can be.
    answer: Option<bool>,
    /// What went wrong with it.
    wrong: Mutex<Wrong>,
    /// Transcripts that couldn't be saved yet: another copy of Transclip may
    /// have been saving. Each is tried once more at the end.
    unsaved: Mutex<Vec<Unsaved>>,
    /// What's in the bin to be wiped once the next one of the same video is
    /// saved in its place, and which that is.
    replacing: Mutex<Option<(VideoKey, Vec<i64>)>>,
}

struct Unsaved {
    t: Transcript,
    video: Video,
    /// When it was made: it's kept as it would have been then.
    made: Made,
}

impl Unsaved {
    /// Whether it's `t`, of `video`: the same words at the same times.
    fn is(&self, video: &VideoKey, t: &Transcript) -> bool {
        self.video.id == *video && self.t.source == t.source && self.t.blocks == t.blocks
    }
}

/// The first of each, from what matters most. One of them is said.
#[derive(Default)]
struct Wrong {
    /// A transcript couldn't be saved. Said until each that couldn't is.
    not_saved: Option<String>,
    /// One was given up on: what's said about it stays.
    lost: bool,
    /// What was said couldn't be written down yet, and when it was said.
    not_written: Option<(String, Late)>,
    /// What was said here was outranked by an answer in another Transclip.
    outranked: bool,
    other: Option<String>,
}

impl Keep {
    /// Not if there's no history yet: then nothing's been said to keep one,
    /// so there's nothing to keep, and no file is made. For a run that doesn't
    /// ask.
    pub fn open_if_there() -> Keep {
        match history::path() {
            Some(path) if !path.try_exists().unwrap_or(true) => Keep {
                history: None,
                answer: None,
                wrong: Mutex::default(),
                unsaved: Mutex::default(),
                replacing: Mutex::default(),
            },
            _ => Keep::open(),
        }
    }

    /// Nowhere, so that a test can't open this person's own.
    #[cfg(test)]
    pub fn none() -> Keep {
        Keep {
            history: None,
            answer: None,
            wrong: Mutex::default(),
            unsaved: Mutex::default(),
            replacing: Mutex::default(),
        }
    }

    pub fn open() -> Keep {
        let mut keep = Keep {
            history: None,
            answer: None,
            wrong: Mutex::default(),
            unsaved: Mutex::default(),
            replacing: Mutex::default(),
        };
        keep.history = history::path()
            .and_then(|path| keep.unless("Couldn't open your history", History::open(&path)));
        keep
    }

    /// The history, if new transcripts are kept in it: it's been said to keep
    /// them, and not since not to.
    pub fn on(&self) -> Option<&History> {
        self.read(self.keeping()).flatten()
    }

    /// The same, or why that can't be told.
    fn keeping(&self) -> Result<Option<&History>, Trouble> {
        let Some(history) = self.history.as_ref() else {
            return Ok(None);
        };
        Ok(match self.answer {
            Some(false) => None,
            // Saving writes it down.
            Some(true) if self.wrong().not_written.is_some() => Some(history),
            _ => history.on()?.then_some(history),
        })
    }

    /// The history, to look at, whether or not new ones are kept: what's there
    /// can always be opened, searched and deleted.
    pub fn kept(&self) -> Option<&History> {
        self.history.as_ref()
    }

    /// How many transcripts there are, and the last, if that can be told.
    pub fn kept_so_far(&self) -> Option<(usize, Option<Mark>)> {
        self.read(self.kept()?.kept_so_far())
    }

    /// Delete the transcripts up to and including `last`: those that were
    /// there when it was asked. A No not yet written down goes with them.
    pub fn delete_up_to(&self, last: &Mark) {
        let Some(history) = self.kept() else {
            return;
        };
        let late = self.late(false);
        let done = history.delete_up_to(last, late.as_ref());
        if let Some(written) = self.unless("Couldn't delete your transcripts", done)
            && late.is_some()
        {
            self.written(written);
        }
    }

    /// A late answer has been tried: written, or something said since stands.
    fn written(&self, written: bool) {
        let mut wrong = self.wrong();
        wrong.not_written = None;
        wrong.outranked |= !written;
    }

    /// An answer given in this run that couldn't be written down yet, if it
    /// was `on`.
    fn late(&self, on: bool) -> Option<Late> {
        let late = self
            .wrong()
            .not_written
            .as_ref()
            .map(|(_, late)| late.clone());
        late.filter(|_| self.answer == Some(on))
    }

    /// What was asked for, unless something went wrong, which is remembered.
    fn unless<T>(&self, what: &str, done: Result<T, Trouble>) -> Option<T> {
        done.map_err(|e| {
            self.wrong().other.get_or_insert(format!("{what}: {e}"));
        })
        .ok()
    }

    fn wrong(&self) -> MutexGuard<'_, Wrong> {
        self.wrong.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn read<T>(&self, done: Result<T, Trouble>) -> Option<T> {
        self.unless("Couldn't read your history", done)
    }

    /// Whether to ask about keeping one. Not if it couldn't be turned off.
    pub fn should_ask(&self) -> bool {
        self.history
            .as_ref()
            .and_then(|h| self.read(h.asked()))
            .is_some_and(|asked| !asked)
    }

    pub fn turn(&mut self, on: bool) {
        self.answer = Some(on);
        let Some(history) = &self.history else {
            return;
        };
        let at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
        // What's there now, for writing this down later if it can't be now.
        // If that can't be told, only if nothing's there then.
        let seen = history.said_when().unwrap_or(Some(String::new()));
        if let Err(e) = history.turn(on, at) {
            let words = format!("Couldn't save your answer: {e}. You'll be asked again next time");
            self.wrong().not_written = Some((words, Late { at, seen }));
        }
    }

    /// What was said may be able to be written down by now, so that the next
    /// run goes by it, and one with --print, which doesn't ask. If something's
    /// been said in another copy of Transclip since it was said here, that
    /// stands. Not if History has been deleted since it was opened: writing
    /// it would make the file again. It's still said that it couldn't be, and
    /// it's asked again next time.
    pub fn write_answer(&self) {
        if self.deleted() {
            return;
        }
        let late = self
            .wrong()
            .not_written
            .as_ref()
            .map(|(_, late)| late.clone());
        if let Some(late) = late
            && let Some(history) = &self.history
            && let Some(on) = self.answer
            && let Ok(written) = history.turn_unless_said_since(on, &late)
        {
            self.written(written);
        }
    }

    /// `finish_while`, trying each one.
    #[cfg(test)]
    pub fn finish(&self) {
        self.finish_while(|| true);
    }

    /// As Transclip ends: the answer as `write_answer`, then each transcript
    /// that couldn't be saved is tried once more. Not before: the screen would
    /// stop for it, and the other program is likely still saving. Each is
    /// tried only while `go_on` says so: a run being stopped starts no new
    /// save (audit B1). One not tried is still said not to have been saved,
    /// for the reason it couldn't be when it was made.
    pub fn finish_while(&self, go_on: impl Fn() -> bool) {
        self.write_answer();
        let mut unsaved = std::mem::take(&mut *self.unsaved());
        let mut all_saved = true;
        // History deleted while one waited: saving it would make the file
        // again. It's said that it couldn't be saved, as it was.
        if !unsaved.is_empty() && self.deleted() {
            unsaved.clear();
            all_saved = false;
        }
        // Once `go_on` says no, none is tried, and the words said when it
        // couldn't be saved stand.
        let mut stopped = false;
        let tried = each_until_one_fails(&unsaved, |u| {
            if !go_on() {
                stopped = true;
                return Err(String::new());
            }
            self.try_to_save(&u.t, &u.video, Some(u.made)).map(drop)
        });
        if let Err(words) = tried {
            // Why it can't be now, which may not be why it couldn't be.
            if !stopped {
                self.wrong().not_saved = Some(words);
            }
            all_saved = false;
        }
        let mut wrong = self.wrong();
        wrong.lost |= !all_saved;
        if !wrong.lost {
            wrong.not_saved = None;
        }
    }

    /// Save a finished transcript, if they're being kept. If it can't be yet,
    /// it's tried again at the end (see `finish`), and until then it's said
    /// that it couldn't be.
    pub fn save(&self, t: &Transcript, video: &Video) {
        let asked = &video.id;
        let video = &Video {
            id: self.key_for(&video.id, &t.url),
            ..video.clone()
        };
        let at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
        // Only for the video it was said of.
        let replacing = self
            .replacing()
            .take_if(|(key, _)| key == asked || *key == video.id);
        let saved = self.try_to_save(t, video, None);
        // Not if it isn't kept, as when that's been turned off meanwhile.
        if saved == Ok(true)
            && let Some((_, ids)) = replacing
            && !ids.is_empty()
            && let Some(history) = self.kept()
        {
            self.changed_to(history.wipe(&ids));
        }
        if let Err(words) = saved {
            self.wrong().not_saved.get_or_insert(words);
            // Reading isn't held up by another copy saving. If it can't be
            // read, no choice is undone.
            let chosen = self
                .kept()
                .and_then(|h| h.chosen_copy(&video.id).ok())
                .flatten();
            self.unsaved().push(Unsaved {
                t: t.clone(),
                video: video.clone(),
                made: Made { at, chosen },
            });
        }
    }

    /// Whether it was saved, or isn't to be; or what to say about why it couldn't be. `made`:
    /// it's being tried again, and was made then. If whether they're kept
    /// can't be told, it's one that couldn't be saved.
    fn try_to_save(
        &self,
        t: &Transcript,
        video: &Video,
        made: Option<Made>,
    ) -> Result<bool, String> {
        let couldnt = |e: &dyn std::fmt::Display| format!("Couldn't save to your history: {e}");
        let history = match self.keeping() {
            Ok(Some(history)) => history,
            Ok(None) => return Ok(false),
            Err(e) => return Err(couldnt(&e)),
        };
        // A yes said in this run that couldn't be written down yet.
        let late = self.late(true);
        let saved = match made {
            None => history.save_saying_yes(t, video, late.as_ref()),
            Some(made) => history.save_made_at(t, video, late.as_ref(), made),
        };
        match saved {
            Ok(kept) => {
                if late.is_some() && self.read(history.on()) == Some(true) {
                    self.wrong().not_written = None;
                }
                Ok(kept)
            }
            Err(e) => Err(couldnt(&e)),
        }
    }

    fn replacing(&self) -> MutexGuard<'_, Option<(VideoKey, Vec<i64>)>> {
        self.replacing
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Put one back from the bin. Whether it could be.
    pub fn restore(&self, id: i64) -> bool {
        self.kept().is_some_and(|history| {
            let done = history.restore(&[id]);
            let ok = done.is_ok();
            self.changed_to(done);
            ok
        })
    }

    /// The next one saved takes the place of those of `video` in the bin.
    pub fn replace_binned(&self, video: &VideoKey) {
        let ids = self
            .kept()
            .and_then(|history| self.read(history.binned_ids(video)));
        *self.replacing() = Some((video.clone(), ids.unwrap_or_default()));
    }

    /// They went back instead, or it's being done another way.
    pub fn replace_nothing(&self) {
        *self.replacing() = None;
    }

    /// Try to save those that couldn't be when they were made. Whether there
    /// are none left. If one still can't be, the others wait with it.
    pub fn save_waiting(&self) -> bool {
        let mut waiting = self.unsaved();
        if waiting.is_empty() {
            return true;
        }
        // Saving one would make the file again.
        if self.deleted() {
            return false;
        }
        while let Some(u) = waiting.first() {
            if let Err(words) = self.try_to_save(&u.t, &u.video, Some(u.made)) {
                self.wrong().not_saved = Some(words);
                return false;
            }
            waiting.remove(0);
        }
        let mut wrong = self.wrong();
        if !wrong.lost {
            wrong.not_saved = None;
        }
        true
    }

    /// The transcripts of a video that are still to be saved.
    pub fn waiting(&self, video: &VideoKey) -> Vec<Transcript> {
        let of_it = |u: &&Unsaved| u.video.id == *video;
        self.unsaved()
            .iter()
            .filter(of_it)
            .map(|u| u.t.clone())
            .collect()
    }

    /// The number of one that's in History, by what it's of and what it says.
    /// None, if it isn't there yet.
    pub fn number_of(&self, video: &VideoKey, t: &Transcript) -> Option<i64> {
        let history = self.on()?;
        let video = self.key_for(video, &t.url);
        if self.unsaved().iter().any(|u| u.is(&video, t)) {
            return None;
        }
        let copies = history.copies(&video).ok()?;
        let same = |c: &&history::Copy| {
            let model = c.model.as_deref();
            let sent = model.and_then(crate::scribe::who).is_some();
            let joined = model.and_then(crate::transcribe::joined).is_some();
            c.words == t.words()
                && sent == matches!(t.source, crate::Source::Online { .. })
                && joined == matches!(t.source, crate::Source::Joined(_))
                && history.says(c.id, t).unwrap_or(false)
        };
        copies.iter().filter(same).map(|c| c.id).max()
    }

    /// One that's still to be saved isn't wanted any more.
    pub fn drop_waiting(&self, video: &VideoKey, t: &Transcript) {
        let video = self.key_for(video, &t.url);
        let mut waiting = self.unsaved();
        if let Some(at) = waiting.iter().rposition(|u| u.is(&video, t)) {
            waiting.remove(at);
        }
    }

    /// Whether the history's file has been deleted since it was opened.
    fn deleted(&self) -> bool {
        self.history.as_ref().is_some_and(History::deleted)
    }

    fn unsaved(&self) -> MutexGuard<'_, Vec<Unsaved>> {
        self.unsaved.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn changed(&self, done: Result<(), Trouble>) {
        self.unless("Couldn't change your history", done);
    }

    pub fn recent(&self) -> Recent {
        self.kept()
            .and_then(|history| {
                self.read((|| {
                    let pinned = history.of_videos(&history.pins()?)?;
                    let ids: Vec<i64> = pinned.iter().map(|r| r.id).collect();
                    let rows: Vec<Listed> = history
                        .recent(RECENT + ids.len())?
                        .into_iter()
                        .filter(|r| !ids.contains(&r.id))
                        .collect();
                    let ids: Vec<i64> = pinned.iter().chain(rows.iter()).map(|r| r.id).collect();
                    let copies = history.copy_counts(&ids)?;
                    Ok(Recent {
                        pinned,
                        rows,
                        count: history.count()?,
                        today: Some(history.today()?),
                        words: history.words()?,
                        bytes: history.bytes(),
                        last: history.recent(1)?.first().map(|r| r.when),
                        files: Vec::new(),
                        cleared: false,
                        copies,
                    })
                })())
            })
            .unwrap_or_default()
    }

    /// The copies that aren't the one to use of their video.
    pub fn other_copies(&self) -> Vec<i64> {
        self.kept()
            .and_then(|history| self.read(history.other_copies()))
            .unwrap_or_default()
    }

    pub fn delete_ids(&self, ids: &[i64]) {
        if let Some(history) = self.kept() {
            self.changed_to(history.delete_ids(ids));
        }
    }

    /// Put one copy in the bin, and no other. Whether it could be.
    pub fn bin_copy(&self, id: i64) -> bool {
        self.bin(|_| Ok(vec![id]))
    }

    /// Put just this transcript of a video in the bin; or if it's still to be
    /// saved, don't save it. Never another of the same video.
    pub fn bin_this(&self, video: &VideoKey, t: &Transcript) -> bool {
        match self.number_of(video, t) {
            Some(id) => self.bin_copy(id),
            None => {
                self.drop_waiting(video, t);
                true
            }
        }
    }

    fn bin(&self, which: impl Fn(&History) -> Result<Vec<i64>, Trouble>) -> bool {
        let Some(history) = self.kept() else {
            return false;
        };
        let done = which(history).and_then(|ids| history.bin_ids(&ids));
        let ok = done.is_ok();
        self.changed_to(done);
        ok
    }

    /// Wipe what's been in the bin for long enough.
    pub fn clear_out(&self, keeping: &Keeping) {
        if let Some(history) = self.kept() {
            self.changed_to(history.clear_out(keeping).map(|_| ()));
        }
    }

    /// Nothing pinned any more.
    pub fn clear_pins(&self) {
        if let Some(history) = self.kept() {
            self.changed_to(history.set_pins(&[]));
        }
    }

    /// How many tidying up after `days` days would delete.
    pub fn older_than(&self, days: u32) -> usize {
        self.kept()
            .and_then(|history| {
                self.read(
                    history
                        .pins()
                        .and_then(|pins| history.older_than(days, &pins)),
                )
            })
            .map_or(0, |ids| ids.len())
    }

    /// Delete those older than `days` days, leaving pinned videos; nothing
    /// for 0.
    pub fn tidy(&self, days: u32) {
        let Some(history) = self.kept().filter(|_| days > 0) else {
            return;
        };
        let done = history
            .pins()
            .and_then(|pins| history.older_than(days, &pins))
            .and_then(|ids| history.delete_ids(&ids));
        self.changed_to(done);
    }

    fn changed_to<T>(&self, done: Result<T, Trouble>) -> Option<T> {
        self.unless("Couldn't change your history", done)
    }

    /// What a video's copies are kept under (see `History::key_for`): `key`,
    /// if that can't be told.
    pub fn key_for(&self, key: &VideoKey, url: &str) -> VideoKey {
        self.kept()
            .and_then(|history| self.read(history.key_for(key, url)))
            .unwrap_or_else(|| key.clone())
    }

    /// If the video is in the history already, what to ask about it, and
    /// what each answer does. `link` is what was pasted, on `site`.
    pub fn already_have(
        &self,
        video: &VideoKey,
        link: &str,
        site: &Site,
        now: impl FnOnce(Day) -> Now,
        back: bool,
        keeping: &Keeping,
    ) -> Option<(Question, Vec<Choice>)> {
        self.replace_nothing();
        let history = self.on()?;
        let copies = self.read(history.copies(video))?;
        let today = self.read(history.today())?;
        if copies.is_empty() {
            let old = self.read(history.binned_of(video))??;
            return Some(again::in_the_bin(&old, keeping, today, back));
        }
        again::question(&copies, link, site, now(today), back)
    }

    /// What went wrong, for the terminal once the screen has closed.
    pub fn trouble(&self) -> String {
        let wrong = self.wrong();
        let not_written = wrong.not_written.as_ref().map(|(words, _)| words.clone());
        let outranked = wrong.outranked.then(|| SAID_ELSEWHERE.to_string());
        let first = [&wrong.not_saved, &not_written, &outranked, &wrong.other];
        let said = first.into_iter().flatten().next();
        said.map_or(String::new(), |words| format!("{AMBER}!{RESET} {words}\n"))
    }
}

/// Each in turn, until one fails: the rest would each wait as long, for the
/// same reason. What's said about the one that failed.
fn each_until_one_fails<T>(
    all: &[T],
    mut save: impl FnMut(&T) -> Result<(), String>,
) -> Result<(), String> {
    all.iter().try_for_each(&mut save)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Said at 14:00 on the 26th of November 2026, with nothing written down
    /// then.
    const LATE: Late = Late {
        at: 1_795_701_600_000,
        seen: None,
    };

    /// An answer that couldn't be written down is said before smaller trouble.
    /// Once it's written, only that goes: the rest is still said.
    #[test]
    fn an_answer_written_down_at_the_end_is_no_longer_said() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("transclip.db");
        let keep = Keep {
            history: Some(History::open(&path).unwrap()),
            answer: Some(false),
            wrong: Mutex::default(),
            unsaved: Mutex::default(),
            replacing: Mutex::default(),
        };
        keep.wrong().other = Some("Couldn't read your history: smaller".into());
        keep.wrong().not_written = Some(("Couldn't save your answer: busy".into(), LATE));
        assert!(keep.trouble().contains("busy"), "{}", keep.trouble());
        keep.finish();
        let said = keep.trouble();
        assert!(said.contains("smaller") && !said.contains("busy"), "{said}");
        assert!(!History::open(&path).unwrap().on().unwrap());
    }

    /// Nothing new is kept until it's been said to, and not once it's been said
    /// not to. What's there can still be looked at.
    #[test]
    fn nothing_is_kept_until_it_is_said_to() {
        let dir = tempfile::tempdir().unwrap();
        let mut keep = Keep {
            history: Some(History::open(&dir.path().join("transclip.db")).unwrap()),
            answer: None,
            wrong: Mutex::default(),
            unsaved: Mutex::default(),
            replacing: Mutex::default(),
        };
        assert!(keep.on().is_none());
        keep.turn(true);
        assert!(keep.on().is_some());
        keep.turn(false);
        assert!(keep.on().is_none());
        assert!(keep.kept().is_some());
    }

    /// One kept, and then nothing said about keeping them, as a file from a
    /// test build can be.
    fn kept_before_it_was_asked() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("transclip.db");
        let history = History::open(&path).unwrap();
        history.turn(true, LATE.at).unwrap();
        let t = Transcript {
            title: "Bridges".into(),
            channel: None,
            url: "https://youtu.be/abc123XYZ_0".into(),
            duration: None,
            source: crate::Source::Parakeet,
            blocks: vec![crate::text::Block::Para {
                start: 0.0,
                text: "cables".into(),
            }],
            spoken: Default::default(),
        };
        let video = Video {
            id: VideoKey::youtube("abc123XYZ_0").unwrap(),
            link: t.url.clone(),
            channel_id: None,
            language: None,
            had_nothing: Vec::new(),
        };
        history.save_saying_yes(&t, &video, None).unwrap();
        drop(history);
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute("DELETE FROM settings", [])
            .unwrap();
        (dir, path)
    }

    fn words_of(key: &str, words: &str) -> (Transcript, Video) {
        let t = Transcript {
            title: "Beach day".into(),
            channel: None,
            url: "~/Movies/Beach day.mp4".into(),
            duration: None,
            source: crate::Source::Parakeet,
            blocks: vec![crate::text::Block::Para {
                start: 0.0,
                text: words.into(),
            }],
            spoken: Default::default(),
        };
        let video = Video {
            id: VideoKey::file(key),
            link: t.url.clone(),
            channel_id: None,
            language: None,
            had_nothing: Vec::new(),
        };
        (t, video)
    }

    fn keeping_at(path: &std::path::Path) -> Keep {
        let history = History::open(path).unwrap();
        history.turn(true, LATE.at).unwrap();
        Keep {
            history: Some(history),
            answer: None,
            wrong: Mutex::default(),
            unsaved: Mutex::default(),
            replacing: Mutex::default(),
        }
    }

    /// Another program has History, so the new one's still waiting to be saved
    /// when it's deleted. The old one isn't what was meant.
    #[test]
    fn deleting_one_that_is_still_to_be_saved_leaves_the_old_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("transclip.db");
        let keep = keeping_at(&path);
        let (old, video) = words_of("a", "the good one");
        let (new, _) = words_of("a", "the bad one");
        keep.save(&old, &video);
        let other = rusqlite::Connection::open(&path).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        keep.save(&new, &video);
        other.execute_batch("COMMIT").unwrap();
        assert_eq!(keep.waiting(&video.id).len(), 1);
        assert!(keep.bin_this(&video.id, &new));
        keep.save_waiting();
        let history = keep.kept().unwrap();
        assert!(history.binned().unwrap().is_empty());
        assert_eq!(history.copies(&video.id).unwrap().len(), 1);
        assert!(keep.number_of(&video.id, &old).is_some());
        // And once it's there, it's that one.
        keep.save(&new, &video);
        assert!(keep.bin_this(&video.id, &new));
        assert!(keep.number_of(&video.id, &old).is_some());
        assert!(keep.number_of(&video.id, &new).is_none());
    }

    /// "Delete the old one" is said of one video, and is only ever for that.
    #[test]
    fn only_the_one_it_was_said_of_is_replaced_in_the_bin() {
        let dir = tempfile::tempdir().unwrap();
        let keep = keeping_at(&dir.path().join("transclip.db"));
        let ((a, of_a), (b, of_b)) = (words_of("a", "one"), words_of("b", "two"));
        keep.save(&a, &of_a);
        assert!(keep.bin_this(&of_a.id, &a));
        let binned = || keep.kept().unwrap().binned().unwrap().len();
        // Another's made first: they went back, and chose that.
        keep.replace_binned(&of_a.id);
        keep.save(&b, &of_b);
        assert_eq!(binned(), 1);
        // Going back undoes it.
        keep.replace_nothing();
        keep.save(&a, &of_a);
        assert_eq!(binned(), 1);
        keep.replace_binned(&of_a.id);
        keep.save(&a, &of_a);
        assert_eq!(binned(), 0);
    }

    /// History's turned off in another Transclip meanwhile: the new one isn't
    /// kept, so the old one has to be.
    #[test]
    fn the_old_one_is_only_wiped_once_the_new_one_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("transclip.db");
        let keep = keeping_at(&path);
        let (t, video) = words_of("a", "one");
        keep.save(&t, &video);
        assert!(keep.bin_this(&video.id, &t));
        keep.replace_binned(&video.id);
        let other = History::open(&path).unwrap();
        other.turn(false, LATE.at + 1000).unwrap();
        keep.save(&t, &video);
        let history = keep.kept().unwrap();
        assert!(history.copies(&video.id).unwrap().is_empty());
        assert_eq!(history.binned().unwrap().len(), 1);
    }

    /// Two transcripts of a video can have as many words as each other.
    #[test]
    fn one_waiting_is_never_taken_for_another_as_long() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("transclip.db");
        let keep = keeping_at(&path);
        let ((old, video), (new, _)) = (words_of("a", "one two"), words_of("a", "six ten"));
        keep.save(&old, &video);
        let first = keep.number_of(&video.id, &old);
        assert!(first.is_some());
        let other = rusqlite::Connection::open(&path).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        keep.save(&new, &video);
        assert_eq!(keep.number_of(&video.id, &new), None);
        // Nor is one that says just the same, until it's there.
        keep.save(&old, &video);
        assert_eq!(keep.number_of(&video.id, &old), None);
        // And the one that isn't wanted is the one that's dropped.
        keep.drop_waiting(&video.id, &old);
        other.execute_batch("COMMIT").unwrap();
        assert!(keep.save_waiting());
        assert_eq!(keep.number_of(&video.id, &old), first);
        let second = keep.number_of(&video.id, &new);
        assert!(second.is_some() && second != first);
    }

    /// Another program has the file for a while: what's made meanwhile is still
    /// known of, and saved as soon as it can be.
    #[test]
    fn what_cannot_be_saved_yet_waits_and_is_known_of() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("transclip.db");
        let keep = keeping_at(&path);
        let other = rusqlite::Connection::open(&path).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        let (t, video) = words_of("a", "one two");
        let (unwanted, _) = words_of("a", "three");
        keep.save(&t, &video);
        keep.save(&unwanted, &video);
        assert_eq!(keep.waiting(&video.id).len(), 2);
        assert!(keep.waiting(&VideoKey::file("b")).is_empty());
        assert!(!keep.save_waiting() && !keep.trouble().is_empty());
        keep.drop_waiting(&video.id, &unwanted);
        other.execute_batch("COMMIT").unwrap();
        assert!(keep.save_waiting() && keep.trouble().is_empty());
        assert!(keep.waiting(&video.id).is_empty());
        let copies = keep.kept().unwrap().copies(&video.id).unwrap();
        assert_eq!(copies.iter().map(|c| c.words).collect::<Vec<_>>(), [2]);
        assert_eq!(keep.number_of(&video.id, &t), Some(copies[0].id));
        assert_eq!(keep.number_of(&video.id, &unwanted), None);
        // Not made again by a run that ends.
        keep.finish();
        assert_eq!(keep.kept().unwrap().copies(&video.id).unwrap().len(), 1);
    }

    /// "Delete them", with a No not yet written down: it's written with them.
    #[test]
    fn deleting_them_writes_down_a_late_no() {
        let (_dir, path) = kept_before_it_was_asked();
        let keep = Keep {
            history: Some(History::open(&path).unwrap()),
            answer: Some(false),
            wrong: Mutex::default(),
            unsaved: Mutex::default(),
            replacing: Mutex::default(),
        };
        keep.wrong().not_written = Some(("Couldn't save your answer: busy".into(), LATE));
        let (n, last) = keep.kept_so_far().unwrap();
        assert_eq!(n, 1);
        keep.delete_up_to(&last.unwrap());
        let again = History::open(&path).unwrap();
        assert_eq!(again.count().unwrap(), 0);
        assert!(again.asked().unwrap() && !again.on().unwrap());
        assert_eq!(keep.trouble(), "");
    }

    /// An answer written down late that something said since outranks is
    /// said, not lost without a word.
    #[test]
    fn an_answer_outranked_by_one_since_is_said() {
        let (_dir, path) = kept_before_it_was_asked();
        let keep = Keep {
            history: Some(History::open(&path).unwrap()),
            answer: Some(true),
            wrong: Mutex::default(),
            unsaved: Mutex::default(),
            replacing: Mutex::default(),
        };
        keep.wrong().not_written = Some(("Couldn't save your answer: busy".into(), LATE));
        // Said before anything smaller.
        keep.wrong().other = Some("Couldn't read your history: smaller".into());
        History::open(&path)
            .unwrap()
            .turn(false, LATE.at + 1)
            .unwrap();
        keep.finish();
        assert!(keep.trouble().contains("Another Transclip was answered"));
        assert!(!History::open(&path).unwrap().on().unwrap());
    }

    fn bridges() -> (Transcript, Video) {
        let t = Transcript {
            title: "Bridges".into(),
            channel: None,
            url: "https://youtu.be/abc123XYZ_0".into(),
            duration: None,
            source: crate::Source::Parakeet,
            blocks: vec![crate::text::Block::Para {
                start: 0.0,
                text: "cables".into(),
            }],
            spoken: Default::default(),
        };
        let video = Video {
            id: VideoKey::youtube("abc123XYZ_0").unwrap(),
            link: t.url.clone(),
            channel_id: None,
            language: None,
            had_nothing: Vec::new(),
        };
        (t, video)
    }

    /// Kept on, by a run before.
    fn keeping() -> (tempfile::TempDir, std::path::PathBuf, Keep) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("transclip.db");
        History::open(&path).unwrap().turn(true, LATE.at).unwrap();
        let keep = Keep {
            history: Some(History::open(&path).unwrap()),
            answer: None,
            wrong: Mutex::default(),
            unsaved: Mutex::default(),
            replacing: Mutex::default(),
        };
        (dir, path, keep)
    }

    /// Another copy of Transclip was saving for longer than it waits. It's
    /// tried once more at the end, and kept once.
    #[test]
    fn one_that_could_not_be_saved_is_tried_again_at_the_end() {
        let (_dir, path, keep) = keeping();
        let other = rusqlite::Connection::open(&path).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        let (t, video) = bridges();
        keep.save(&t, &video);
        assert!(keep.trouble().contains("Couldn't save to your history"));
        other.execute_batch("ROLLBACK").unwrap();
        keep.finish();
        assert_eq!(keep.trouble(), "");
        assert_eq!(History::open(&path).unwrap().count().unwrap(), 1);
        // Once only.
        keep.finish();
        assert_eq!(History::open(&path).unwrap().count().unwrap(), 1);
    }

    /// Still busy at the end: it's said, and nothing is half kept.
    #[test]
    fn one_that_still_cannot_be_saved_is_said() {
        let (_dir, path, keep) = keeping();
        let other = rusqlite::Connection::open(&path).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        let (t, video) = bridges();
        keep.save(&t, &video);
        keep.finish();
        assert!(keep.trouble().contains("Couldn't save to your history"));
        other.execute_batch("ROLLBACK").unwrap();
        assert_eq!(History::open(&path).unwrap().count().unwrap(), 0);
    }

    /// One given up on at an earlier end is still said, even if one saved
    /// after it is kept.
    #[test]
    fn one_given_up_on_is_said_whatever_is_saved_after() {
        let (_dir, path, keep) = keeping();
        let other = rusqlite::Connection::open(&path).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        let (t, video) = bridges();
        keep.save(&t, &video);
        keep.finish();
        other.execute_batch("ROLLBACK").unwrap();
        keep.save(&t, &video);
        keep.finish();
        assert_eq!(History::open(&path).unwrap().count().unwrap(), 1);
        assert!(keep.trouble().contains("Couldn't save to your history"));
    }

    /// Between videos only the answer is written down: one not saved waits
    /// for the end, and it's said until then.
    #[test]
    fn one_not_saved_waits_for_the_end() {
        let (_dir, path, keep) = keeping();
        let other = rusqlite::Connection::open(&path).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        let (t, video) = bridges();
        keep.save(&t, &video);
        other.execute_batch("ROLLBACK").unwrap();
        keep.write_answer();
        assert_eq!(History::open(&path).unwrap().count().unwrap(), 0);
        assert!(keep.trouble().contains("Couldn't save to your history"));
        keep.finish();
        assert_eq!(History::open(&path).unwrap().count().unwrap(), 1);
        assert_eq!(keep.trouble(), "");
    }

    /// It's kept under the time it was made, not when it was saved.
    #[test]
    fn one_saved_at_the_end_is_kept_under_when_it_was_made() {
        let (_dir, path, keep) = keeping();
        let other = rusqlite::Connection::open(&path).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        let before = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let (t, video) = bridges();
        keep.save(&t, &video);
        std::thread::sleep(std::time::Duration::from_secs(2));
        other.execute_batch("ROLLBACK").unwrap();
        keep.finish();
        let at: i64 = rusqlite::Connection::open(&path)
            .unwrap()
            .query_row(
                "SELECT unixepoch(transcribed_at) FROM transcripts",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!((before..=before + 1).contains(&at), "{before} {at}");
    }

    /// What's said at the end is why it couldn't be saved then.
    #[test]
    fn why_it_still_cannot_be_saved_is_said() {
        let (_dir, path, keep) = keeping();
        let other = rusqlite::Connection::open(&path).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        let (t, video) = bridges();
        keep.save(&t, &video);
        assert!(keep.trouble().contains("another program is using it"));
        other.execute_batch("ROLLBACK").unwrap();
        other.execute_batch("DROP TABLE transcript_search").unwrap();
        keep.finish();
        let said = keep.trouble();
        assert!(said.contains("Couldn't save to your history"), "{said}");
        assert!(!said.contains("another program is using it"), "{said}");
    }

    /// Saved at the end as it would have been then: a copy chosen before it
    /// was made is no longer the one to use.
    #[test]
    fn one_saved_at_the_end_is_the_one_to_use_as_it_would_have_been() {
        let (_dir, path, keep) = keeping();
        let (t, video) = bridges();
        keep.save(&t, &video);
        let before = History::open(&path).unwrap();
        let first = before.copies(&video.id).unwrap()[0].id;
        before
            .choose(&before.saved(first).unwrap().unwrap().mark)
            .unwrap();
        let other = rusqlite::Connection::open(&path).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        keep.save(&t, &video);
        other.execute_batch("ROLLBACK").unwrap();
        keep.finish();
        let copies = before.copies(&video.id).unwrap();
        assert_eq!(copies.len(), 2);
        assert_ne!(copies[0].id, first);
        assert_eq!(keep.trouble(), "");
    }

    /// If whether they're kept can't be read at the end, the one waiting is
    /// said not to be saved, not dropped.
    #[test]
    fn one_waiting_when_it_cannot_be_told_is_said_not_saved() {
        let (_dir, path, keep) = keeping();
        let other = rusqlite::Connection::open(&path).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        let (t, video) = bridges();
        keep.save(&t, &video);
        other.execute_batch("ROLLBACK").unwrap();
        other.execute_batch("DROP TABLE settings").unwrap();
        keep.finish();
        let said = keep.trouble();
        assert!(said.contains("Couldn't save to your history"), "{said}");
    }

    /// History deleted while one waited: it isn't saved, the file isn't made
    /// again, and it's said that it couldn't be saved. (On Windows a file
    /// that's open can't be deleted.)
    #[cfg(unix)]
    #[test]
    fn one_waiting_when_history_is_deleted_is_not_kept() {
        let (dir, path, keep) = keeping();
        let other = rusqlite::Connection::open(&path).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        let (t, video) = bridges();
        keep.save(&t, &video);
        other.execute_batch("ROLLBACK").unwrap();
        drop(other);
        for name in ["transclip.db", "transclip.db-wal", "transclip.db-shm"] {
            let _ = std::fs::remove_file(dir.path().join(name));
        }
        keep.finish();
        assert!(!path.exists());
        assert!(keep.trouble().contains("Couldn't save to your history"));
    }

    /// The same with an answer waiting too, as when both met the busy file:
    /// neither is written, so the file isn't made again.
    #[cfg(unix)]
    #[test]
    fn nothing_waiting_makes_a_deleted_history_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("transclip.db");
        let mut keep = Keep {
            history: Some(History::open(&path).unwrap()),
            answer: None,
            wrong: Mutex::default(),
            unsaved: Mutex::default(),
            replacing: Mutex::default(),
        };
        let other = rusqlite::Connection::open(&path).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        keep.turn(true);
        let (t, video) = bridges();
        keep.save(&t, &video);
        other.execute_batch("ROLLBACK").unwrap();
        drop(other);
        for name in ["transclip.db", "transclip.db-wal", "transclip.db-shm"] {
            let _ = std::fs::remove_file(dir.path().join(name));
        }
        keep.write_answer();
        keep.finish();
        drop(keep);
        assert!(!path.exists());
    }

    /// After the first that can't be saved, the rest aren't tried, so leaving
    /// doesn't wait a second for each. Counted, not timed: a busy computer
    /// takes longer to wait a second.
    #[test]
    fn after_one_that_cannot_be_saved_the_rest_are_not_tried() {
        let mut tried = Vec::new();
        let said = each_until_one_fails(&[1, 2, 3], |n| {
            tried.push(*n);
            if *n == 2 { Err("busy".into()) } else { Ok(()) }
        });
        assert_eq!(said, Err("busy".to_string()));
        assert_eq!(tried, [1, 2]);
        let mut tried = 0;
        let all = each_until_one_fails(&[1, 2, 3], |_| {
            tried += 1;
            Ok(())
        });
        assert_eq!(all, Ok(()));
        assert_eq!(tried, 3);
    }

    /// Two waiting, and the run is stopped after the first is tried again:
    /// that one is kept, under the time it was made; the second isn't tried,
    /// and it's still said that one couldn't be saved, and why.
    #[test]
    fn once_stopping_no_more_are_tried_again() {
        let (_dir, path, keep) = keeping();
        let other = rusqlite::Connection::open(&path).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        let before = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let (t, video) = bridges();
        keep.save(&t, &video);
        keep.save(&t, &video);
        let said = keep.trouble();
        assert!(said.contains("Couldn't save to your history"), "{said}");
        other.execute_batch("ROLLBACK").unwrap();
        let asked = std::cell::Cell::new(0);
        keep.finish_while(|| {
            asked.set(asked.get() + 1);
            asked.get() == 1
        });
        let db = rusqlite::Connection::open(&path).unwrap();
        let kept: Vec<i64> = db
            .prepare("SELECT unixepoch(transcribed_at) FROM transcripts")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert!(
            (before..=before + 1).contains(&kept[0]),
            "{before} {kept:?}"
        );
        assert_eq!(keep.trouble(), said);
    }

    /// Stopped before the first is tried again: none is written, and it's
    /// said.
    #[test]
    fn stopped_before_the_end_none_is_tried_again() {
        let (_dir, path, keep) = keeping();
        let other = rusqlite::Connection::open(&path).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        let (t, video) = bridges();
        keep.save(&t, &video);
        let said = keep.trouble();
        other.execute_batch("ROLLBACK").unwrap();
        keep.finish_while(|| false);
        assert_eq!(History::open(&path).unwrap().count().unwrap(), 0);
        assert_eq!(keep.trouble(), said);
        assert!(said.contains("Couldn't save to your history"), "{said}");
    }

    /// Two waiting, and still busy at the end: it's said.
    #[test]
    fn two_that_still_cannot_be_saved_are_said() {
        let (_dir, path, keep) = keeping();
        let other = rusqlite::Connection::open(&path).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        let (t, video) = bridges();
        keep.save(&t, &video);
        keep.save(&t, &video);
        keep.finish();
        assert!(keep.trouble().contains("Couldn't save to your history"));
        other.execute_batch("ROLLBACK").unwrap();
        assert_eq!(History::open(&path).unwrap().count().unwrap(), 0);
    }

    /// Turned off in another copy before the end: it isn't kept after all.
    #[test]
    fn one_tried_again_is_not_kept_once_they_are_not() {
        let (_dir, path, keep) = keeping();
        let other = rusqlite::Connection::open(&path).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        let (t, video) = bridges();
        keep.save(&t, &video);
        other.execute_batch("ROLLBACK").unwrap();
        History::open(&path)
            .unwrap()
            .turn(false, LATE.at + 1)
            .unwrap();
        keep.finish();
        assert_eq!(History::open(&path).unwrap().count().unwrap(), 0);
        assert_eq!(keep.trouble(), "");
    }

    /// A yes that couldn't be written down when it was said is written down
    /// with the first transcript saved after.
    #[test]
    fn a_yes_not_yet_written_down_is_with_the_first_saved() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("transclip.db");
        let keep = Keep {
            history: Some(History::open(&path).unwrap()),
            answer: Some(true),
            wrong: Mutex::default(),
            unsaved: Mutex::default(),
            replacing: Mutex::default(),
        };
        keep.wrong().not_written = Some(("Couldn't save your answer: busy".into(), LATE));
        let t = Transcript {
            title: "Bridges".into(),
            channel: None,
            url: "https://youtu.be/abc123XYZ_0".into(),
            duration: None,
            source: crate::Source::Parakeet,
            blocks: vec![crate::text::Block::Para {
                start: 0.0,
                text: "cables".into(),
            }],
            spoken: Default::default(),
        };
        let video = Video {
            id: VideoKey::youtube("abc123XYZ_0").unwrap(),
            link: t.url.clone(),
            channel_id: None,
            language: None,
            had_nothing: Vec::new(),
        };
        keep.save(&t, &video);
        let again = History::open(&path).unwrap();
        assert_eq!(again.count().unwrap(), 1);
        assert!(again.on().unwrap());
        assert_eq!(keep.trouble(), "");
    }
}
