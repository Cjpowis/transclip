//! The history: every finished transcript, in one SQLite file in Transclip's
//! own folder on this computer, so it can be opened again and searched.
//! Nothing here may ever stop a transcript being made and copied.

mod bin;

use std::cell::Cell;
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use rusqlite::{Connection, ErrorCode, OptionalExtension, Params, Row, params};
use serde::{Deserialize, Serialize};

pub use self::bin::{Binned, Keeping};
pub use crate::database::Trouble;
use crate::database::{self, Result};
use crate::dates::{Day, When};
use crate::look::Strand;
use crate::platform::{Platform, Site};
use crate::spoken::Spoken;
use crate::text::{self, Block};
use crate::{Source, Transcript, links, transcribe};

/// What each version adds, in order. Only ever added to: the file says how
/// many of them it has had.
const STEPS: [&str; 3] = [
    "
CREATE TABLE transcripts (
  -- Never used again, so it can't come to mean another transcript.
  id                INTEGER PRIMARY KEY AUTOINCREMENT,
  -- No other transcript's, in this file or one put in its place.
  mark              TEXT NOT NULL DEFAULT (lower(hex(randomblob(16)))),
  video_id          TEXT NOT NULL,
  link              TEXT NOT NULL,
  title             TEXT NOT NULL,
  channel           TEXT,
  channel_id        TEXT,
  length_seconds    REAL,
  clip_from         REAL,
  clip_to           REAL,
  transcribed_at    TEXT NOT NULL,
  source            TEXT NOT NULL,
  model             TEXT,
  language          TEXT,
  words             INTEGER NOT NULL,
  transclip_version TEXT NOT NULL,
  body              TEXT NOT NULL,
  chosen            INTEGER NOT NULL DEFAULT 0,
  -- The video's own language, where that's known. (language is its words'.)
  video_language    TEXT,
  -- The places that were tried first and had nothing.
  had_nothing       TEXT NOT NULL DEFAULT '',
  UNIQUE (video_id, transcribed_at)
);
CREATE INDEX transcripts_video ON transcripts(video_id);
CREATE INDEX transcripts_time  ON transcripts(transcribed_at);
CREATE VIRTUAL TABLE transcript_search USING fts5(
  title, text, content='', contentless_delete=1,
  tokenize='unicode61 remove_diacritics 2'
);
CREATE TABLE settings (
  key        TEXT PRIMARY KEY,
  value      TEXT NOT NULL,
  changed_at TEXT NOT NULL
);
",
    // What's been deleted, as it was (see `bin`).
    "
CREATE TABLE bin (
  id                INTEGER PRIMARY KEY,
  mark              TEXT NOT NULL,
  video_id          TEXT NOT NULL,
  link              TEXT NOT NULL,
  title             TEXT NOT NULL,
  channel           TEXT,
  channel_id        TEXT,
  length_seconds    REAL,
  clip_from         REAL,
  clip_to           REAL,
  transcribed_at    TEXT NOT NULL,
  source            TEXT NOT NULL,
  model             TEXT,
  language          TEXT,
  words             INTEGER NOT NULL,
  transclip_version TEXT NOT NULL,
  body              TEXT NOT NULL,
  chosen            INTEGER NOT NULL DEFAULT 0,
  video_language    TEXT,
  had_nothing       TEXT NOT NULL DEFAULT '',
  deleted_at        TEXT NOT NULL,
  -- Whether its video was pinned.
  pinned            INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX bin_video ON bin(video_id);
",
    // When each word of one is said, and by whom (see `Spoken`), for as long as
    // the transcript of that number is in either of those.
    "
CREATE TABLE spoken (
  id    INTEGER PRIMARY KEY,
  words TEXT NOT NULL
);
CREATE TRIGGER spoken_until_deleted AFTER DELETE ON transcripts
WHEN NOT EXISTS (SELECT 1 FROM bin WHERE id = old.id)
BEGIN DELETE FROM spoken WHERE id = old.id; END;
CREATE TRIGGER spoken_until_wiped AFTER DELETE ON bin
WHEN NOT EXISTS (SELECT 1 FROM transcripts WHERE id = old.id)
BEGIN DELETE FROM spoken WHERE id = old.id; END;
",
];

/// Finds where a search's words are in one transcript at a time, read in the
/// same way as the index above, so the two always agree.
const LOOK: &str = "
CREATE VIRTUAL TABLE look USING fts5(
  text, tokenize='unicode61 remove_diacritics 2'
);
";

/// A letter that isn't one, so it's a word of its own to the index. Between
/// paragraphs, so that words either side of a break aren't next to each other.
const BREAK: &str = " \u{e000} ";

/// No more of what's typed is searched for than this, in letters.
const LONGEST_SEARCH: usize = 200;

/// When a transcript that's saved late was made: the time, in seconds since
/// 1970, and the copy of its video chosen as the one to use then, if any.
#[derive(Clone, Copy, Debug)]
pub struct Made {
    pub at: i64,
    pub chosen: Option<i64>,
}

/// What History knows a video by, kept in its `video_id` column: one of
/// three kinds, which can't be taken for each other.
///
/// - A YouTube video: its 11-character id, as every version has kept them.
///   No space can be in one.
/// - A video yt-dlp read on another site: yt-dlp's own name for it, as its
///   `--download-archive` writes it: the key of the extractor that read it,
///   in lower case, a space, and the extractor's id ("facebook 1234567890123456"). The
///   same video linked to in different ways (a short link, a shared one) has
///   the same name, and two sites' videos with the same id have different ones.
/// - A video yt-dlp found only as a file or a web page: its address, as 0.3
///   kept every video not on YouTube. It always has "://" in it, which the
///   others can't have before a space.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoKey(String);

/// In place of an extractor, for a person's own file: "file 3f786850e387550f".
const FILE: &str = "file";
/// The same, for what's been joined from several files.
const JOINED: &str = "joined";

impl VideoKey {
    /// A YouTube video, if `id` is one.
    pub fn youtube(id: &str) -> Option<VideoKey> {
        links::bare_id(id).map(|id| VideoKey(id.to_string()))
    }

    /// A video on another site, by the key of yt-dlp's extractor that read it
    /// ("Facebook") and the extractor's id for it. None if either is missing.
    pub fn extracted(extractor: &str, id: &str) -> Option<VideoKey> {
        let id = text::strip_controls(id);
        let id = id.trim();
        let extractor_ok =
            !extractor.is_empty() && extractor.bytes().all(|b| b.is_ascii_alphanumeric());
        (extractor_ok && !id.is_empty())
            .then(|| VideoKey(format!("{} {id}", extractor.to_ascii_lowercase())))
    }

    /// A person's own file, by a mark of what's in it, so that it's the same one
    /// wherever it's moved to.
    pub fn file(mark: &str) -> VideoKey {
        VideoKey(format!("{FILE} {mark}"))
    }

    /// What's joined from these, in this order: the same again is the same one.
    pub fn joined(parts: &[VideoKey]) -> VideoKey {
        let all: Vec<&str> = parts.iter().map(VideoKey::as_str).collect();
        let mark = transcribe::sha256_of(all.join("\n").as_bytes());
        VideoKey(format!("{JOINED} {}", &mark[..24]))
    }

    /// One written down before, by `as_str`.
    pub fn kept_as(written: &str) -> VideoKey {
        VideoKey(written.to_string())
    }

    /// A video found only at an address.
    pub fn address(url: &str) -> VideoKey {
        VideoKey(text::strip_controls(url))
    }

    /// The YouTube video a link is to, where the link says so, or that's
    /// meant by just its id.
    pub fn from_link(link: &str) -> Option<VideoKey> {
        links::video_id(link)
            .or_else(|| links::bare_id(link))
            .and_then(VideoKey::youtube)
    }

    /// As it's kept.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether it's yt-dlp's name for a video on another site.
    fn is_extracted(&self) -> bool {
        self.0
            .split_once(' ')
            .is_some_and(|(extractor, _)| !extractor.contains("://"))
    }

    /// What a person's own is, given where it was: a video, audio, or only the
    /// words of several put together.
    pub fn own(&self, place: &str) -> Option<Strand> {
        (self.site(place) == Site::Own).then(|| match crate::media::is_video(Path::new(place)) {
            Some(true) => Strand::Video,
            Some(false) => Strand::Audio,
            None => Strand::Words,
        })
    }

    /// Where the video is from, given the link kept with it.
    pub fn site(&self, link: &str) -> Site {
        let own = [FILE, JOINED];
        if self
            .0
            .split_once(' ')
            .is_some_and(|(k, _)| own.contains(&k))
        {
            return Site::Own;
        }
        if links::bare_id(&self.0).is_some() {
            return Site::Known(Platform::YouTube);
        }
        let extractor = match self.0.split_once(' ') {
            Some((extractor, _)) if !extractor.contains("://") => Some(extractor),
            _ => None,
        };
        extractor
            .and_then(Platform::from_extractor)
            .map(Site::Known)
            .or_else(|| Site::of_link(link))
            .or_else(|| Site::of_link(&self.0))
            .or_else(|| extractor.map(|e| Site::Other(e.to_string())))
            .unwrap_or_else(|| Site::Other(String::new()))
    }
}

/// What's kept about a video beside its transcript.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Video {
    /// What History knows it by.
    pub id: VideoKey,
    /// The link to it, as pasted.
    pub link: String,
    pub channel_id: Option<String>,
    /// The language it's in, if that's known.
    pub language: Option<String>,
    /// The places that were tried first and had nothing.
    pub had_nothing: Vec<Place>,
}

/// Where a transcript's words can come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Place {
    Captions,
    Auto,
    Here,
}

impl Place {
    fn name(self) -> &'static str {
        match self {
            Place::Captions => "captions",
            Place::Auto => "youtube_auto",
            Place::Here => "this_computer",
        }
    }

    fn named(name: &str) -> Place {
        match name {
            "captions" => Place::Captions,
            "youtube_auto" => Place::Auto,
            _ => Place::Here,
        }
    }
}

/// Where a podcast's words came from, when they're its own.
const PUBLISHERS: &str = "Publisher's transcript";

/// The same in a word or so, of what `Kept::from` says.
pub fn briefly(from: &str) -> &str {
    match from {
        PUBLISHERS => "Publisher's",
        _ => transcribe::just_the_model(from),
    }
}

/// A video, with its copies.
#[derive(Clone, Debug)]
pub struct Kept {
    pub key: String,
    /// Which of `copies` is the one to use.
    pub main: usize,
    /// Newest first.
    pub copies: Vec<Listed>,
    /// How long it is, in seconds, if that's known.
    pub length: Option<f64>,
    pub channel: Option<String>,
    /// Where each copy's words came from, in the same order.
    pub from: Vec<String>,
}

/// One in a list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub id: i64,
    pub title: String,
    pub words: usize,
    pub when: When,
    /// Where the video is from.
    pub site: Site,
    /// What it is, if it's a person's own.
    pub own: Option<Strand>,
}

/// Which transcript is meant, and no other: not by its number alone, as the
/// file might have been made again since it was read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mark {
    pub id: i64,
    mark: String,
    /// The last that was in the bin then, if this is of all there are.
    binned: i64,
}

/// A copy of a video that's being asked about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Copy {
    pub id: i64,
    pub title: String,
    pub place: Place,
    pub model: Option<String>,
    /// The Transclip that made it.
    pub version: Option<String>,
    /// The video's, not its words'.
    pub language: Option<String>,
    pub words: usize,
    pub when: When,
    pub had_nothing: Vec<Place>,
}

/// An answer to whether to keep them that couldn't be written down when it was
/// given.
#[derive(Clone, Debug)]
pub struct Late {
    /// When it was given, in milliseconds since 1970.
    pub at: i64,
    /// When what was written down then was, if anything was.
    pub seen: Option<String>,
}

/// A saved transcript, opened.
pub struct Saved {
    pub mark: Mark,
    pub t: Transcript,
    pub place: Place,
    pub when: When,
    pub model: Option<String>,
    /// The video's own language, if the site said.
    pub video_language: Option<String>,
}

/// What's being searched for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Search {
    /// These words, next to each other.
    Phrase(String),
    /// All of these words, anywhere.
    Words(Vec<String>),
}

/// Where a search's words are in one transcript.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Hits {
    pub in_title: bool,
    /// Which block, and which part of its text.
    pub at: Vec<(usize, Range<usize>)>,
}

/// The database, opened.
struct Open {
    db: Connection,
    look: Connection,
    /// Which file it is, whatever has its name now.
    #[cfg(unix)]
    file: Option<(u64, u64)>,
    /// Not all of what's been written is in the file itself yet, as something
    /// was reading it.
    unfinished: Cell<bool>,
    /// Nothing's open: it stands in while one that's gone is closed.
    stand_in: bool,
}

impl Drop for Open {
    fn drop(&mut self) {
        // If it's the last one open, SQLite does this by itself.
        if self.unfinished.get() {
            self.all_in_one_file();
        }
    }
}

pub struct History {
    path: PathBuf,
    open: Mutex<Open>,
}

/// In Transclip's own folder, beside the speech model.
pub fn path() -> Option<PathBuf> {
    Some(transcribe::app_dir().ok()?.join("transclip.db"))
}

impl History {
    /// Open it, making it first if there isn't one.
    pub fn open(path: &Path) -> Result<History> {
        Ok(History {
            path: path.to_path_buf(),
            open: Mutex::new(Open::new(path)?),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Open> {
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        // One that couldn't be opened in place of a file that's gone is tried
        // again, for reading too: what's said there decides what's kept.
        if open.stand_in
            && let Ok(again) = Open::new(&self.path)
        {
            *open = again;
        }
        open
    }

    /// Whether its file has been deleted since it was opened: there's no file
    /// with its name. If that can't be told, it hasn't.
    pub fn deleted(&self) -> bool {
        !self.path.try_exists().unwrap_or(true)
    }

    /// As `lock`, for changing it. If the file was deleted meanwhile, what's
    /// written to it would go nowhere, so the one there now is opened, or made.
    fn lock_to_write(&self) -> Result<MutexGuard<'_, Open>> {
        let mut open = self.lock();
        if open.gone(&self.path) {
            // The old one is closed first: open beside it, the new one could
            // take its -wal and -shm, which keep their names, for its own.
            drop(std::mem::replace(&mut *open, Open::stand_in()?));
            *open = Open::new(&self.path)?;
        }
        Ok(open)
    }

    /// Save a finished transcript, if it's been said to keep them.
    #[cfg(test)]
    pub fn save(&self, t: &Transcript, video: &Video) -> Result<bool> {
        self.save_saying_yes(t, video, None)
    }

    /// Save a finished transcript, if it's been said to keep them, and whether
    /// it was. `late`: it
    /// was said to in this run, but that couldn't be written down. It's written
    /// down with it, unless something's been said since.
    pub fn save_saying_yes(
        &self,
        t: &Transcript,
        video: &Video,
        late: Option<&Late>,
    ) -> Result<bool> {
        self.save_made(t, video, late, None)
    }

    /// The same, for one that couldn't be saved when it was `made`. It goes
    /// under that time, and is the one to use only as it would have been
    /// then: a copy made or chosen since stays the one to use.
    pub fn save_made_at(
        &self,
        t: &Transcript,
        video: &Video,
        late: Option<&Late>,
        made: Made,
    ) -> Result<bool> {
        self.save_made(t, video, late, Some(made))
    }

    /// What a video's copies are kept under: `key`; or, for a video on
    /// another site that 0.3 kept by its address `url` and that has none
    /// under `key` yet, that address, so that its copies stay together.
    pub fn key_for(&self, key: &VideoKey, url: &str) -> Result<VideoKey> {
        if !key.is_extracted() {
            return Ok(key.clone());
        }
        let open = self.lock();
        let has = |video: &VideoKey| -> rusqlite::Result<bool> {
            open.db.query_row(
                "SELECT EXISTS (SELECT 1 FROM transcripts WHERE video_id = ?1)",
                [video.as_str()],
                |r| r.get(0),
            )
        };
        let old = VideoKey::address(url);
        Ok(if !has(key)? && has(&old)? {
            old
        } else {
            key.clone()
        })
    }

    /// Which copy of a video is chosen as the one to use, if one is.
    pub fn chosen_copy(&self, video: &VideoKey) -> Result<Option<i64>> {
        Ok(self
            .lock()
            .db
            .query_row(
                "SELECT id FROM transcripts WHERE video_id = ?1 AND chosen <> 0",
                [video.as_str()],
                |r| r.get(0),
            )
            .optional()?)
    }

    fn save_made(
        &self,
        t: &Transcript,
        video: &Video,
        late: Option<&Late>,
        made: Option<Made>,
    ) -> Result<bool> {
        let made_at = made.map(|m| m.at);
        let joined = match t.source {
            Source::Joined(files) => Some(transcribe::joined_model(files)),
            _ => None,
        };
        let (place, language, model) = match &t.source {
            Source::Captions(l) => (Place::Captions.name(), l.as_str(), None),
            Source::AutoCaptions(l) => (Place::Auto.name(), l.as_str(), None),
            Source::Parakeet => (Place::Here.name(), "en", Some(transcribe::MODEL)),
            // It takes the place of listening here, but wasn't done here.
            Source::Online { model, language } => {
                ("online", language.as_str(), Some(model.as_str()))
            }
            Source::Joined(_) => ("joined", "", joined.as_deref()),
        };
        let body = serde_json::to_string(&t.blocks).map_err(|e| Trouble(e.to_string()))?;
        let words: Vec<&str> = t.blocks.iter().map(Block::words).collect();
        let had_nothing: Vec<&str> = video.had_nothing.iter().map(|p| p.name()).collect();
        let mut open = self.lock_to_write()?;
        let tx = open
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        // Not said to keep them, or turned off in another copy of Transclip
        // since it was last looked at.
        let said: Option<(String, String)> = tx
            .query_row(
                "SELECT value, changed_at FROM settings WHERE key = 'history'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let when = said.as_ref().map(|(_, when)| when.clone());
        match (said.as_ref().map(|(on, _)| on.as_str()), late) {
            (Some("on"), _) => {}
            (_, Some(late)) if when.is_none() || when == late.seen => {
                tx.execute(
                    "INSERT INTO settings (key, value, changed_at)
                     VALUES ('history', 'on', strftime('%Y-%m-%dT%H:%M:%fZ', ?1 / 1000.0, 'unixepoch'))
                     ON CONFLICT (key) DO UPDATE
                     SET value = excluded.value, changed_at = excluded.changed_at",
                    [late.at],
                )?;
            }
            _ => return Ok(false),
        }
        // The newest is the one to use, until another is chosen. One saved
        // late undoes only the choice there was when it was made: another
        // may have been chosen since.
        tx.execute(
            "UPDATE transcripts SET chosen = 0
             WHERE video_id = ?1 AND chosen <> 0 AND (?2 IS NULL OR id IS ?3)",
            params![video.id.as_str(), made_at, made.and_then(|m| m.chosen)],
        )?;
        let insert = |later: u32| {
            tx.execute(
                "INSERT INTO transcripts (
                   video_id, link, title, channel, channel_id, length_seconds,
                   transcribed_at, source, model, language, words,
                   transclip_version, body, had_nothing, video_language, chosen)
                 SELECT ?1, ?2, ?3, ?4, ?5, ?6, now, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15,
                   -- The clock may have been put back since an older copy.
                   -- Not for one made before them, saved late.
                   ?16 IS NULL AND EXISTS (SELECT 1 FROM transcripts
                                           WHERE video_id = ?1 AND transcribed_at > now)
                 FROM (SELECT strftime('%Y-%m-%dT%H:%M:%SZ',
                                       COALESCE(?16, strftime('%s', 'now')), 'unixepoch', ?7)
                              AS now)",
                params![
                    video.id.as_str(),
                    video.link,
                    t.title,
                    t.channel,
                    video.channel_id,
                    t.duration,
                    format!("+{later} seconds"),
                    place,
                    model,
                    language.trim_end_matches("-orig"),
                    t.words() as i64,
                    env!("CARGO_PKG_VERSION"),
                    body,
                    had_nothing.join(","),
                    video.language,
                    made_at,
                ],
            )
        };
        // Times are in whole seconds, so if this video was saved in this one
        // already, the next.
        (0..600)
            .map(insert)
            .find(|done| !matches!(done, Err(e) if taken(e)))
            .unwrap_or(Err(rusqlite::Error::InvalidQuery))?;
        let id = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO transcript_search (rowid, title, text) VALUES (?1, ?2, ?3)",
            params![id, t.title, words.join(BREAK)],
        )?;
        if !t.spoken.is_empty() {
            tx.execute(
                "INSERT INTO spoken (id, words) VALUES (?1, ?2)",
                params![id, t.spoken.written()],
            )?;
        }
        tx.commit()?;
        open.all_in_one_file();
        Ok(true)
    }

    /// Whether the transcript that's number `id` says just what `t` does.
    pub fn says(&self, id: i64, t: &Transcript) -> Result<bool> {
        let body = serde_json::to_string(&t.blocks).map_err(|e| Trouble(e.to_string()))?;
        Ok(self.lock().db.query_row(
            "SELECT EXISTS (SELECT 1 FROM transcripts WHERE id = ?1 AND body = ?2)",
            params![id, body],
            |r| r.get(0),
        )?)
    }

    /// Whether new transcripts are kept: only once it's been said to.
    pub fn on(&self) -> Result<bool> {
        Ok(self.setting("history")?.as_deref() == Some("on"))
    }

    /// Whether it's been said to keep them or not.
    pub fn asked(&self) -> Result<bool> {
        Ok(self.setting("history")?.is_some())
    }

    /// Keep new transcripts or not, as said just now, at `said_at`
    /// (milliseconds since 1970). It stands whatever was said before, even if
    /// the clock has been put back since.
    pub fn turn(&self, on: bool, said_at: i64) -> Result<()> {
        self.say(on, said_at, None).map(|_| ())
    }

    /// The same, said earlier but only written down now: unless something's
    /// been written since it was said, in another copy of Transclip. That's
    /// told by what's there, not the time, as the clock may have been put back.
    pub fn turn_unless_said_since(&self, on: bool, late: &Late) -> Result<bool> {
        Ok(self.say(on, late.at, Some(late))? > 0)
    }

    /// When it was last written down whether to keep them, if it has been:
    /// for an answer that can't be written down yet to go by.
    pub fn said_when(&self) -> Result<Option<String>> {
        Ok(self
            .lock()
            .db
            .query_row(
                "SELECT changed_at FROM settings WHERE key = 'history'",
                [],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// How many were written: none, if a late one wasn't.
    fn say(&self, on: bool, said_at: i64, late: Option<&Late>) -> Result<usize> {
        // A late one only over what was there when it was said.
        let unless = match late {
            Some(_) => "WHERE settings.changed_at IS ?3",
            None => "WHERE ?3 IS NULL",
        };
        Ok(self.lock_to_write()?.db.execute(
            &format!(
                "INSERT INTO settings (key, value, changed_at)
                 VALUES ('history', ?1, strftime('%Y-%m-%dT%H:%M:%fZ', ?2 / 1000.0, 'unixepoch'))
                 ON CONFLICT (key) DO UPDATE
                 SET value = excluded.value, changed_at = excluded.changed_at
                 {unless}"
            ),
            params![
                if on { "on" } else { "off" },
                said_at,
                late.and_then(|l| l.seen.as_deref())
            ],
        )?)
    }

    fn setting(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .lock()
            .db
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
                r.get(0)
            })
            .optional()?)
    }

    /// How many there are, every copy counted.
    pub fn count(&self) -> Result<usize> {
        let n: i64 = self
            .lock()
            .db
            .query_row("SELECT count(*) FROM transcripts", [], |r| r.get(0))?;
        Ok(n as usize)
    }

    /// The videos done last. Each is the copy to use: the one chosen, or else
    /// the newest.
    pub fn recent(&self, n: usize) -> Result<Vec<Listed>> {
        self.list(
            "SELECT id, title, words, strftime('%Y-%m-%d %H:%M', transcribed_at, 'localtime'),
               video_id, link
             FROM transcripts AS t
             WHERE id = (SELECT id FROM transcripts WHERE video_id = t.video_id
                         ORDER BY chosen DESC, transcribed_at DESC LIMIT 1)
             ORDER BY (SELECT max(transcribed_at) FROM transcripts
                       WHERE video_id = t.video_id) DESC,
                      (SELECT max(id) FROM transcripts
                       WHERE video_id = t.video_id) DESC LIMIT ?1",
            [n as i64],
        )
    }

    /// How much room the file takes, with what SQLite keeps beside it.
    pub fn bytes(&self) -> u64 {
        let size = |p: &Path| std::fs::metadata(p).map_or(0, |m| m.len());
        let wal = self.path.with_extension("db-wal");
        size(&self.path) + size(&wal)
    }

    /// The videos pinned to the top of Recent, the last pinned first. Kept
    /// as a setting, so the file needs nothing an older Transclip lacks.
    /// Only those with a transcript: one deleted elsewhere, or by an older
    /// Transclip, leaves its video's id behind.
    pub fn pins(&self) -> Result<Vec<String>> {
        let open = self.lock();
        let kept = pinned(&open.db)?;
        let mut there = open
            .db
            .prepare("SELECT EXISTS (SELECT 1 FROM transcripts WHERE video_id = ?1)")?;
        let mut out = Vec::new();
        for video in kept {
            if there.query_row([&video], |r| r.get::<_, bool>(0))? {
                out.push(video);
            }
        }
        Ok(out)
    }

    pub fn set_pins(&self, videos: &[String]) -> Result<()> {
        set_pinned(&self.lock_to_write()?.db, videos)
    }

    /// The video a transcript is of.
    pub fn video_of(&self, id: i64) -> Result<Option<String>> {
        Ok(self
            .lock()
            .db
            .query_row(
                "SELECT video_id FROM transcripts WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// The copy to use of each of these videos, in the same order, leaving out
    /// any that aren't there any more.
    pub fn of_videos(&self, videos: &[String]) -> Result<Vec<Listed>> {
        let mut out = Vec::new();
        for video in videos {
            out.extend(self.list(
                "SELECT id, title, words, strftime('%Y-%m-%d %H:%M', transcribed_at, 'localtime'),
                   video_id, link
                 FROM transcripts WHERE video_id = ?1
                 ORDER BY chosen DESC, transcribed_at DESC LIMIT 1",
                [video.as_str()],
            )?);
        }
        Ok(out)
    }

    /// How many words there are in all.
    pub fn words(&self) -> Result<usize> {
        let sum = "SELECT coalesce(sum(words), 0) FROM transcripts";
        let words: i64 = self.lock().db.query_row(sum, [], |r| r.get(0))?;
        Ok(words.max(0) as usize)
    }

    /// Every video, newest first, each with its copies (newest first) and
    /// which of them is the one to use: the one chosen, or else the newest.
    pub fn videos(&self) -> Result<Vec<Kept>> {
        let open = self.lock();
        let mut query = open.db.prepare(
            "SELECT id, title, words, strftime('%Y-%m-%d %H:%M', transcribed_at, 'localtime'),
               video_id, link, chosen, length_seconds, channel, source, model
             FROM transcripts ORDER BY transcribed_at DESC, id DESC",
        )?;
        let rows = query.query_map([], |r| {
            let Some(when) = when(r, 3)? else {
                return Ok(None);
            };
            let key: String = r.get(4)?;
            let link = cleaned(r, 5)?;
            let listed = Listed {
                id: r.get(0)?,
                title: cleaned(r, 1)?,
                words: r.get::<_, i64>(2)?.max(0) as usize,
                when,
                site: VideoKey(key.clone()).site(&link),
                own: VideoKey(key.clone()).own(&link),
            };
            let chosen: i64 = r.get(6)?;
            let length: Option<f64> = r.get(7)?;
            let channel: Option<String> = r.get(8)?;
            let from = match r.get::<_, String>(9)?.as_str() {
                "captions" if listed.site.is_podcasts() => PUBLISHERS.into(),
                "this_computer" | "online" | "joined" => {
                    transcribe::made_locally(r.get::<_, Option<String>>(10)?.as_deref())
                }
                "youtube_auto" => "Automatic captions".into(),
                _ => "Captions".into(),
            };
            Ok(Some((key, listed, chosen != 0, length, channel, from)))
        })?;
        let mut videos: Vec<Kept> = Vec::new();
        let mut at: HashMap<String, usize> = HashMap::new();
        for (key, listed, chosen, length, channel, from) in known(rows)? {
            let i = *at.entry(key.clone()).or_insert_with(|| {
                videos.push(Kept {
                    key,
                    main: 0,
                    copies: Vec::new(),
                    length: None,
                    channel: None,
                    from: Vec::new(),
                });
                videos.len() - 1
            });
            let v = &mut videos[i];
            if chosen {
                v.main = v.copies.len();
            }
            v.length = v.length.or(length);
            v.channel = v
                .channel
                .clone()
                .or(channel.filter(|c| !c.trim().is_empty()));
            v.copies.push(listed);
            v.from.push(from);
        }
        Ok(videos)
    }

    /// A transcript's mark, to delete or choose it by.
    pub fn mark(&self, id: i64) -> Result<Option<Mark>> {
        Ok(self
            .lock()
            .db
            .query_row(
                "SELECT id, mark FROM transcripts WHERE id = ?1",
                [id],
                |r| {
                    Ok(Mark {
                        id: r.get(0)?,
                        mark: r.get(1)?,
                        binned: 0,
                    })
                },
            )
            .optional()?)
    }

    /// How many copies there are of the video each of these is of.
    pub fn copy_counts(&self, ids: &[i64]) -> Result<HashMap<i64, usize>> {
        let open = self.lock();
        let mut query = open.db.prepare(
            "SELECT count(*) FROM transcripts
             WHERE video_id = (SELECT video_id FROM transcripts WHERE id = ?1)",
        )?;
        let mut out = HashMap::new();
        for id in ids {
            let n: i64 = query.query_row([id], |r| r.get(0))?;
            out.insert(*id, n.max(0) as usize);
        }
        Ok(out)
    }

    /// The copies that aren't the one to use of their video.
    pub fn other_copies(&self) -> Result<Vec<i64>> {
        Ok(self
            .videos()?
            .into_iter()
            .flat_map(|v| {
                let main = v.copies[v.main].id;
                v.copies
                    .into_iter()
                    .map(|c| c.id)
                    .filter(move |id| *id != main)
            })
            .collect())
    }

    /// Those made more than `days` ago, leaving out the videos in `keep`.
    pub fn older_than(&self, days: u32, keep: &[String]) -> Result<Vec<i64>> {
        let open = self.lock();
        let mut query = open.db.prepare(
            "SELECT id, video_id FROM transcripts
             WHERE transcribed_at < strftime('%Y-%m-%dT%H:%M:%fZ', 'now', ?1)",
        )?;
        let rows = query.query_map([format!("-{days} days")], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, video) = row?;
            if !keep.contains(&video) {
                out.push(id);
            }
        }
        Ok(out)
    }

    /// Delete these, as `delete` does each, all at once: the index is
    /// tidied and the file brought together only the once.
    pub fn delete_ids(&self, ids: &[i64]) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let mut open = self.lock_to_write()?;
        let tx = open
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut gone = 0;
        for id in ids {
            let n = tx.execute("DELETE FROM transcripts WHERE id = ?1", [id])?;
            if n > 0 {
                tx.execute("DELETE FROM transcript_search WHERE rowid = ?1", [id])?;
                gone += n;
            }
        }
        if gone > 0 {
            tx.execute(
                "INSERT INTO transcript_search (transcript_search) VALUES ('optimize')",
                [],
            )?;
            unpin_gone(&tx)?;
        }
        tx.commit()?;
        open.all_in_one_file();
        Ok(())
    }

    /// Make this copy the one to use of its video.
    pub fn choose_id(&self, id: i64) -> Result<()> {
        match self.mark(id)? {
            Some(mark) => self.choose(&mark),
            None => Ok(()),
        }
    }

    /// Every copy of every video, newest first.
    pub fn all(&self) -> Result<Vec<Listed>> {
        self.list(
            "SELECT id, title, words, strftime('%Y-%m-%d %H:%M', transcribed_at, 'localtime'),
               video_id, link
             FROM transcripts ORDER BY transcribed_at DESC, id DESC",
            [],
        )
    }

    fn list(&self, sql: &str, params: impl Params) -> Result<Vec<Listed>> {
        let open = self.lock();
        let mut query = open.db.prepare(sql)?;
        let rows = query.query_map(params, |r| {
            let Some(when) = when(r, 3)? else {
                return Ok(None);
            };
            let key = VideoKey(r.get(4)?);
            let link = cleaned(r, 5)?;
            Ok(Some(Listed {
                id: r.get(0)?,
                title: cleaned(r, 1)?,
                words: r.get::<_, i64>(2)?.max(0) as usize,
                when,
                site: key.site(&link),
                own: key.own(&link),
            }))
        })?;
        known(rows)
    }

    /// The copies there are of a video, the one to use first and then the
    /// newest.
    pub fn copies(&self, video: &VideoKey) -> Result<Vec<Copy>> {
        let open = self.lock();
        let mut query = open.db.prepare(
            "SELECT id, title, source, model, video_language, words,
               strftime('%Y-%m-%d %H:%M', transcribed_at, 'localtime'), had_nothing,
               transclip_version
             FROM transcripts WHERE video_id = ?1
             ORDER BY chosen DESC, transcribed_at DESC, id DESC",
        )?;
        let rows = query.query_map([video.as_str()], |r| {
            let Some(when) = when(r, 6)? else {
                return Ok(None);
            };
            Ok(Some(Copy {
                id: r.get(0)?,
                title: cleaned(r, 1)?,
                place: Place::named(&r.get::<_, String>(2)?),
                model: r.get(3)?,
                version: r.get(8)?,
                language: r.get(4)?,
                words: r.get::<_, i64>(5)?.max(0) as usize,
                when,
                had_nothing: r
                    .get::<_, String>(7)?
                    .split(',')
                    .filter(|p| !p.is_empty())
                    .map(Place::named)
                    .collect(),
            }))
        })?;
        known(rows)
    }

    /// Make a copy the one to use for its video, from now on.
    pub fn choose(&self, mark: &Mark) -> Result<()> {
        self.lock_to_write()?.db.execute(
            "UPDATE transcripts SET chosen = (id = ?1)
             WHERE video_id = (SELECT video_id FROM transcripts WHERE id = ?1 AND mark = ?2)",
            params![mark.id, mark.mark],
        )?;
        Ok(())
    }

    /// Open one; None if it isn't there any more.
    pub fn saved(&self, id: i64) -> Result<Option<Saved>> {
        let open = self.lock();
        let found = open
            .db
            .query_row(
                "SELECT video_id, link, title, channel, length_seconds, source, language, model,
                   body, strftime('%Y-%m-%d %H:%M', transcribed_at, 'localtime'), mark,
                   video_language, (SELECT words FROM spoken WHERE spoken.id = transcripts.id)
                 FROM transcripts WHERE id = ?1",
                [id],
                |r| {
                    let video_id: String = r.get(0)?;
                    let link = cleaned(r, 1)?;
                    let language = r.get::<_, Option<String>>(6)?.unwrap_or_default();
                    let language = text::strip_controls(&language);
                    let place = Place::named(&r.get::<_, String>(5)?);
                    let body: String = r.get(8)?;
                    let model = r
                        .get::<_, Option<String>>(7)?
                        .map(|m| text::strip_controls(&m));
                    let made_with = model.clone();
                    Ok((
                        body,
                        Saved {
                            t: Transcript {
                                title: cleaned(r, 2)?,
                                channel: r
                                    .get::<_, Option<String>>(3)?
                                    .map(|c| text::strip_controls(&c)),
                                url: address(&video_id, link),
                                duration: r.get(4)?,
                                source: match place {
                                    Place::Captions => Source::Captions(language),
                                    Place::Auto => Source::AutoCaptions(language),
                                    Place::Here => match model {
                                        Some(model) if crate::scribe::who(&model).is_some() => {
                                            Source::Online { model, language }
                                        }
                                        Some(model) if transcribe::joined(&model).is_some() => {
                                            Source::Joined(transcribe::joined(&model).unwrap_or(0))
                                        }
                                        _ => Source::Parakeet,
                                    },
                                },
                                blocks: Vec::new(),
                                spoken: r
                                    .get::<_, Option<String>>(12)?
                                    .map_or_else(Spoken::default, |words| Spoken::read(&words)),
                            },
                            place,
                            when: when(r, 9)?.ok_or(rusqlite::Error::InvalidQuery)?,
                            model: made_with,
                            video_language: r
                                .get::<_, Option<String>>(11)?
                                .map(|l| text::strip_controls(&l)),
                            mark: Mark {
                                id,
                                mark: r.get(10)?,
                                binned: 0,
                            },
                        },
                    ))
                },
            )
            .optional()?;
        let Some((body, mut saved)) = found else {
            return Ok(None);
        };
        saved.t.blocks = blocks(&body)?;
        Ok(Some(saved))
    }

    /// Call what's under this another name.
    pub fn rename(&self, video: &VideoKey, was: &str, name: &str) -> Result<()> {
        let mut open = self.lock_to_write()?;
        let tx = open
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut found =
            tx.prepare("SELECT id, body FROM transcripts WHERE video_id = ?1 AND title = ?2")?;
        let read = |r: &rusqlite::Row| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?));
        let all = found.query_map([video.as_str(), was], read)?;
        let all = all.collect::<rusqlite::Result<Vec<_>>>()?;
        drop(found);
        for table in ["transcripts", "bin"] {
            tx.execute(
                &format!("UPDATE {table} SET title = ?2 WHERE video_id = ?1 AND title = ?3"),
                params![video.as_str(), name, was],
            )?;
        }
        for (id, body) in all {
            let paragraphs = blocks(&body)?;
            let words: Vec<&str> = paragraphs.iter().map(Block::words).collect();
            tx.execute("DELETE FROM transcript_search WHERE rowid = ?1", [id])?;
            tx.execute(
                "INSERT INTO transcript_search (rowid, title, text) VALUES (?1, ?2, ?3)",
                params![id, name, words.join(BREAK)],
            )?;
        }
        tx.commit()?;
        open.all_in_one_file();
        Ok(())
    }

    /// Delete one for good, from the search as well. One that has gone already
    /// is no trouble.
    #[cfg(test)]
    pub fn delete(&self, mark: &Mark) -> Result<()> {
        let mut open = self.lock_to_write()?;
        let tx = open
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let gone = tx.execute(
            "DELETE FROM transcripts WHERE id = ?1 AND mark = ?2",
            params![mark.id, mark.mark],
        )?;
        if gone > 0 {
            tx.execute("DELETE FROM transcript_search WHERE rowid = ?1", [mark.id])?;
            // The index only notes that it's gone, and keeps its words until
            // they're next tidied.
            tx.execute(
                "INSERT INTO transcript_search (transcript_search) VALUES ('optimize')",
                [],
            )?;
            unpin_gone(&tx)?;
        }
        tx.commit()?;
        open.all_in_one_file();
        Ok(())
    }

    /// How many there are, and the number of the last one kept.
    pub fn kept_so_far(&self) -> Result<(usize, Option<Mark>)> {
        let open = self.lock();
        let n: i64 = open
            .db
            .query_row("SELECT count(*) FROM transcripts", [], |r| r.get(0))?;
        let last = open
            .db
            .query_row(
                "SELECT id, mark FROM transcripts ORDER BY id DESC LIMIT 1",
                [],
                |r| {
                    Ok(Mark {
                        id: r.get(0)?,
                        mark: r.get(1)?,
                        binned: 0,
                    })
                },
            )
            .optional()?;
        let binned = open
            .db
            .query_row("SELECT COALESCE(max(id), 0) FROM bin", [], |r| r.get(0))?;
        Ok((n as usize, last.map(|last| Mark { binned, ..last })))
    }

    /// Every transcript up to and including `last`, wiped as one is by
    /// `delete`. Nothing, if `last` isn't there: the file has been made again
    /// since, and its numbers are another's. `late`: a No said in this run,
    /// written down with it unless something's been said since, so that
    /// nothing's kept in between. Whether it was.
    pub fn delete_up_to(&self, last: &Mark, late: Option<&Late>) -> Result<bool> {
        let mut open = self.lock_to_write()?;
        let tx = open
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let there: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM transcripts WHERE id = ?1 AND mark = ?2",
                params![last.id, last.mark],
                |r| r.get(0),
            )
            .optional()?;
        if there.is_none() {
            return Err(Trouble(
                "it changed while you were asked, so none were deleted".into(),
            ));
        }
        let mut written = true;
        if let Some(late) = late {
            written = 0 < tx.execute(
                "INSERT INTO settings (key, value, changed_at)
                 VALUES ('history', 'off', strftime('%Y-%m-%dT%H:%M:%fZ', ?1 / 1000.0, 'unixepoch'))
                 ON CONFLICT (key) DO UPDATE
                 SET value = excluded.value, changed_at = excluded.changed_at
                 WHERE settings.changed_at IS ?2",
                params![late.at, late.seen],
            )?;
        }
        tx.execute("DELETE FROM transcripts WHERE id <= ?1", [last.id])?;
        // All of it is meant, so what was deleted before goes too.
        tx.execute("DELETE FROM bin WHERE id <= ?1", [last.id.max(last.binned)])?;
        tx.execute("DELETE FROM transcript_search WHERE rowid <= ?1", [last.id])?;
        tx.execute(
            "INSERT INTO transcript_search (transcript_search) VALUES ('optimize')",
            [],
        )?;
        unpin_gone(&tx)?;
        tx.commit()?;
        open.all_in_one_file();
        Ok(written)
    }

    /// The transcripts with these words in their title or their text, the best
    /// first: next to each other, or if none has them so, anywhere. The last
    /// word may be half typed. None if there's nothing to look for.
    pub fn search(&self, typed: &str) -> Result<Option<(Search, Vec<i64>)>> {
        let Some(phrase) = Search::phrase(typed) else {
            return Ok(None);
        };
        let found = self.matching(&phrase)?;
        if found.is_empty()
            && let Some(words) = Search::words(typed)
        {
            let found = self.matching(&words)?;
            if !found.is_empty() {
                return Ok(Some((words, found)));
            }
        }
        Ok(Some((phrase, found)))
    }

    fn matching(&self, search: &Search) -> Result<Vec<i64>> {
        let open = self.lock();
        let mut query = open.db.prepare(
            "SELECT rowid FROM transcript_search WHERE transcript_search MATCH ?1
             ORDER BY bm25(transcript_search, 5.0, 1.0), rowid DESC",
        )?;
        let rows = query.query_map([search.query(" ")], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Where a search's words are in one transcript, and its text.
    pub fn hits(&self, search: &Search, id: i64) -> Result<(Hits, Vec<Block>)> {
        let mut open = self.lock();
        let (title, body): (String, String) = open.db.query_row(
            "SELECT title, body FROM transcripts WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let blocks = blocks(&body)?;
        let hits = hits(&mut open.look, search, &title, &blocks)?;
        Ok((hits, blocks))
    }

    /// What day it is.
    pub fn today(&self) -> Result<Day> {
        let now = self.lock().db.query_row(
            "SELECT strftime('%Y-%m-%d %H:%M', 'now', 'localtime')",
            [],
            |r| when(r, 0),
        )?;
        now.map(|now| now.day)
            .ok_or_else(|| Trouble("the date isn't known".into()))
    }
}

impl Open {
    fn new(path: &Path) -> Result<Open> {
        let db = database::open(path, &STEPS)?;
        let look = Connection::open_in_memory()?;
        look.execute_batch(LOOK)?;
        Ok(Open {
            db,
            look,
            #[cfg(unix)]
            file: which(path),
            unfinished: Cell::new(false),
            stand_in: false,
        })
    }

    /// In place of one that's being closed. Anything written finds it gone,
    /// and anything read finds nothing there.
    fn stand_in() -> Result<Open> {
        Ok(Open {
            db: Connection::open_in_memory()?,
            look: Connection::open_in_memory()?,
            #[cfg(unix)]
            file: None,
            unfinished: Cell::new(false),
            stand_in: true,
        })
    }

    /// Whether the file that's open is no longer the one with its name.
    fn gone(&self, path: &Path) -> bool {
        #[cfg(unix)]
        return self.stand_in || self.file.is_none() || which(path) != self.file;
        // One that's open can't be deleted there.
        #[cfg(not(unix))]
        return self.stand_in || !path.exists();
    }

    /// Put what's been written so far in the file itself, so that the one file
    /// is all there is, even if the program is ended before it's closed, and
    /// nothing deleted is left. If it's being read, that's finished after the
    /// next change, or on closing.
    fn all_in_one_file(&self) {
        let busy = self
            .db
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0));
        self.unfinished.set(busy != Ok(0));
    }
}

#[cfg(unix)]
fn which(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let file = std::fs::metadata(path).ok()?;
    Some((file.dev(), file.ino()))
}

/// As it's opened, for a test of what happens in between.
#[cfg(test)]
fn bring_up_to_date(db: &mut Connection) -> Result<()> {
    database::bring_up_to_date(db, &STEPS)
}

/// Whether it's because there's one like it already.
fn taken(e: &rusqlite::Error) -> bool {
    e.sqlite_error_code() == Some(ErrorCode::ConstraintViolation)
}

/// None if it isn't a time: something else wrote it.
fn when(r: &Row, column: usize) -> rusqlite::Result<Option<When>> {
    let s: Option<String> = r.get(column)?;
    Ok(s.as_deref().and_then(When::read))
}

/// Words to be shown. They were cleaned before they were saved, but the file
/// may have come from elsewhere.
fn cleaned(r: &Row, column: usize) -> rusqlite::Result<String> {
    Ok(text::strip_controls(&r.get::<_, String>(column)?))
}

/// The rows that could be made sense of.
fn known<T>(rows: impl Iterator<Item = rusqlite::Result<Option<T>>>) -> Result<Vec<T>> {
    Ok(rows
        .filter_map(|row| row.transpose())
        .collect::<rusqlite::Result<_>>()?)
}

/// The address on top of the copied text: as yt-dlp gives it for a video on
/// YouTube, and as pasted for anywhere else.
fn address(video_id: &str, link: String) -> String {
    if links::video_id(&link) == Some(video_id) {
        format!("https://www.youtube.com/watch?v={video_id}")
    } else {
        link
    }
}

fn blocks(body: &str) -> Result<Vec<Block>> {
    let mut blocks: Vec<Block> =
        serde_json::from_str(body).map_err(|_| Trouble("that one is damaged".into()))?;
    for block in &mut blocks {
        let (Block::Heading(words) | Block::Para { text: words, .. }) = block;
        if words.contains(|c: char| c.is_control()) {
            *words = text::strip_controls(words);
        }
    }
    Ok(blocks)
}

fn hits(look: &mut Connection, search: &Search, title: &str, blocks: &[Block]) -> Result<Hits> {
    let tx = look.transaction()?;
    tx.execute("DELETE FROM look", [])?;
    {
        let mut put = tx.prepare("INSERT INTO look (rowid, text) VALUES (?1, ?2)")?;
        put.execute(params![0, title])?;
        for (i, block) in blocks.iter().enumerate() {
            put.execute(params![i as i64 + 1, block.words()])?;
        }
    }
    let mut hits = Hits::default();
    {
        let mut query = tx.prepare(
            "SELECT rowid, highlight(look, 0, char(1), char(2)) FROM look
             WHERE look MATCH ?1 ORDER BY rowid",
        )?;
        let mut rows = query.query([search.query(" OR ")])?;
        while let Some(row) = rows.next()? {
            let at: i64 = row.get(0)?;
            let Some(block) = (at as usize).checked_sub(1) else {
                hits.in_title = true;
                continue;
            };
            let marked: String = row.get(1)?;
            hits.at.extend(
                marked_parts(&marked, blocks[block].words())
                    .into_iter()
                    .map(|part| (block, part)),
            );
        }
    }
    tx.commit()?;
    Ok(hits)
}

/// The parts of `text` between marks in `marked`, which is it with the marks.
fn marked_parts(marked: &str, text: &str) -> Vec<Range<usize>> {
    let mut parts = Vec::new();
    let mut plain = String::with_capacity(text.len());
    let mut from = 0;
    for c in marked.chars() {
        match c {
            '\u{1}' => from = plain.len(),
            '\u{2}' => parts.push(from..plain.len()),
            c => plain.push(c),
        }
    }
    // Anything else would put the marks in the wrong places.
    if plain == text { parts } else { Vec::new() }
}

impl Search {
    pub fn phrase(typed: &str) -> Option<Search> {
        let typed = Search::kept(typed);
        typed
            .contains(char::is_alphanumeric)
            .then(|| Search::Phrase(typed.to_string()))
    }

    /// As much of what's typed as is searched for.
    fn kept(typed: &str) -> &str {
        let typed = typed.trim();
        let end = typed.char_indices().nth(LONGEST_SEARCH);
        end.map_or(typed, |(end, _)| typed[..end].trim_end())
    }

    /// None if it's only one word.
    pub fn words(typed: &str) -> Option<Search> {
        // As the index splits them: "red-blue" is two.
        let joins = |c: char| c.is_alphanumeric() || ('\u{300}'..='\u{36f}').contains(&c);
        let words: Vec<String> = Search::kept(typed)
            .split(|c| !joins(c))
            .filter(|w| w.contains(char::is_alphanumeric))
            .map(str::to_string)
            .collect();
        (words.len() > 1).then_some(Search::Words(words))
    }

    /// As the index is asked for it. Everything typed is inside quotes, so
    /// none of it is taken for instructions.
    pub fn query(&self, join: &str) -> String {
        let quoted = |s: &str| format!("\"{}\"", s.replace('"', "\"\"").replace('\0', " "));
        let words = match self {
            Search::Phrase(words) => vec![quoted(words)],
            Search::Words(words) => words.iter().map(|w| quoted(w)).collect(),
        };
        words.join(join) + " *"
    }

    /// `"cables"`, or `"bridge" and "cables"`, for saying.
    pub fn said(&self) -> String {
        match self {
            Search::Phrase(words) => {
                let words: Vec<&str> = words.split_whitespace().collect();
                format!("\"{}\"", text::strip_controls(&words.join(" ")))
            }
            Search::Words(words) => {
                let mut said: Vec<String> = words
                    .iter()
                    .map(|w| format!("\"{}\"", text::strip_controls(w)))
                    .collect();
                let last = said.pop().unwrap_or_default();
                format!("{} and {last}", said.join(", "))
            }
        }
    }
}

/// The videos pinned, as kept.
fn pinned(db: &Connection) -> Result<Vec<String>> {
    let kept: Option<String> = db
        .query_row("SELECT value FROM settings WHERE key = 'pinned'", [], |r| {
            r.get(0)
        })
        .optional()?;
    Ok(kept
        .map(|v| {
            v.lines()
                .filter(|l| !l.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default())
}

fn set_pinned(db: &Connection, videos: &[String]) -> Result<()> {
    db.execute(
        "INSERT INTO settings (key, value, changed_at)
         VALUES ('pinned', ?1, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
         ON CONFLICT (key) DO UPDATE
         SET value = excluded.value, changed_at = excluded.changed_at",
        [videos.join("\n")],
    )?;
    Ok(())
}

/// Unpin the videos that no longer have a transcript, so one done again
/// later isn't pinned, and pinning another isn't refused for them.
fn unpin_gone(db: &Connection) -> Result<()> {
    let kept = pinned(db)?;
    let mut there = db.prepare("SELECT EXISTS (SELECT 1 FROM transcripts WHERE video_id = ?1)")?;
    let mut left = Vec::new();
    for video in &kept {
        if there.query_row([video], |r| r.get::<_, bool>(0))? {
            left.push(video.clone());
        }
    }
    if left.len() < kept.len() {
        set_pinned(db, &left)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tempfile::TempDir;

    /// 14:00 on the 26th of November 2026, in milliseconds since 1970.
    const NOW: i64 = 1_795_701_600_000;

    /// One that's been said yes to.
    fn new() -> (TempDir, History) {
        let dir = tempfile::tempdir().unwrap();
        let history = History::open(&dir.path().join("transclip.db")).unwrap();
        history.turn(true, NOW).unwrap();
        (dir, history)
    }

    fn para(start: f32, text: &str) -> Block {
        Block::Para {
            start,
            text: text.into(),
        }
    }

    fn transcript(title: &str, source: Source, blocks: Vec<Block>) -> Transcript {
        Transcript {
            title: title.into(),
            channel: Some("Channel name".into()),
            url: "https://www.youtube.com/watch?v=abc123XYZ_0".into(),
            duration: Some(900.0),
            source,
            blocks,
            spoken: Default::default(),
        }
    }

    fn elsewhere(id: VideoKey, link: &str) -> Video {
        Video {
            id,
            link: link.into(),
            channel_id: None,
            language: None,
            had_nothing: Vec::new(),
        }
    }

    /// The three kinds of key can't be taken for each other, and the same id
    /// on two sites is two videos.
    #[test]
    fn keys_for_videos_on_different_sites_never_meet() {
        let keys = [
            yt("abc123XYZ_0"),
            VideoKey::extracted("Reddit", "abc123XYZ_0").unwrap(),
            VideoKey::extracted("TikTok", "abc123XYZ_0").unwrap(),
            // As long as a YouTube id, but with a space in it.
            VideoKey::extracted("Reddit", "123").unwrap(),
            VideoKey::address("https://example.com/abc123XYZ_0"),
            VideoKey::address("https://example.org/abc123XYZ_0"),
        ];
        for (i, a) in keys.iter().enumerate() {
            for b in &keys[i + 1..] {
                assert_ne!(a, b);
            }
        }
        assert_eq!(keys[3].as_str(), "reddit 123");
        assert_eq!(VideoKey::youtube(keys[3].as_str()), None);
    }

    #[test]
    fn a_key_for_another_site_needs_an_extractor_and_an_id() {
        assert_eq!(VideoKey::extracted("", "1"), None);
        assert_eq!(VideoKey::extracted("Reddit", " "), None);
        assert_eq!(VideoKey::extracted("facebook:reel", "1"), None);
        assert_eq!(
            VideoKey::extracted("Reddit", "1\u{1b}[2J")
                .unwrap()
                .as_str(),
            "reddit 1[2J"
        );
    }

    #[test]
    fn a_youtube_key_is_taken_from_a_link_to_one_video() {
        for link in [
            "https://youtu.be/abc123XYZ_0?si=x",
            "https://www.youtube.com/watch?v=abc123XYZ_0",
            "abc123XYZ_0",
        ] {
            assert_eq!(VideoKey::from_link(link), Some(yt("abc123XYZ_0")), "{link}");
        }
        for link in [
            "https://www.youtube.com/@channel",
            "https://www.facebook.com/watch/?v=1234567890123456",
            "https://www.tiktok.com/@nasa/video/7106594312292453675",
        ] {
            assert_eq!(VideoKey::from_link(link), None, "{link}");
        }
    }

    /// The independent review: a video 0.3 kept by its address went under a
    /// new key in 0.4, apart from its copies. It stays under the address.
    #[test]
    fn a_video_kept_by_its_address_stays_under_it() {
        let (_dir, history) = new();
        let t = transcript("Rockets", Source::Parakeet, vec![para(0.0, "words")]);
        let url = "https://www.facebook.com/watch/?v=1234567890123456";
        let facebook = VideoKey::extracted("Facebook", "1234567890123456").unwrap();
        // Nothing kept before: its new key.
        assert_eq!(history.key_for(&facebook, url).unwrap(), facebook);
        history
            .save(&t, &elsewhere(VideoKey::address(url), url))
            .unwrap();
        assert_eq!(
            history.key_for(&facebook, url).unwrap(),
            VideoKey::address(url)
        );
        // Another video, or one kept under its new key already, keeps its own.
        let other = VideoKey::extracted("Facebook", "1").unwrap();
        assert_eq!(
            history
                .key_for(&other, "https://www.facebook.com/watch/?v=1")
                .unwrap(),
            other
        );
        let tiktok = VideoKey::extracted("TikTok", "2").unwrap();
        let link = "https://www.tiktok.com/@a/video/2";
        history
            .save(&t, &elsewhere(VideoKey::address(link), link))
            .unwrap();
        history.save(&t, &elsewhere(tiktok.clone(), link)).unwrap();
        assert_eq!(history.key_for(&tiktok, link).unwrap(), tiktok);
        // YouTube's ids and addresses are what they are.
        assert_eq!(
            history.key_for(&yt("abc123XYZ_0"), url).unwrap(),
            yt("abc123XYZ_0")
        );
    }

    /// Kept apart in the history, and each grouped with its own copies.
    #[test]
    fn the_same_id_on_two_sites_is_two_videos_in_the_history() {
        let (_dir, history) = new();
        let t = transcript("Same id", Source::Parakeet, vec![para(0.0, "words")]);
        let reddit = VideoKey::extracted("Reddit", "abc123XYZ_0").unwrap();
        history.save(&t, &video("abc123XYZ_0")).unwrap();
        for _ in 0..2 {
            let link = "https://www.reddit.com/r/space/comments/abc123XYZ_0/";
            history.save(&t, &elsewhere(reddit.clone(), link)).unwrap();
        }
        assert_eq!(history.copies(&yt("abc123XYZ_0")).unwrap().len(), 1);
        assert_eq!(history.copies(&reddit).unwrap().len(), 2);
        assert_eq!(history.recent(5).unwrap().len(), 2);
    }

    /// Where each in a list is from: YouTube's by their ids, others by what
    /// read them, or by their address, as 0.3 kept those.
    #[test]
    fn a_list_says_where_each_video_is_from() {
        let (_dir, history) = new();
        let t = transcript("Somewhere", Source::Parakeet, vec![para(0.0, "words")]);
        let tiktok = "https://www.tiktok.com/@nasa/video/7106594312292453675";
        let file = "https://example.com/a/video.mp4";
        let bilibili = "https://www.bilibili.com/video/BV1xx411c7mD";
        for video in [
            video("abc123XYZ_0"),
            elsewhere(
                VideoKey::extracted("TikTok", "7106594312292453675").unwrap(),
                tiktok,
            ),
            elsewhere(VideoKey::address(file), file),
            elsewhere(
                VideoKey::extracted("BiliBili", "BV1xx411c7mD").unwrap(),
                bilibili,
            ),
        ] {
            history.save(&t, &video).unwrap();
        }
        let mut sites: Vec<Site> = history.all().unwrap().into_iter().map(|l| l.site).collect();
        sites.sort_by_key(|s| s.name().to_string());
        assert_eq!(
            sites,
            [
                Site::Known(Platform::TikTok),
                Site::Known(Platform::YouTube),
                Site::Other("bilibili.com".into()),
                Site::Other("example.com".into()),
            ]
        );
    }

    /// A transcript saved late goes under the time it was made, and a copy of
    /// the same video made since stays the one to use.
    #[test]
    fn one_saved_late_keeps_its_time_and_place() {
        let (_dir, history) = new();
        let t = |title| transcript(title, Source::Parakeet, vec![para(0.0, "cables")]);
        history
            .save(&t("Made since"), &video("abc123XYZ_0"))
            .unwrap();
        // 14:00 on the 26th of November 2026.
        let made = NOW / 1000;
        history
            .save_made_at(
                &t("Made first"),
                &video("abc123XYZ_0"),
                None,
                Made {
                    at: made,
                    chosen: None,
                },
            )
            .unwrap();
        let rows: Vec<(String, String, i64)> = {
            let open = history.lock();
            let mut find = open
                .db
                .prepare(
                    "SELECT title, transcribed_at, chosen FROM transcripts
                     ORDER BY chosen DESC, transcribed_at DESC, id DESC",
                )
                .unwrap();
            find.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .unwrap()
                .map(|row| row.unwrap())
                .collect()
        };
        assert_eq!(rows[0].0, "Made since", "{rows:?}");
        assert_eq!(
            rows[1],
            ("Made first".into(), "2026-11-26T14:00:00Z".into(), 0)
        );
    }

    /// Nor does it undo a copy chosen since it was made.
    #[test]
    fn one_saved_late_leaves_the_one_chosen() {
        let (_dir, history) = new();
        let t = |title| transcript(title, Source::Parakeet, vec![para(0.0, "cables")]);
        history.save(&t("First"), &video("abc123XYZ_0")).unwrap();
        history.save(&t("Second"), &video("abc123XYZ_0")).unwrap();
        let first = history.copies(&yt("abc123XYZ_0")).unwrap()[1].id;
        let mark = history.saved(first).unwrap().unwrap().mark;
        history.choose(&mark).unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        history
            .save_made_at(
                &t("Late"),
                &video("abc123XYZ_0"),
                None,
                Made {
                    at: now + 60,
                    chosen: None,
                },
            )
            .unwrap();
        let copies = history.copies(&yt("abc123XYZ_0")).unwrap();
        assert_eq!(copies.len(), 3);
        assert_eq!(copies[0].id, first);
    }

    /// A choice there was already when it was made is undone, as it would
    /// have been had it been saved then.
    #[test]
    fn one_saved_late_undoes_a_choice_from_before_it() {
        let (_dir, history) = new();
        let t = |title| transcript(title, Source::Parakeet, vec![para(0.0, "cables")]);
        history.save(&t("First"), &video("abc123XYZ_0")).unwrap();
        history.save(&t("Second"), &video("abc123XYZ_0")).unwrap();
        let first = history.copies(&yt("abc123XYZ_0")).unwrap()[1].id;
        let mark = history.saved(first).unwrap().unwrap().mark;
        history.choose(&mark).unwrap();
        assert_eq!(
            history.chosen_copy(&yt("abc123XYZ_0")).unwrap(),
            Some(first)
        );
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let made = Made {
            at: now + 60,
            chosen: Some(first),
        };
        history
            .save_made_at(&t("Late"), &video("abc123XYZ_0"), None, made)
            .unwrap();
        let copies = history.copies(&yt("abc123XYZ_0")).unwrap();
        assert_eq!(copies[0].title, "Late");
        assert_eq!(history.chosen_copy(&yt("abc123XYZ_0")).unwrap(), None);
    }

    fn yt(id: &str) -> VideoKey {
        VideoKey::youtube(id).unwrap()
    }

    fn video(id: &str) -> Video {
        Video {
            id: yt(id),
            link: format!("https://youtu.be/{id}?si=x"),
            channel_id: Some("UCabc".into()),
            language: Some("en".into()),
            had_nothing: Vec::new(),
        }
    }

    /// Save one, and return its id.
    fn put(history: &History, id: &str, title: &str, text: &str) -> i64 {
        let t = transcript(title, Source::Parakeet, vec![para(0.0, text)]);
        history.save(&t, &video(id)).unwrap();
        let all = history.all().unwrap();
        all.iter().map(|l| l.id).max().unwrap()
    }

    /// As if it was saved this long ago.
    fn age(history: &History, id: i64, by: &str) {
        let aged = history.lock().db.execute(
            "UPDATE transcripts SET transcribed_at =
               strftime('%Y-%m-%dT%H:%M:%SZ', transcribed_at, ?2) WHERE id = ?1",
            params![id, by],
        );
        assert_eq!(aged.unwrap(), 1);
    }

    fn found(history: &History, typed: &str) -> Vec<String> {
        let Some((_, ids)) = history.search(typed).unwrap() else {
            return Vec::new();
        };
        let all = history.all().unwrap();
        ids.iter()
            .map(|id| all.iter().find(|l| l.id == *id).unwrap().title.clone())
            .collect()
    }

    #[test]
    fn reopens_exactly_what_was_saved() {
        let (_dir, history) = new();
        let blocks = vec![
            para(0.0, "Cold open, “quoted” and café ♪"),
            Block::Heading("Intro: what's a \"bridge\"?".into()),
            para(1.8, "First point\tgoes on.\nAnd on."),
            para(12_345.678, "日本語の橋"),
            para(0.1 + 0.2, ""),
        ];
        for (source, language) in [
            (Source::Captions("en-GB".into()), Some("en-GB")),
            // The speaker's own, which YouTube marks.
            (Source::AutoCaptions("de-orig".into()), Some("de")),
            (Source::Parakeet, None),
        ] {
            let t = transcript("How bridges hold themselves up", source, blocks.clone());
            history.save(&t, &video("abc123XYZ_0")).unwrap();
            let id = history.all().unwrap()[0].id;
            let saved = history.saved(id).unwrap().unwrap();
            assert_eq!(saved.t.blocks, blocks);
            assert_eq!(saved.t.title, t.title);
            assert_eq!(saved.t.channel, t.channel);
            assert_eq!(saved.t.duration, t.duration);
            // What's copied from it is the same, with times or without.
            for timestamps in [false, true] {
                assert_eq!(
                    saved.t.clipboard_text(false, timestamps),
                    t.clipboard_text(false, timestamps)
                );
            }
            let (place, got) = match &saved.t.source {
                Source::Captions(l) => (Place::Captions, Some(l.as_str())),
                Source::AutoCaptions(l) => (Place::Auto, Some(l.as_str())),
                Source::Joined(_) => (Place::Here, None),
                Source::Online { language, .. } => (Place::Here, Some(language.as_str())),
                Source::Parakeet => (Place::Here, None),
            };
            assert_eq!(got, language);
            let here = place == Place::Here;
            assert_eq!(saved.model.as_deref(), here.then_some(transcribe::MODEL));
        }
        assert!(history.saved(99).unwrap().is_none());
    }

    /// The same files in the same order are the same one, and it's their own.
    #[test]
    fn what_is_joined_is_known_by_what_it_is_from() {
        let (one, two) = (
            VideoKey::file("a1"),
            VideoKey::youtube("abc123XYZ_0").unwrap(),
        );
        let key = VideoKey::joined(&[one.clone(), two.clone()]);
        assert_eq!(key, VideoKey::joined(&[one.clone(), two.clone()]));
        assert_ne!(key, VideoKey::joined(&[two, one]));
        assert!(key.as_str().starts_with("joined ") && key.as_str().len() == 31);
        assert_eq!(key.site(""), Site::Own);
        // What it is goes by where it was, for a mark in the lists.
        for (place, is) in [
            ("~/Movies/Beach day.MP4", Strand::Video),
            ("/Films/memo.m4a", Strand::Audio),
            ("Beach day 1, Walk home", Strand::Words),
        ] {
            assert_eq!(VideoKey::file("a1").own(place), Some(is), "{place}");
        }
        assert_eq!(VideoKey::youtube("abc123XYZ_0").unwrap().own(""), None);
        let (_dir, history) = new();
        let t = transcript("Beach day", Source::Joined(3), vec![para(0.0, "words")]);
        let video = Video {
            id: key.clone(),
            link: String::new(),
            channel_id: None,
            language: None,
            had_nothing: Vec::new(),
        };
        history.save(&t, &video).unwrap();
        let copy = history.copies(&key).unwrap().remove(0);
        let saved = history.saved(copy.id).unwrap().unwrap();
        assert!(matches!(saved.t.source, Source::Joined(3)));
        assert_eq!(history.videos().unwrap()[0].copies[0].title, "Beach day");
        assert_eq!(
            transcribe::made_locally(saved.model.as_deref()),
            "Put together from 3 files"
        );
    }

    #[test]
    fn a_link_that_is_not_youtubes_is_kept_as_it_was() {
        let (_dir, history) = new();
        let t = transcript("Elsewhere", Source::Parakeet, vec![para(0.0, "Words.")]);
        let elsewhere = Video {
            id: VideoKey::extracted("Reddit", "123456789").unwrap(),
            link: "https://www.reddit.com/r/space/comments/123456789/".into(),
            channel_id: None,
            language: None,
            had_nothing: Vec::new(),
        };
        history.save(&t, &elsewhere).unwrap();
        let id = history.all().unwrap()[0].id;
        let saved = history.saved(id).unwrap().unwrap();
        assert_eq!(
            saved.t.url,
            "https://www.reddit.com/r/space/comments/123456789/"
        );
    }

    #[test]
    fn every_copy_is_kept_and_the_newest_is_used_until_another_is_chosen() {
        let (_dir, history) = new();
        let first = put(&history, "abc123XYZ_0", "Bridges", "one two three");
        // In the same second, so they're given the next ones.
        let second = put(&history, "abc123XYZ_0", "Bridges", "one two");
        let third = put(&history, "abc123XYZ_0", "Bridges", "one");
        let other = put(&history, "def456UVW_1", "Arches", "something else");
        age(&history, first, "-2 days");
        age(&history, second, "-1 days");
        age(&history, third, "-1 hours");
        assert_eq!(history.count().unwrap(), 4);
        let ids = |list: Vec<Listed>| list.iter().map(|l| l.id).collect::<Vec<_>>();
        assert_eq!(ids(history.all().unwrap()), [other, third, second, first]);

        // Each video once, as the copy to use.
        let recent = |n| ids(history.recent(n).unwrap());
        let copies = || -> Vec<i64> {
            let copies = history.copies(&yt("abc123XYZ_0")).unwrap();
            copies.iter().map(|c| c.id).collect()
        };
        assert_eq!(recent(5), [other, third]);
        assert_eq!(recent(1), [other]);
        assert_eq!(copies(), [third, second, first]);
        let choose = |id| {
            let mark = history.saved(id).unwrap().unwrap().mark;
            history.choose(&mark).unwrap();
        };
        choose(first);
        assert_eq!(recent(5), [other, first]);
        assert_eq!(copies(), [first, third, second]);
        choose(second);
        assert_eq!(copies(), [second, third, first]);

        // Doing it again makes the new one the one to use. Nothing chosen for
        // another video changes.
        choose(other);
        let fourth = put(&history, "abc123XYZ_0", "Bridges", "four words are here");
        assert_eq!(copies(), [fourth, third, second, first]);
        assert_eq!(history.copies(&yt("def456UVW_1")).unwrap()[0].id, other);
        assert_eq!(history.copies(&yt("notsaved___")).unwrap(), []);

        // Deleting the newest goes back to the one before.
        let mark = history.saved(fourth).unwrap().unwrap().mark;
        history.delete(&mark).unwrap();
        assert_eq!(copies(), [third, second, first]);
    }

    /// Pins are kept as a setting, in the order given, and come back so.
    #[test]
    fn pins_are_kept_in_order_and_need_nothing_new_in_the_file() {
        let (dir, history) = new();
        assert_eq!(history.pins().unwrap(), Vec::<String>::new());
        put(&history, "abc123XYZ_0", "Bridges", "one");
        put(&history, "def456UVW_1", "Arches", "two");
        let pinned = vec!["def456UVW_1".to_string(), "abc123XYZ_0".to_string()];
        history.set_pins(&pinned).unwrap();
        assert_eq!(history.pins().unwrap(), pinned);
        history.set_pins(&[]).unwrap();
        assert_eq!(history.pins().unwrap(), Vec::<String>::new());
        history.set_pins(&pinned).unwrap();
        drop(history);
        // Pinning by itself doesn't change the file's version.
        let again = History::open(&dir.path().join("transclip.db")).unwrap();
        assert_eq!(again.pins().unwrap(), pinned);
        let version: i64 = again
            .lock()
            .db
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, STEPS.len() as i64);
    }

    /// Each video once, newest first, with its copies newest first, the one
    /// to use, and what can be said of it.
    #[test]
    fn each_video_comes_with_its_copies_and_the_one_to_use() {
        let (_dir, history) = new();
        let first = put(&history, "abc123XYZ_0", "Bridges", "one two three");
        let second = put(&history, "abc123XYZ_0", "Bridges", "one two");
        let other = put(&history, "def456UVW_1", "Arches", "something else");
        age(&history, first, "-2 days");
        age(&history, second, "-1 days");
        let videos = history.videos().unwrap();
        let keys: Vec<&str> = videos.iter().map(|v| v.key.as_str()).collect();
        assert_eq!(keys, ["def456UVW_1", "abc123XYZ_0"]);
        let bridges = &videos[1];
        let ids: Vec<i64> = bridges.copies.iter().map(|c| c.id).collect();
        assert_eq!(ids, [second, first]);
        assert_eq!(bridges.main, 0);
        assert_eq!(bridges.length, Some(900.0));
        assert_eq!(bridges.channel.as_deref(), Some("Channel name"));
        assert_eq!(
            bridges.from,
            [
                "Transcribed locally by Parakeet",
                "Transcribed locally by Parakeet"
            ]
        );

        // The one chosen is the one to use; the others are the ones to tidy.
        assert_eq!(history.other_copies().unwrap(), [first]);
        history.choose_id(first).unwrap();
        let videos = history.videos().unwrap();
        assert_eq!(videos[1].copies[videos[1].main].id, first);
        assert_eq!(history.other_copies().unwrap(), [second]);
        history.choose_id(-1).unwrap();

        let counts = history.copy_counts(&[first, other]).unwrap();
        assert_eq!((counts[&first], counts[&other]), (2, 1));
        assert_eq!(
            history.video_of(other).unwrap().as_deref(),
            Some("def456UVW_1")
        );
        assert_eq!(history.video_of(-1).unwrap(), None);
        let used = history
            .of_videos(&[
                "abc123XYZ_0".into(),
                "gone_______".into(),
                "def456UVW_1".into(),
            ])
            .unwrap();
        assert_eq!(
            used.iter().map(|l| l.id).collect::<Vec<_>>(),
            [first, other]
        );
        assert_eq!(history.words().unwrap(), 3 + 2 + 2);

        history.delete_ids(&[first, -1, second]).unwrap();
        let videos = history.videos().unwrap();
        assert_eq!(videos.len(), 1);
        assert_eq!(videos[0].key, "def456UVW_1");
        assert_eq!(history.words().unwrap(), 2);
    }

    /// A video with nothing left is unpinned, however its transcripts went,
    /// so doing it again later doesn't bring it back pinned.
    #[test]
    fn a_video_with_nothing_left_is_unpinned() {
        let (_dir, history) = new();
        let a = put(&history, "abc123XYZ_0", "Bridges", "one");
        let a2 = put(&history, "abc123XYZ_0", "Bridges", "one two");
        let b = put(&history, "def456UVW_1", "Arches", "two");
        let c = put(&history, "ghi789RST_2", "Domes", "three");
        let pins = ["abc123XYZ_0", "def456UVW_1", "ghi789RST_2"].map(String::from);
        history.set_pins(&pins).unwrap();
        // One copy of two: still pinned.
        history.delete_ids(&[a]).unwrap();
        assert_eq!(history.pins().unwrap(), pins);
        history.delete_ids(&[a2, b]).unwrap();
        assert_eq!(history.pins().unwrap(), ["ghi789RST_2"]);
        let mark = history.saved(c).unwrap().unwrap().mark;
        history.delete(&mark).unwrap();
        assert_eq!(history.pins().unwrap(), Vec::<String>::new());
        put(&history, "ghi789RST_2", "Domes", "again");
        assert_eq!(history.pins().unwrap(), Vec::<String>::new());

        // One left behind by an older Transclip isn't counted.
        history
            .set_pins(&["gone_______".into(), "ghi789RST_2".into()])
            .unwrap();
        assert_eq!(history.pins().unwrap(), ["ghi789RST_2"]);
    }

    /// Tidying finds only those older than it's told, and never a pinned one.
    #[test]
    fn old_ones_are_found_but_not_pinned_ones() {
        let (_dir, history) = new();
        let old = put(&history, "abc123XYZ_0", "Bridges", "one");
        let pinned = put(&history, "def456UVW_1", "Arches", "two");
        let new = put(&history, "ghi789RST_2", "Domes", "three");
        age(&history, old, "-40 days");
        age(&history, pinned, "-400 days");
        age(&history, new, "-10 days");
        let keep = ["def456UVW_1".to_string()];
        assert_eq!(history.older_than(30, &keep).unwrap(), [old]);
        let mut all = history.older_than(5, &[]).unwrap();
        all.sort_unstable();
        assert_eq!(all, [old, pinned, new]);
        assert_eq!(history.older_than(365, &keep).unwrap(), Vec::<i64>::new());
    }

    #[test]
    fn what_a_copy_says_about_itself() {
        let (_dir, history) = new();
        let t = transcript(
            "Bridges",
            Source::AutoCaptions("en-orig".into()),
            vec![Block::Heading("Not counted".into()), para(0.0, "one two")],
        );
        let video = Video {
            had_nothing: vec![Place::Captions],
            ..video("abc123XYZ_0")
        };
        history.save(&t, &video).unwrap();
        let copy = history.copies(&yt("abc123XYZ_0")).unwrap().remove(0);
        assert_eq!(copy.place, Place::Auto);
        assert_eq!(copy.language.as_deref(), Some("en"));
        assert_eq!(copy.model, None);
        assert_eq!(copy.words, 2);
        assert_eq!(copy.had_nothing, [Place::Captions]);
        assert_eq!(copy.when.day, history.today().unwrap());
    }

    /// Opened again, it still says whether YouTube said what language the
    /// video is in: the warning that it may not be English goes by that.
    #[test]
    fn one_opened_again_says_what_language_the_video_is_in() {
        let (_dir, history) = new();
        for (n, language) in [None, Some("de")].into_iter().enumerate() {
            let t = transcript("Wetter", Source::Parakeet, vec![para(0.0, "Guten Tag")]);
            let video = Video {
                language: language.map(String::from),
                ..video(&format!("abc123XYZ_{n}"))
            };
            history.save(&t, &video).unwrap();
            let id = history.all().unwrap().iter().map(|l| l.id).max().unwrap();
            let saved = history.saved(id).unwrap().unwrap();
            assert_eq!(saved.video_language.as_deref(), language);
        }
    }

    #[test]
    fn search_finds_words_in_titles_and_text() {
        let (_dir, history) = new();
        put(
            &history,
            "abc123XYZ_0",
            "How bridges hold themselves up",
            "The deck hangs from cables, the cables pull on the towers.",
        );
        put(
            &history,
            "def456UVW_1",
            "What's inside a bridge cable",
            "Each is made of thousands of wires. Café, naïve.",
        );
        put(
            &history,
            "ghi789RST_2",
            "Arches",
            "An arch is pushed outwards.",
        );
        for (typed, want) in [
            ("cables", vec!["How bridges hold themselves up"]),
            // Half typed, and in a title, which counts for more.
            (
                "cabl",
                vec![
                    "What's inside a bridge cable",
                    "How bridges hold themselves up",
                ],
            ),
            ("ARCH", vec!["Arches"]),
            (
                "  thousands   of wires ",
                vec!["What's inside a bridge cable"],
            ),
            ("cafe", vec!["What's inside a bridge cable"]),
            ("NAÏVE", vec!["What's inside a bridge cable"]),
            ("what's inside", vec!["What's inside a bridge cable"]),
            ("submarine", vec![]),
            ("", vec![]),
            ("  ", vec![]),
            // Marks on their own are nothing to look for.
            ("\"", vec![]),
            ("*", vec![]),
            ("♪ …", vec![]),
        ] {
            assert_eq!(found(&history, typed), want, "{typed:?}");
        }
        // None of these is taken for instructions, or fails.
        for typed in [
            "cables AND",
            "NOT cables",
            "title:arches",
            "\"cables\" OR \"arch\"",
            "NEAR(deck cables)",
            "cables*",
            "-cables",
            "^deck",
            "{title text}: x",
            "cables\0towers",
            "(",
        ] {
            let _ = history.search(typed).unwrap();
        }
        assert_eq!(found(&history, "NOT cables"), [""; 0]);
        assert_eq!(found(&history, "cables\" OR \"arch"), [""; 0]);
        assert_eq!(found(&history, "x\" OR title:\"arch"), [""; 0]);
    }

    #[test]
    fn words_next_to_each_other_first_and_then_anywhere() {
        let (_dir, history) = new();
        let apart = "The towers are tall. They pull on every cable.";
        put(&history, "abc123XYZ_0", "Apart", apart);
        put(
            &history,
            "def456UVW_1",
            "Together",
            "Tall towers, of steel.",
        );
        let (search, _) = history.search("tall towers").unwrap().unwrap();
        assert_eq!(search, Search::Phrase("tall towers".into()));
        assert_eq!(found(&history, "tall towers"), ["Together"]);
        assert_eq!(search.said(), "\"tall towers\"");
        // In the title or the text.
        let (search, _) = history.search("apart cable").unwrap().unwrap();
        assert_eq!(found(&history, "apart cable"), ["Apart"]);
        assert_eq!(search.said(), "\"apart\" and \"cable\"");
        let (search, _) = history.search("apart tall cab").unwrap().unwrap();
        assert_eq!(search.said(), "\"apart\", \"tall\" and \"cab\"");
        // Split as the index splits them.
        assert_eq!(found(&history, "tall-cable pull"), ["Apart"]);
        // Nothing has them, so they're what wasn't found.
        let (search, ids) = history.search("apart steel").unwrap().unwrap();
        assert_eq!(ids, [0; 0]);
        assert_eq!(search.said(), "\"apart steel\"");
    }

    #[test]
    fn says_where_the_words_are() {
        let (_dir, history) = new();
        let blocks = vec![
            Block::Heading("Cables".into()),
            para(0.0, "The deck hangs from cables, and the CABLES pull."),
            para(9.0, "Nothing here."),
            para(12.0, "Café cable-stays"),
        ];
        let t = transcript("A cable", Source::Parakeet, blocks.clone());
        history.save(&t, &video("abc123XYZ_0")).unwrap();
        let id = history.all().unwrap()[0].id;
        let at = |typed: &str| {
            let (search, _) = history.search(typed).unwrap().unwrap();
            let (hits, got) = history.hits(&search, id).unwrap();
            assert_eq!(got, blocks);
            let words: Vec<(usize, &str)> = hits
                .at
                .iter()
                .map(|(block, part)| (*block, &blocks[*block].words()[part.clone()]))
                .collect();
            (hits.in_title, format!("{words:?}"))
        };
        assert_eq!(
            at("cables"),
            (
                false,
                r#"[(0, "Cables"), (1, "cables"), (1, "CABLES")]"#.into()
            )
        );
        // Whole words, where the start of one was typed.
        assert_eq!(
            at("cab"),
            (
                true,
                r#"[(0, "Cables"), (1, "cables"), (1, "CABLES"), (3, "cable")]"#.into()
            )
        );
        // Words together are one place.
        assert_eq!(at("from cables"), (false, r#"[(1, "from cables")]"#.into()));
        assert_eq!(at("cafe cable"), (false, r#"[(3, "Café cable")]"#.into()));
        // And words anywhere are each their own.
        assert_eq!(
            at("deck cafe"),
            (false, r#"[(1, "deck"), (3, "Café")]"#.into())
        );
    }

    #[test]
    fn words_either_side_of_a_break_are_not_together() {
        let (_dir, history) = new();
        let t = transcript(
            "Bridges",
            Source::Parakeet,
            vec![para(0.0, "It ends here."), para(5.0, "Then starts.")],
        );
        history.save(&t, &video("abc123XYZ_0")).unwrap();
        let (search, ids) = history.search("here then").unwrap().unwrap();
        assert_eq!(ids.len(), 1);
        // So they're found as words anywhere, and both can be shown.
        assert!(matches!(search, Search::Words(_)));
        let (hits, _) = history.hits(&search, ids[0]).unwrap();
        assert_eq!(hits.at.len(), 2);
    }

    /// Two copies of Transclip: one has it open while the other deletes it and
    /// saves another.
    #[test]
    fn deleting_one_that_has_gone_leaves_the_next_one_saved() {
        let (dir, history) = new();
        let first = put(&history, "abc123XYZ_0", "Bridges", "cables");
        let open = history.saved(first).unwrap().unwrap();
        let other = History::open(&dir.path().join("transclip.db")).unwrap();
        let mark = other.saved(first).unwrap().unwrap().mark;
        other.delete(&mark).unwrap();
        let second = put(&other, "def456UVW_1", "Arches", "stone");
        assert_ne!(first, second);
        history.delete(&open.mark).unwrap();
        history.choose(&open.mark).unwrap();
        assert_eq!(found(&other, "stone"), ["Arches"]);
        assert_eq!(history.count().unwrap(), 1);
        // Even with the number it had.
        let same_number = Mark {
            id: second,
            ..open.mark
        };
        history.delete(&same_number).unwrap();
        assert_eq!(found(&history, "stone"), ["Arches"]);
        assert_eq!(history.count().unwrap(), 1);
        let newest = put(&history, "def456UVW_1", "Arches again", "stone");
        history.choose(&same_number).unwrap();
        assert_eq!(history.copies(&yt("def456UVW_1")).unwrap()[0].id, newest);
    }

    #[test]
    fn deleted_words_are_not_left_in_the_file() {
        let (dir, history) = new();
        let words = "Xylophonic quagmire, zephyrous.";
        for i in 0..20 {
            let id = format!("video{i:06}");
            put(
                &history,
                &id,
                &format!("Bridge {i}"),
                "the deck hangs from cables",
            );
        }
        let id = put(&history, "abc123XYZ_0", "Wombatish title", words);
        put(&history, "def456UVW_1", "Arches", "stone");
        let holds = || {
            let mut all = Vec::new();
            for file in std::fs::read_dir(dir.path()).unwrap() {
                all.extend(std::fs::read(file.unwrap().path()).unwrap());
            }
            let all = all.to_ascii_lowercase();
            let has = |word: &str| all.windows(word.len()).any(|w| w == word.as_bytes());
            // Index entries leave out what they share with the one before.
            [
                "xylophonic",
                "ylophonic",
                "quagmire",
                "uagmire",
                "wombatish",
                "ombatish",
            ]
            .into_iter()
            .filter(|word| has(word))
            .collect::<Vec<_>>()
        };
        assert!(!holds().is_empty());
        let mark = history.saved(id).unwrap().unwrap().mark;
        history.delete(&mark).unwrap();
        // While it's open, and once it's closed.
        assert_eq!(holds(), [""; 0]);
        assert_eq!(found(&history, "cables").len(), 20);
        drop(history);
        assert_eq!(holds(), [""; 0]);
    }

    #[test]
    fn deleting_them_all_leaves_none_of_their_words() {
        let (dir, history) = new();
        for i in 0..20 {
            let id = format!("video{i:06}");
            put(
                &history,
                &id,
                &format!("Bridge {i}"),
                "Xylophonic quagmire.",
            );
        }
        put(
            &history,
            "abc123XYZ_0",
            "Wombatish title",
            "zephyrous cables",
        );
        let holds = || {
            let mut all = Vec::new();
            for file in std::fs::read_dir(dir.path()).unwrap() {
                all.extend(std::fs::read(file.unwrap().path()).unwrap());
            }
            let all = all.to_ascii_lowercase();
            let has = |word: &str| all.windows(word.len()).any(|w| w == word.as_bytes());
            [
                "xylophonic",
                "ylophonic",
                "quagmire",
                "wombatish",
                "zephyrous",
            ]
            .into_iter()
            .filter(|word| has(word))
            .collect::<Vec<_>>()
        };
        assert!(!holds().is_empty());
        let (n, last) = history.kept_so_far().unwrap();
        assert_eq!(n, 21);
        // One kept after it was asked isn't one of them.
        put(&history, "def456UVW_1", "Arches", "stone");
        assert!(history.delete_up_to(&last.unwrap(), None).unwrap());
        assert_eq!(history.count().unwrap(), 1);
        assert_eq!(found(&history, "cables"), [""; 0]);
        assert_eq!(found(&history, "stone"), ["Arches"]);
        assert_eq!(holds(), [""; 0]);
        drop(history);
        assert_eq!(holds(), [""; 0]);
    }

    /// A No not yet written down is written down with them, so that nothing's
    /// kept in between: unless something's been said since.
    #[test]
    fn deleting_them_writes_down_a_late_no_with_them() {
        let (_dir, history) = new();
        put(&history, "abc123XYZ_0", "Bridges", "cables");
        let (_, last) = history.kept_so_far().unwrap();
        let late = Late {
            at: NOW + 1,
            seen: history.said_when().unwrap(),
        };
        assert!(history.delete_up_to(&last.unwrap(), Some(&late)).unwrap());
        assert!(!history.on().unwrap());
        assert_eq!(history.count().unwrap(), 0);
        history.turn(true, NOW + 2).unwrap();
        put(&history, "def456UVW_1", "Arches", "stone");
        let (_, last) = history.kept_so_far().unwrap();
        // Said since: deleted all the same, but the No isn't written.
        assert!(!history.delete_up_to(&last.unwrap(), Some(&late)).unwrap());
        assert!(history.on().unwrap());
        assert_eq!(history.count().unwrap(), 0);
    }

    /// The file made again while it was asked: its numbers are another's, so
    /// nothing in it is deleted. Not on Windows, which won't delete a file
    /// that's open.
    #[cfg(unix)]
    #[test]
    fn deleting_them_deletes_nothing_in_a_file_made_since() {
        let (dir, history) = new();
        for i in 0..3 {
            put(&history, &format!("video{i:06}"), "Bridges", "cables");
        }
        let (_, last) = history.kept_so_far().unwrap();
        for file in std::fs::read_dir(dir.path()).unwrap() {
            std::fs::remove_file(file.unwrap().path()).unwrap();
        }
        let other = History::open(&dir.path().join("transclip.db")).unwrap();
        other.turn(true, NOW + 1).unwrap();
        put(&other, "def456UVW_1", "Arches", "stone");
        put(&other, "ghi789RST_2", "Piers", "concrete");
        let e = history.delete_up_to(&last.unwrap(), None).unwrap_err();
        assert!(e.to_string().contains("none were deleted"), "{e}");
        assert_eq!(other.count().unwrap(), 2);
    }

    /// One that couldn't be opened in place of a file that's gone is tried
    /// again, on reading too, so that what's said there is seen.
    #[cfg(unix)]
    #[test]
    fn a_file_that_could_not_be_made_again_is_tried_again() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, history) = new();
        put(&history, "abc123XYZ_0", "Bridges", "cables");
        for file in std::fs::read_dir(dir.path()).unwrap() {
            std::fs::remove_file(file.unwrap().path()).unwrap();
        }
        let set = |mode| {
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(mode)).unwrap()
        };
        set(0o500);
        // Someone who can write anywhere (root, on a test computer) can't try it.
        if std::fs::write(dir.path().join("probe"), "").is_ok() {
            set(0o700);
            return;
        }
        assert!(history.turn(true, NOW + 1).is_err());
        set(0o700);
        // Made, by another copy, and said yes to there.
        let other = History::open(&dir.path().join("transclip.db")).unwrap();
        other.turn(true, NOW + 2).unwrap();
        assert!(history.on().unwrap());
        put(&history, "def456UVW_1", "Arches", "stone");
        assert_eq!(found(&other, "stone"), ["Arches"]);
    }

    /// So that the one file is all there is, even if it's never closed.
    #[test]
    fn everything_is_in_the_one_file_straight_away() {
        let (dir, history) = new();
        put(&history, "abc123XYZ_0", "Bridges", "cables");
        let copied = dir.path().join("copied.db");
        std::fs::copy(dir.path().join("transclip.db"), &copied).unwrap();
        let again = History::open(&copied).unwrap();
        assert_eq!(found(&again, "cables"), ["Bridges"]);
        drop(again);
        assert_eq!(history.count().unwrap(), 1);
    }

    #[test]
    fn a_date_that_cannot_be_read_hides_only_its_own_transcript() {
        let (_dir, history) = new();
        let bad = put(&history, "abc123XYZ_0", "Bridges", "cables");
        put(&history, "def456UVW_1", "Arches", "stone");
        history
            .lock()
            .db
            .execute(
                "UPDATE transcripts SET transcribed_at = 'never' WHERE id = ?1",
                [bad],
            )
            .unwrap();
        let titles = |l: Vec<Listed>| l.into_iter().map(|l| l.title).collect::<Vec<_>>();
        assert_eq!(titles(history.all().unwrap()), ["Arches"]);
        assert_eq!(titles(history.recent(5).unwrap()), ["Arches"]);
        assert_eq!(history.copies(&yt("abc123XYZ_0")).unwrap(), []);
    }

    #[test]
    fn doing_it_again_is_the_one_to_use_even_if_the_clock_was_put_back() {
        let (_dir, history) = new();
        let old = put(&history, "abc123XYZ_0", "The old one", "cables");
        age(&history, old, "+1 day");
        let new = put(&history, "abc123XYZ_0", "The new one", "cables");
        assert_eq!(history.copies(&yt("abc123XYZ_0")).unwrap()[0].id, new);
        assert_eq!(history.recent(5).unwrap()[0].title, "The new one");
    }

    #[test]
    fn nothing_that_drives_a_terminal_comes_out_of_it() {
        let (_dir, history) = new();
        let id = put(&history, "abc123XYZ_0", "Bridges", "cables");
        let evil = "Evil\u{1b}]0;PWNED\u{7}\u{1b}[2J\u{9b}2J";
        history
            .lock()
            .db
            .execute(
                "UPDATE transcripts SET title = ?1, channel = ?1, link = ?1, language = ?1,
                   source = 'captions', body = ?2",
                params![
                    evil,
                    serde_json::to_string(&[para(0.0, evil), Block::Heading(evil.into())]).unwrap()
                ],
            )
            .unwrap();
        let saved = history.saved(id).unwrap().unwrap();
        let (_, blocks) = history.hits(&Search::Phrase("x".into()), id).unwrap();
        let Source::Captions(language) = &saved.t.source else {
            panic!("not captions");
        };
        for text in [
            saved.t.clipboard_text(false, true),
            saved.t.channel.unwrap(),
            language.clone(),
            blocks.iter().map(Block::words).collect(),
            history.all().unwrap()[0].title.clone(),
            history.copies(&yt("abc123XYZ_0")).unwrap()[0].title.clone(),
        ] {
            assert!(text.contains("Evil") || text.contains("PWNED"), "{text:?}");
            assert!(
                !text.contains(|c: char| c.is_control() && c != '\n'),
                "{text:?}"
            );
        }
    }

    /// Two copies open it, it's deleted, and the other one makes it again.
    #[cfg(unix)]
    #[test]
    fn made_again_by_another_copy_it_is_the_new_one_that_is_saved_to() {
        let (dir, history) = new();
        let path = dir.path().join("transclip.db");
        put(&history, "abc123XYZ_0", "Bridges", "cables");
        let other = History::open(&path).unwrap();
        for file in std::fs::read_dir(dir.path()).unwrap() {
            std::fs::remove_file(file.unwrap().path()).unwrap();
        }
        // A new file, which keeps nothing until it's said to.
        other.turn(true, NOW + 1).unwrap();
        put(&other, "def456UVW_1", "Arches", "stone");
        put(&history, "ghi789RST_2", "Piers", "concrete");
        let again = History::open(&path).unwrap();
        assert_eq!(again.count().unwrap(), 2);
    }

    #[test]
    fn a_very_long_search_does_not_take_long() {
        let (_dir, history) = new();
        let long = "the deck hangs from cables and the towers push it down ".repeat(2000);
        let id = put(&history, "abc123XYZ_0", "Bridges", &long);
        let started = std::time::Instant::now();
        let (search, ids) = history.search(&long).unwrap().unwrap();
        assert_eq!(ids, [id]);
        history.hits(&search, id).unwrap();
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(search.said().len() < 300);
        // Cut between letters, whatever they are.
        history.search(&"日本語の橋".repeat(500)).unwrap();
    }

    #[test]
    fn deleting_one_takes_it_out_of_the_search() {
        let (_dir, history) = new();
        let keep = put(&history, "abc123XYZ_0", "Bridges", "cables");
        let go = put(&history, "def456UVW_1", "Arches", "cables too");
        assert_eq!(found(&history, "cables").len(), 2);
        let mark = history.saved(go).unwrap().unwrap().mark;
        history.delete(&mark).unwrap();
        assert_eq!(found(&history, "cables"), ["Bridges"]);
        assert!(history.saved(go).unwrap().is_none());
        assert_eq!(history.count().unwrap(), 1);
        // Once more does no harm.
        history.delete(&mark).unwrap();
        assert!(history.saved(keep).unwrap().is_some());
        // Its words aren't left in the file for the next one to be found by.
        put(&history, "ghi789RST_2", "Piers", "nothing of the sort");
        assert_eq!(found(&history, "too"), [""; 0]);
    }

    #[test]
    /// Nothing is kept until it's been said to keep them.
    fn off_until_it_is_said_yes_to() {
        let dir = tempfile::tempdir().unwrap();
        let history = History::open(&dir.path().join("transclip.db")).unwrap();
        assert!(!history.on().unwrap());
        assert!(!history.asked().unwrap());
        let t = transcript("Bridges", Source::Parakeet, vec![para(0.0, "cables")]);
        history.save(&t, &video("abc123XYZ_0")).unwrap();
        assert_eq!(history.count().unwrap(), 0);
        history.turn(true, NOW).unwrap();
        assert!(history.on().unwrap() && history.asked().unwrap());
        history.save(&t, &video("abc123XYZ_0")).unwrap();
        assert_eq!(history.count().unwrap(), 1);
        history.turn(false, NOW + 1).unwrap();
        assert!(!history.on().unwrap() && history.asked().unwrap());
        history.save(&t, &video("def456UVW_1")).unwrap();
        assert_eq!(history.count().unwrap(), 1);
        drop(history);
        // And it's remembered.
        let again = History::open(&dir.path().join("transclip.db")).unwrap();
        assert!(!again.on().unwrap() && again.asked().unwrap());
    }

    #[test]
    fn opening_it_again_finds_what_was_there() {
        let (dir, history) = new();
        put(&history, "abc123XYZ_0", "Bridges", "cables");
        // Two at once, as when two copies of Transclip run.
        let again = History::open(&dir.path().join("transclip.db")).unwrap();
        assert_eq!(found(&again, "cables"), ["Bridges"]);
        put(&again, "def456UVW_1", "Arches", "stone");
        assert_eq!(history.count().unwrap(), 2);
        drop((history, again));
        // Nothing is left beside it.
        let left: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left, ["transclip.db"]);
    }

    fn finds(history: &History, words: &str) -> Vec<i64> {
        history
            .search(words)
            .unwrap()
            .map_or(vec![], |(_, ids)| ids)
    }

    #[test]
    fn one_in_the_bin_is_out_of_the_way_and_comes_back_as_it_was() {
        let (_dir, history) = new();
        let kept = put(&history, "def456UVW_1", "Arches", "keystones");
        let id = put(&history, "abc123XYZ_0", "Bridges", "cables and towers");
        history.set_pins(&["abc123XYZ_0".to_string()]).unwrap();
        let before = history.saved(id).unwrap().unwrap();
        history.bin(&history.mark(id).unwrap().unwrap()).unwrap();
        assert_eq!(history.count().unwrap(), 1);
        assert!(history.saved(id).unwrap().is_none());
        assert!(finds(&history, "cables").is_empty());
        assert_eq!(finds(&history, "keystones"), [kept]);
        assert!(history.pins().unwrap().is_empty());
        let binned = history.binned_of(&yt("abc123XYZ_0")).unwrap().unwrap();
        assert_eq!((binned.id, binned.title.as_str()), (id, "Bridges"));
        assert_eq!(binned.when.day, history.today().unwrap());
        assert_eq!(history.binned_of(&yt("def456UVW_1")).unwrap(), None);
        // A number that's in the bin isn't given to another.
        let next = put(&history, "abc123XYZ_0", "Bridges again", "decks");
        assert!(next > id);

        history.restore(&[id]).unwrap();
        let after = history.saved(id).unwrap().unwrap();
        assert_eq!(after.mark, before.mark);
        assert!(after.when <= before.when);
        assert_eq!(after.t.blocks, before.t.blocks);
        assert_eq!(finds(&history, "cables"), [id]);
        assert_eq!(history.pins().unwrap(), ["abc123XYZ_0"]);
        assert!(history.binned().unwrap().is_empty());
        // Neither way does anything to one that isn't there.
        history.restore(&[id, 999]).unwrap();
        history.bin_ids(&[999]).unwrap();
        assert_eq!(history.count().unwrap(), 3);
    }

    #[test]
    fn the_bin_is_cleared_when_the_time_is_up_and_not_before() {
        let (_dir, history) = new();
        let days = [40, 31, 30, 29, 0];
        let mut ids = Vec::new();
        for (i, ago) in days.into_iter().enumerate() {
            let id = put(&history, &format!("abc123XYZ_{i}"), "One", "words");
            history.bin_ids(&[id]).unwrap();
            let back = format!("-{ago} days");
            let aged = "UPDATE bin SET deleted_at =
                strftime('%Y-%m-%dT%H:%M:%SZ', deleted_at, ?2) WHERE id = ?1";
            history.lock().db.execute(aged, params![id, back]).unwrap();
            ids.push(id);
        }
        let never = Keeping {
            days: 0,
            ..Keeping::default()
        };
        assert_eq!(history.clear_out(&never).unwrap(), 0);
        assert_eq!(history.clear_out(&Keeping::default()).unwrap(), 3);
        let left: Vec<i64> = history.binned().unwrap().iter().map(|b| b.id).collect();
        assert_eq!(left, [ids[4], ids[3]]);
        let until = |day| Keeping {
            until: Some(day),
            ..never
        };
        let today = history.today().unwrap();
        assert_eq!(history.clear_out(&until(today.plus(1, 0, 0))).unwrap(), 0);
        // Not what was deleted on that day or after it: that has its thirty.
        assert_eq!(history.clear_out(&until(today)).unwrap(), 1);
        let left: Vec<i64> = history.binned().unwrap().iter().map(|b| b.id).collect();
        assert_eq!(left, [ids[4]]);
        let late = until(today.plus(0, 0, 0)).goes(today);
        assert_eq!(late, Some(today.plus(30, 0, 0)));
    }

    /// Wiped, or with all the rest: its words are nowhere in the file.
    #[test]
    fn what_leaves_the_bin_for_good_leaves_the_file() {
        for all in [false, true] {
            let (dir, history) = new();
            put(&history, "def456UVW_1", "Arches", "keystones");
            let id = put(&history, "abc123XYZ_0", "Bridges", "xylophonequartz");
            let (_, last) = history.kept_so_far().unwrap();
            history.bin_ids(&[id]).unwrap();
            if all {
                let last = last.filter(|_| false).or(history.kept_so_far().unwrap().1);
                put(&history, "ghi789RST_2", "Later", "after");
                let last_now = history.kept_so_far().unwrap().1;
                history
                    .delete_up_to(&last_now.or(last).unwrap(), None)
                    .unwrap();
            } else {
                history.wipe(&[id]).unwrap();
            }
            assert!(history.binned().unwrap().is_empty());
            drop(history);
            for file in std::fs::read_dir(dir.path()).unwrap() {
                let bytes = std::fs::read(file.unwrap().path()).unwrap();
                let has = |w: &[u8]| bytes.windows(w.len()).any(|b| b.eq_ignore_ascii_case(w));
                assert!(!has(b"xylophonequartz"), "all: {all}");
            }
        }
    }

    /// A file from 0.7.0, with nothing lost and room for a bin.
    #[test]
    fn a_file_from_before_the_bin_gets_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("transclip.db");
        let db = database::open(&path, &STEPS[..1]).unwrap();
        db.execute_batch(
            "INSERT INTO settings VALUES ('history', 'on', '2026-12-01T00:00:00Z');
             INSERT INTO transcripts (video_id, link, title, transcribed_at, source, words,
               transclip_version, body)
             VALUES ('abc123XYZ_0', 'https://youtu.be/abc123XYZ_0', 'Old', '2026-12-01T10:00:00Z',
               'captions', 1, '0.7.0', '[]');",
        )
        .unwrap();
        drop(db);
        let history = History::open(&path).unwrap();
        assert_eq!(history.count().unwrap(), 1);
        history.bin_ids(&[1]).unwrap();
        assert_eq!(history.binned().unwrap()[0].title, "Old");
        history.restore(&[1]).unwrap();
        assert_eq!(history.count().unwrap(), 1);
    }

    #[test]
    fn one_made_by_a_newer_transclip_is_left_alone() {
        let (dir, history) = new();
        let path = dir.path().join("transclip.db");
        put(&history, "abc123XYZ_0", "Bridges", "cables");
        let db = &history.lock().db;
        db.pragma_update(None, "user_version", STEPS.len() as i64 + 1)
            .unwrap();
        let Err(e) = History::open(&path) else {
            panic!("opened it");
        };
        assert_eq!(e.to_string(), "a newer version of Transclip made it");
    }

    #[test]
    fn one_made_by_a_newer_transclip_is_not_changed_at_all() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("transclip.db");
        let db = Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE newer (x); PRAGMA user_version = 99")
            .unwrap();
        drop(db);
        let before = std::fs::read(&path).unwrap();
        assert!(History::open(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        // Nor if it's made newer between being looked at and being locked.
        let mut db = Connection::open(&path).unwrap();
        let e = bring_up_to_date(&mut db).unwrap_err();
        assert_eq!(e.to_string(), "a newer version of Transclip made it");
    }

    /// As when the one chosen for the video that was done last is an old one.
    #[test]
    fn recent_goes_by_when_a_video_was_last_done() {
        let (_dir, history) = new();
        let old = put(&history, "abc123XYZ_0", "The older copy", "cables");
        age(&history, old, "-9 days");
        for i in 0..5 {
            let id = put(
                &history,
                &format!("video{i:06}"),
                &format!("Bridge {i}"),
                "x",
            );
            age(&history, id, "-2 days");
        }
        let newer = put(&history, "abc123XYZ_0", "The newer copy", "cables");
        let mark = history.saved(old).unwrap().unwrap().mark;
        history.choose(&mark).unwrap();
        let recent = history.recent(5).unwrap();
        assert_eq!(recent[0].title, "The older copy");
        assert_eq!(recent.len(), 5);
        // Another in the same second, before it.
        history
            .lock()
            .db
            .execute_batch(&format!(
                "UPDATE transcripts SET transcribed_at =
                   (SELECT transcribed_at FROM transcripts WHERE id = {newer})
                 WHERE id IN (SELECT id FROM transcripts WHERE id < {newer} AND id <> {old})"
            ))
            .unwrap();
        assert_eq!(history.recent(5).unwrap()[0].title, "The older copy");
    }

    #[test]
    fn as_many_copies_as_are_made_are_kept() {
        let (_dir, history) = new();
        for _ in 0..40 {
            put(&history, "abc123XYZ_0", "Bridges", "cables");
        }
        assert_eq!(history.count().unwrap(), 40);
    }

    /// Two copies of Transclip. An answer written down late stands only if
    /// nothing's been written down since it was given, whatever the clock says.
    #[test]
    fn an_answer_written_down_late_stands_only_over_what_was_there() {
        let (dir, history) = new();
        let other = History::open(&dir.path().join("transclip.db")).unwrap();
        let when = || -> String {
            history
                .lock()
                .db
                .query_row("SELECT changed_at FROM settings", [], |r| r.get(0))
                .unwrap()
        };
        // Given here, then said in the other at a time before it: the clock
        // was put back.
        let late = Late {
            at: NOW + 5,
            seen: history.said_when().unwrap(),
        };
        assert_eq!(late.seen.as_deref(), Some("2026-11-26T14:00:00.000Z"));
        other.turn(false, NOW + 1).unwrap();
        history.turn_unless_said_since(true, &late).unwrap();
        assert!(!history.on().unwrap());
        assert_eq!(when(), "2026-11-26T14:00:00.001Z");
        // With nothing since, it's written down, as said then.
        let late = Late {
            at: NOW + 7,
            seen: history.said_when().unwrap(),
        };
        history.turn_unless_said_since(true, &late).unwrap();
        assert!(history.on().unwrap());
        assert_eq!(when(), "2026-11-26T14:00:00.007Z");
        // Said just now, it stands, even with the clock put back.
        history.turn(false, NOW - 60_000).unwrap();
        assert!(!history.on().unwrap());
        assert_eq!(when(), "2026-11-26T13:59:00.000Z");
        // Nothing there when it was said: only if there's still nothing.
        let fresh = tempfile::tempdir().unwrap();
        let path = fresh.path().join("transclip.db");
        let (one, two) = (History::open(&path).unwrap(), History::open(&path).unwrap());
        let late = Late {
            at: NOW,
            seen: one.said_when().unwrap(),
        };
        assert_eq!(late.seen, None);
        two.turn(true, NOW - 1).unwrap();
        one.turn_unless_said_since(false, &late).unwrap();
        assert!(one.on().unwrap());
        let fresh = tempfile::tempdir().unwrap();
        let one = History::open(&fresh.path().join("transclip.db")).unwrap();
        one.turn_unless_said_since(false, &late).unwrap();
        assert!(one.asked().unwrap() && !one.on().unwrap());
    }

    /// A Yes not yet written down goes with a transcript saved: over what was
    /// there when it was said, a No too, but never over anything since.
    #[test]
    fn a_late_yes_is_saved_with_one_only_over_what_was_there() {
        let t = transcript("Bridges", Source::Parakeet, vec![para(0.0, "cables")]);
        let fresh = || {
            let dir = tempfile::tempdir().unwrap();
            let history = History::open(&dir.path().join("transclip.db")).unwrap();
            (dir, history)
        };
        // Nothing there then, or since.
        let (_dir, history) = fresh();
        let late = Late {
            at: NOW,
            seen: None,
        };
        history
            .save_saying_yes(&t, &video("abc123XYZ_0"), Some(&late))
            .unwrap();
        assert!(history.on().unwrap());
        assert_eq!(history.count().unwrap(), 1);
        // A No there then.
        let (_dir, history) = fresh();
        history.turn(false, NOW - 1).unwrap();
        let late = Late {
            at: NOW,
            seen: history.said_when().unwrap(),
        };
        history
            .save_saying_yes(&t, &video("abc123XYZ_0"), Some(&late))
            .unwrap();
        assert!(history.on().unwrap());
        assert_eq!(history.count().unwrap(), 1);
        // What was there couldn't be told, and nothing's there now.
        let (_dir, history) = fresh();
        let late = Late {
            at: NOW,
            seen: Some(String::new()),
        };
        history
            .save_saying_yes(&t, &video("abc123XYZ_0"), Some(&late))
            .unwrap();
        assert!(history.on().unwrap());
        assert_eq!(history.count().unwrap(), 1);
        // A No since, even at an earlier time: the clock was put back.
        let (_dir, history) = fresh();
        let late = Late {
            at: NOW,
            seen: None,
        };
        history.turn(false, NOW - 5).unwrap();
        history
            .save_saying_yes(&t, &video("abc123XYZ_0"), Some(&late))
            .unwrap();
        assert!(!history.on().unwrap());
        assert_eq!(history.count().unwrap(), 0);
    }

    #[test]
    fn nothing_is_saved_once_it_is_turned_off_in_another_copy() {
        let (dir, history) = new();
        assert!(history.on().unwrap());
        let other = History::open(&dir.path().join("transclip.db")).unwrap();
        other.turn(false, NOW).unwrap();
        let t = transcript("Bridges", Source::Parakeet, vec![para(0.0, "cables")]);
        history.save(&t, &video("abc123XYZ_0")).unwrap();
        assert_eq!(history.count().unwrap(), 0);
    }

    /// Something reading it holds up the wiping, which is finished later.
    #[test]
    fn wiping_that_was_held_up_is_finished_on_closing() {
        let (dir, history) = new();
        let path = dir.path().join("transclip.db");
        let id = put(&history, "abc123XYZ_0", "Bridges", "Xylophonic quagmire.");
        let holds = || {
            std::fs::read_dir(dir.path()).unwrap().any(|f| {
                let all = std::fs::read(f.unwrap().path())
                    .unwrap()
                    .to_ascii_lowercase();
                all.windows(8).any(|w| w == b"quagmire")
            })
        };
        // Another program, reading, that stays open.
        let other = Connection::open(&path).unwrap();
        other.execute_batch("BEGIN").unwrap();
        let _: i64 = other
            .query_row("SELECT count(*) FROM transcripts", [], |r| r.get(0))
            .unwrap();
        let mark = history.saved(id).unwrap().unwrap().mark;
        history.delete(&mark).unwrap();
        assert!(holds());
        other.execute_batch("ROLLBACK").unwrap();
        drop(history);
        assert!(!holds());
        drop(other);
    }

    #[test]
    fn a_damaged_file_says_so_and_is_left_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("transclip.db");
        let rubbish = "not a database ".repeat(1000);
        std::fs::write(&path, &rubbish).unwrap();
        let Err(e) = History::open(&path) else {
            panic!("opened it");
        };
        assert_eq!(e.to_string(), "its file is damaged");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), rubbish);
    }

    #[test]
    fn a_folder_that_cannot_be_made_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a file");
        std::fs::write(&file, "").unwrap();
        let Err(e) = History::open(&file.join("transclip.db")) else {
            panic!("opened it");
        };
        assert_eq!(e.to_string(), "its file can't be opened");
    }

    #[test]
    fn another_program_changing_it_does_not_lose_what_is_there() {
        let (dir, history) = new();
        put(&history, "abc123XYZ_0", "Bridges", "cables");
        let other = Connection::open(dir.path().join("transclip.db")).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        // Reading goes on, and so does opening it.
        assert_eq!(history.count().unwrap(), 1);
        let again = History::open(&dir.path().join("transclip.db")).unwrap();
        assert_eq!(again.count().unwrap(), 1);
        history.lock().db.busy_timeout(Duration::ZERO).unwrap();
        let t = transcript("Arches", Source::Parakeet, vec![para(0.0, "stone")]);
        let e = history.save(&t, &video("def456UVW_1")).unwrap_err();
        assert_eq!(e.to_string(), "another program is using it");
        other.execute_batch("ROLLBACK").unwrap();
        history.save(&t, &video("def456UVW_1")).unwrap();
        assert_eq!(history.count().unwrap(), 2);
    }

    /// Only the file deleted, by hand, with its -wal and -shm still beside it:
    /// the new one is made cleanly, with nothing from the old. Not on Windows,
    /// which won't delete a file that's open.
    #[cfg(unix)]
    #[test]
    fn deleted_on_its_own_it_is_made_again_cleanly() {
        let (dir, history) = new();
        let path = dir.path().join("transclip.db");
        put(&history, "abc123XYZ_0", "Bridges", "cables");
        // Something reading it as another is saved leaves that in the -wal.
        let reader = Connection::open(&path).unwrap();
        reader.execute_batch("BEGIN").unwrap();
        let _: i64 = reader
            .query_row("SELECT count(*) FROM transcripts", [], |r| r.get(0))
            .unwrap();
        put(&history, "ghi789RST_2", "Piers", "concrete");
        drop(reader);
        let wal = std::fs::metadata(dir.path().join("transclip.db-wal")).unwrap();
        assert!(wal.len() > 0);
        std::fs::remove_file(&path).unwrap();
        history.turn(true, NOW + 1).unwrap();
        // Another copy sees it straight away.
        assert!(History::open(&path).unwrap().on().unwrap());
        put(&history, "def456UVW_1", "Arches", "stone");
        drop(history);
        let again = History::open(&path).unwrap();
        assert_eq!(found(&again, "stone"), ["Arches"]);
        assert_eq!(found(&again, "cables"), [""; 0]);
        assert_eq!(found(&again, "concrete"), [""; 0]);
        assert_eq!(again.count().unwrap(), 1);
        let ok: String = again
            .lock()
            .db
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))
            .unwrap();
        assert_eq!(ok, "ok");
    }

    /// Not on Windows, which won't delete a file that's open.
    #[cfg(unix)]
    #[test]
    fn deleted_while_it_is_open_it_is_made_again() {
        let (dir, history) = new();
        put(&history, "abc123XYZ_0", "Bridges", "cables");
        for file in std::fs::read_dir(dir.path()).unwrap() {
            std::fs::remove_file(file.unwrap().path()).unwrap();
        }
        // A new file, which keeps nothing until it's said to.
        let t = transcript("Arches", Source::Parakeet, vec![para(0.0, "stone")]);
        history.save(&t, &video("def456UVW_1")).unwrap();
        assert_eq!(history.count().unwrap(), 0);
        history.turn(true, NOW + 1).unwrap();
        put(&history, "def456UVW_1", "Arches", "stone");
        let again = History::open(&dir.path().join("transclip.db")).unwrap();
        assert_eq!(found(&again, "stone"), ["Arches"]);
        assert_eq!(again.count().unwrap(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn only_this_user_can_read_it() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, history) = new();
        put(&history, "abc123XYZ_0", "Bridges", "cables");
        let mut looked = 0;
        for file in std::fs::read_dir(dir.path()).unwrap() {
            let file = file.unwrap();
            let mode = file.metadata().unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "{:?}", file.file_name());
            looked += 1;
        }
        // The two files SQLite keeps beside it too.
        assert_eq!(looked, 3);
        // And one that was there already, whatever it was before.
        drop(history);
        let path = dir.path().join("transclip.db");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let history = History::open(&path).unwrap();
        assert_eq!(found(&history, "cables"), ["Bridges"]);
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[cfg(unix)]
    #[test]
    fn one_that_cannot_be_changed_can_still_be_read() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, history) = new();
        put(&history, "abc123XYZ_0", "Bridges", "cables");
        drop(history);
        let path = dir.path().join("transclip.db");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o400)).unwrap();
        // The runners' own user can write anything.
        if std::fs::OpenOptions::new().write(true).open(&path).is_ok() {
            return;
        }
        let history = History::open(&path).unwrap();
        assert_eq!(found(&history, "cables"), ["Bridges"]);
        let t = transcript("Arches", Source::Parakeet, vec![para(0.0, "stone")]);
        let e = history.save(&t, &video("def456UVW_1")).unwrap_err();
        assert_eq!(e.to_string(), "its file can't be changed");
    }

    /// Every transcript in a big history is listed and searched quickly.
    #[test]
    fn a_thousand_transcripts_do_not_take_long() {
        let (_dir, history) = new();
        let long = "the deck hangs from cables and the towers push it down ".repeat(200);
        let started = std::time::Instant::now();
        for i in 0..1000 {
            let id = format!("video{i:06}");
            let t = transcript(
                &format!("Bridge {i}"),
                Source::Parakeet,
                vec![para(0.0, &long)],
            );
            history.save(&t, &video(&id)).unwrap();
        }
        println!("saving: {:?}", started.elapsed());
        let started = std::time::Instant::now();
        assert_eq!(history.all().unwrap().len(), 1000);
        assert_eq!(history.recent(5).unwrap().len(), 5);
        println!("listing: {:?}", started.elapsed());
        let started = std::time::Instant::now();
        for typed in ["c", "ca", "cables", "from cables", "t"] {
            let (search, ids) = history.search(typed).unwrap().unwrap();
            assert_eq!(ids.len(), 1000, "{typed}");
            history.hits(&search, ids[0]).unwrap();
        }
        println!("searching: {:?}", started.elapsed());
        assert!(started.elapsed() < Duration::from_secs(20));
        let started = std::time::Instant::now();
        let id = history.all().unwrap()[0].id;
        let mark = history.saved(id).unwrap().unwrap().mark;
        history.delete(&mark).unwrap();
        println!("deleting: {:?}", started.elapsed());
        assert!(started.elapsed() < Duration::from_secs(20));
        // Half of them at once, as History and tidying up do.
        let started = std::time::Instant::now();
        let half: Vec<i64> = history
            .all()
            .unwrap()
            .iter()
            .step_by(2)
            .map(|l| l.id)
            .collect();
        history.delete_ids(&half).unwrap();
        println!("deleting {}: {:?}", half.len(), started.elapsed());
        assert!(started.elapsed() < Duration::from_secs(20));
        assert_eq!(history.count().unwrap(), 999 - half.len());
    }

    /// When each word is said is kept for as long as the transcript is, in the
    /// bin as well, and no longer.
    #[test]
    fn when_each_word_is_said_stays_with_its_transcript() {
        let (_dir, history) = new();
        history.turn(true, 1).unwrap();
        let id = VideoKey::file("a");
        let mut t = transcript("Beach day", Source::Parakeet, vec![para(0.0, "Is it on?")]);
        t.spoken =
            Spoken::read(r#"{"people":[],"words":[["Is",50,70],["it",80,90],["on?",90,99]]}"#);
        assert_eq!(t.spoken.words.len(), 3);
        history.save(&t, &elsewhere(id.clone(), "/a.mp4")).unwrap();
        let number = history.copies(&id).unwrap()[0].id;
        let read = || history.saved(number).unwrap().map(|s| s.t.spoken);
        assert_eq!(read(), Some(t.spoken.clone()));
        let kept = || -> i64 {
            let sql = "SELECT count(*) FROM spoken";
            history.lock().db.query_row(sql, [], |r| r.get(0)).unwrap()
        };
        history.bin_ids(&[number]).unwrap();
        assert_eq!(kept(), 1);
        history.restore(&[number]).unwrap();
        assert_eq!(read(), Some(t.spoken.clone()));
        history.bin_ids(&[number]).unwrap();
        history.wipe(&[number]).unwrap();
        assert_eq!(kept(), 0);
        history.save(&t, &elsewhere(id.clone(), "/a.mp4")).unwrap();
        let number = history.copies(&id).unwrap()[0].id;
        history.delete_ids(&[number]).unwrap();
        assert_eq!(kept(), 0);
        // One that hasn't any is as before.
        t.spoken = Spoken::default();
        history.save(&t, &elsewhere(id, "/a.mp4")).unwrap();
        assert_eq!(kept(), 0);
    }

    #[test]
    fn a_new_name_is_searched_for_and_the_words_still_found() {
        let (_dir, history) = new();
        history.turn(true, 1).unwrap();
        let id = VideoKey::file("a");
        let t = transcript(
            "Beach day",
            Source::Parakeet,
            vec![para(0.0, "A crab ran off")],
        );
        history.save(&t, &elsewhere(id.clone(), "/a.mp4")).unwrap();
        history.rename(&id, "Another", "Not this").unwrap();
        assert_eq!(history.copies(&id).unwrap()[0].title, "Beach day");
        history.rename(&id, "Beach day", "Summer 2026").unwrap();
        assert_eq!(history.copies(&id).unwrap()[0].title, "Summer 2026");
        let found = |words: &str| history.search(words).unwrap().unwrap().1.len();
        assert_eq!((found("summer"), found("crab"), found("beach")), (1, 1, 0));
    }

    /// All of it is meant, whichever was made last.
    #[test]
    fn deleting_all_of_it_leaves_nothing_in_the_bin() {
        let (_dir, history) = new();
        history.turn(true, 1).unwrap();
        for name in ["a", "b"] {
            let t = transcript(name, Source::Parakeet, vec![para(0.0, "Private")]);
            history
                .save(&t, &elsewhere(VideoKey::file(name), "/a.mp4"))
                .unwrap();
        }
        let last = history.copies(&VideoKey::file("b")).unwrap()[0].id;
        history.bin_ids(&[last]).unwrap();
        let (n, all) = history.kept_so_far().unwrap();
        assert_eq!(n, 1);
        history.delete_up_to(&all.unwrap(), None).unwrap();
        assert_eq!(history.kept_so_far().unwrap().0, 0);
        assert!(history.binned().unwrap().is_empty());
    }
}
