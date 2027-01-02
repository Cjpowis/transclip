//! Audio and videos that are kept: ones saved from links, and a person's own.
//! What's known of each is in a file of its own beside the history. The files
//! themselves are in Transclip's folder, or, for a person's own, where they
//! were: those are never moved, changed or deleted.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::database::{self, Result, Trouble};
use crate::dates::{Day, When};
use crate::history::{Keeping, VideoKey};
use crate::platform::{Platform, Site};
use crate::text;

/// What each version adds, in order (see `database::bring_up_to_date`).
const STEPS: [&str; 4] = [
    "
CREATE TABLE media (
  id            INTEGER PRIMARY KEY AUTOINCREMENT,
  kind          TEXT NOT NULL CHECK (kind IN ('audio', 'video')),
  -- What History knows the video by, for its transcript.
  video_id      TEXT NOT NULL,
  title         TEXT NOT NULL,
  -- A channel, page or podcast; or the person's own video that audio is from.
  whose         TEXT,
  -- None for a person's own.
  link          TEXT,
  published     TEXT,
  path          TEXT NOT NULL,
  -- In Transclip's folder, so it's Transclip's to delete.
  kept          INTEGER NOT NULL,
  -- Where a copy of a person's own came from.
  imported_from TEXT,
  length        REAL,
  bytes         INTEGER NOT NULL,
  picture       TEXT,
  sound         TEXT,
  filmed        TEXT,
  description   TEXT,
  added_at      TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
  -- In the bin since then.
  deleted_at    TEXT
);
CREATE INDEX media_video ON media(video_id);
-- Each folder that Transclip has kept files in. Nothing outside them is deleted.
CREATE TABLE folders (path TEXT PRIMARY KEY);
",
    "
-- What each joined one is made from, by what History knows them by.
CREATE TABLE joins (
  whole  TEXT NOT NULL,
  -- From 1, in the order they're joined in.
  n      INTEGER NOT NULL,
  part   TEXT NOT NULL,
  title  TEXT NOT NULL,
  length REAL,
  video  INTEGER NOT NULL,
  PRIMARY KEY (whole, n)
);
CREATE INDEX joins_part ON joins(part);
",
    "
-- Files that nothing was said in, by what listened to each.
CREATE TABLE silent (
  video_id TEXT NOT NULL,
  model    TEXT NOT NULL,
  PRIMARY KEY (video_id, model)
);
",
    "
-- The folder that what's made of a person's own files is in: one for each
-- that's joined, or file that something's made from, by what it's called.
CREATE TABLE homes (
  video_id TEXT NOT NULL,
  name     TEXT NOT NULL,
  path     TEXT NOT NULL,
  PRIMARY KEY (video_id, name)
);
",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Audio,
    Video,
}

impl Kind {
    pub fn word(self) -> &'static str {
        match self {
            Kind::Audio => "audio",
            Kind::Video => "video",
        }
    }
}

/// What's known of one, before it's in the library.
#[derive(Clone, Debug, PartialEq)]
pub struct Media {
    pub kind: Kind,
    pub video_id: String,
    pub title: String,
    pub whose: Option<String>,
    pub link: Option<String>,
    pub published: Option<String>,
    pub path: PathBuf,
    pub kept: bool,
    pub imported_from: Option<String>,
    pub length: Option<f64>,
    pub bytes: u64,
    pub picture: Option<String>,
    pub sound: Option<String>,
    pub filmed: Option<String>,
    pub description: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: i64,
    pub added: When,
    /// When it was deleted, if it's in the bin.
    pub deleted: Option<When>,
    pub media: Media,
}

/// What there was when the list of a person's own files was cleared: the last
/// number, and the last time.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cleared {
    id: i64,
    at: String,
}

impl Cleared {
    /// How it's written down.
    pub fn written(&self) -> String {
        format!("{} {}", self.id, self.at)
    }

    pub fn read(written: &str) -> Option<Cleared> {
        let (id, at) = written.split_once(' ')?;
        Some(Cleared {
            id: id.parse().ok()?,
            at: at.to_string(),
        })
    }
}

impl Item {
    /// A person's own, not from a site.
    pub fn own(&self) -> bool {
        self.media.link.is_none()
    }

    /// Where it's from, for its mark.
    pub fn site(&self) -> Option<Site> {
        let link = self.media.link.as_deref()?;
        let host = link.split("://").nth(1)?.split(['/', ':', '?']).next()?;
        let host = host.to_ascii_lowercase();
        Platform::from_host(&host).map(Site::Known)
    }

    /// Whether the file's still where it was.
    pub fn there(&self) -> bool {
        self.media.path.is_file()
    }
}

#[cfg(test)]
impl Media {
    /// For other pages' tests.
    pub fn known(kind: Kind, title: &str, length: f64) -> Media {
        Media {
            kind,
            video_id: "file a".into(),
            title: title.into(),
            whose: None,
            link: None,
            published: None,
            path: PathBuf::from("/gone").join(title),
            kept: true,
            imported_from: None,
            length: Some(length),
            bytes: 1_000_000,
            picture: None,
            sound: None,
            filmed: None,
            description: None,
        }
    }
}

/// Something that another's been joined from.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    /// What History knows it by.
    pub key: String,
    pub title: String,
    pub length: Option<f64>,
    pub video: bool,
}

pub struct Library {
    db: Mutex<Connection>,
    /// Where its file goes, until there's something to put in it: it isn't made
    /// just to find it empty.
    to_make: Mutex<Option<PathBuf>>,
}

const COLUMNS: &str = "id, kind, video_id, title, whose, link, published, path, kept,
  imported_from, length, bytes, picture, sound, filmed, description,
  strftime('%Y-%m-%d %H:%M', added_at, 'localtime'),
  strftime('%Y-%m-%d %H:%M', deleted_at, 'localtime')";

impl Library {
    pub fn open(path: &Path) -> Result<Library> {
        Ok(Library {
            db: Mutex::new(database::open(path, &STEPS)?),
            to_make: Mutex::new(None),
        })
    }

    /// The one kept on this computer.
    pub fn here() -> Result<Library> {
        let dir = crate::transcribe::app_dir().map_err(|e| Trouble(e.to_string()))?;
        Library::at(dir.join("library.db"))
    }

    /// The one at `path`, which is made once it's written to.
    fn at(path: PathBuf) -> Result<Library> {
        // If that can't be told, opening it says why.
        if path.try_exists().unwrap_or(true) {
            return Library::open(&path);
        }
        Ok(Library {
            db: Mutex::new(database::in_memory(&STEPS)?),
            to_make: Mutex::new(Some(path)),
        })
    }

    fn lock_to_write(&self) -> Result<MutexGuard<'_, Connection>> {
        let mut to_make = self.to_make.lock().unwrap_or_else(PoisonError::into_inner);
        let mut db = self.db.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(path) = &*to_make {
            *db = database::open(path, &STEPS)?;
            *to_make = None;
        }
        Ok(db)
    }

    fn lock(&self) -> MutexGuard<'_, Connection> {
        let mut to_make = self.to_make.lock().unwrap_or_else(PoisonError::into_inner);
        let mut db = self.db.lock().unwrap_or_else(PoisonError::into_inner);
        // It's been made since, by another page.
        if let Some(path) = &*to_make
            && path.exists()
            && let Ok(there) = database::open(path, &STEPS)
        {
            *db = there;
            *to_make = None;
        }
        db
    }

    /// Files are going to be kept in `folder`, so they can be deleted from it.
    pub fn keeps_in(&self, folder: &Path) -> Result<()> {
        if let Some(folder) = folder.to_str() {
            self.lock_to_write()?
                .execute("INSERT OR IGNORE INTO folders VALUES (?1)", [folder])?;
        }
        Ok(())
    }

    /// The folder that what's made of this is in, if there's been one.
    pub fn home(&self, video_id: &str, name: &str) -> Result<Option<PathBuf>> {
        let sql = "SELECT path FROM homes WHERE video_id = ?1 AND name = ?2";
        let found = self.lock().query_row(sql, [video_id, name], |r| {
            Ok(PathBuf::from(r.get::<_, String>(0)?))
        });
        Ok(found.optional()?)
    }

    pub fn set_home(&self, video_id: &str, name: &str, folder: &Path) -> Result<()> {
        let folder = folder
            .to_str()
            .ok_or_else(|| Trouble("its name can't be written down".into()))?;
        self.lock_to_write()?.execute(
            "INSERT OR REPLACE INTO homes VALUES (?1, ?2, ?3)",
            [video_id, name, folder],
        )?;
        Ok(())
    }

    /// Something that's been joined is called something else, and its files are
    /// where they are now: each by its number, and its folder.
    pub fn rename(
        &self,
        video_id: &str,
        (was, now): (&str, &str),
        files: &[(i64, PathBuf)],
        home: Option<&Path>,
    ) -> Result<()> {
        let words = |path: &Path| path.to_str().map(str::to_string);
        let mut db = self.lock_to_write()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        for (id, path) in files {
            tx.execute(
                "UPDATE media SET path = ?2, title = ?3 WHERE id = ?1",
                params![id, words(path), now],
            )?;
        }
        tx.execute(
            "UPDATE joins SET title = ?2 WHERE part = ?1 AND title = ?3",
            [video_id, now, was],
        )?;
        tx.execute(
            "DELETE FROM homes WHERE video_id = ?1 AND name IN (?2, ?3)",
            [video_id, was, now],
        )?;
        if let Some(home) = home {
            tx.execute(
                "INSERT INTO homes VALUES (?1, ?2, ?3)",
                params![video_id, now, words(home)],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    fn folders(&self) -> Result<Vec<PathBuf>> {
        let db = self.lock();
        let mut query = db.prepare("SELECT path FROM folders")?;
        let rows = query.query_map([], |r| Ok(PathBuf::from(r.get::<_, String>(0)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Put one in. The same file again takes the place of what was known of it,
    /// and comes out of the bin.
    pub fn add(&self, m: &Media) -> Result<i64> {
        let path = m
            .path
            .to_str()
            .ok_or_else(|| Trouble("its name can't be written down".into()))?;
        let mut db = self.lock_to_write()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        // What Transclip kept there is known already, and where it's from. A
        // person's file isn't put over that.
        let kept: Option<i64> = tx
            .query_row(
                "SELECT id FROM media WHERE path = ?1 AND kind = ?2 AND kept AND deleted_at IS NULL",
                params![path, m.kind.word()],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = kept.filter(|_| !m.kept) {
            return Ok(id);
        }
        tx.execute(
            "DELETE FROM media WHERE path = ?1 AND kind = ?2",
            params![path, m.kind.word()],
        )?;
        tx.execute(
            "INSERT INTO media (kind, video_id, title, whose, link, published, path, kept,
               imported_from, length, bytes, picture, sound, filmed, description)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            params![
                m.kind.word(),
                m.video_id,
                m.title,
                m.whose,
                m.link,
                m.published,
                path,
                m.kept,
                m.imported_from,
                m.length,
                i64::try_from(m.bytes).unwrap_or(i64::MAX),
                m.picture,
                m.sound,
                m.filmed,
                m.description,
            ],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(id)
    }

    /// All of a kind that aren't in the bin, the last added first.
    pub fn list(&self, kind: Kind) -> Result<Vec<Item>> {
        self.some("kind = ?1 AND deleted_at IS NULL", kind.word())
    }

    /// What's in the bin, the last deleted first.
    pub fn binned(&self) -> Result<Vec<Item>> {
        self.some("deleted_at IS NOT NULL AND ?1 = ''", "")
    }

    /// A person's own, or made from theirs, the last ones added first: those
    /// since `cleared`, if the list of them has been.
    pub fn yours(&self, most: usize, cleared: Option<&Cleared>) -> Result<Vec<Item>> {
        let (id, at) = cleared.map_or((-1, ""), |c| (c.id, c.at.as_str()));
        // By either: in a library that's been made again the numbers start again,
        // and a clock can be put back.
        let since = format!("(id > {id} OR added_at > ?1)");
        let mut all = self.some(
            &format!("link IS NULL AND deleted_at IS NULL AND {since}"),
            at,
        )?;
        all.truncate(most);
        Ok(all)
    }

    /// Where the list of those is cleared up to, if it is now.
    pub fn cleared(&self) -> Result<Cleared> {
        let sql = "SELECT COALESCE(max(id), 0), COALESCE(max(added_at), '') FROM media";
        let cleared = |r: &rusqlite::Row| {
            Ok(Cleared {
                id: r.get(0)?,
                at: r.get(1)?,
            })
        };
        Ok(self.lock().query_row(sql, [], cleared)?)
    }

    /// One that was there when the list was cleared has been used again, so it's
    /// as if it had been added now: after that, whatever the clock says.
    pub fn used_again(&self, id: i64, cleared: &Cleared) -> Result<()> {
        self.lock_to_write()?.execute(
            "UPDATE media SET added_at = max(
               strftime('%Y-%m-%dT%H:%M:%SZ', 'now'),
               COALESCE(strftime('%Y-%m-%dT%H:%M:%SZ', ?3, '+1 second'), ''))
             WHERE id = ?1 AND id <= ?2 AND added_at <= ?3",
            params![id, cleared.id, cleared.at],
        )?;
        Ok(())
    }

    /// Those of a video that aren't in the bin.
    pub fn of_video(&self, video_id: &str) -> Result<Vec<Item>> {
        self.some("video_id = ?1 AND deleted_at IS NULL", video_id)
    }

    /// The same, with those that are.
    pub fn all_of_video(&self, video_id: &str) -> Result<Vec<Item>> {
        self.some("video_id = ?1", video_id)
    }

    /// Whether it's on a drive that isn't here just now.
    pub fn is_out(&self, path: &Path) -> Result<bool> {
        Ok(away(path, &self.folders()?))
    }

    pub fn one(&self, id: i64) -> Result<Option<Item>> {
        let sql = format!("SELECT {COLUMNS} FROM media WHERE id = ?1");
        Ok(self
            .lock()
            .query_row(&sql, [id], read)
            .optional()?
            .flatten())
    }

    fn some(&self, which: &str, with: &str) -> Result<Vec<Item>> {
        let db = self.lock();
        let mut query = db.prepare(&format!(
            "SELECT {COLUMNS} FROM media WHERE {which}
             ORDER BY COALESCE(deleted_at, added_at) DESC, id DESC"
        ))?;
        let rows = query.query_map([with], read)?;
        Ok(rows
            .filter_map(|row| row.transpose())
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Delete one: what Transclip saved goes in the bin, with its file left
    /// alone until it's wiped. A person's own only comes off the list. Whether
    /// it's in the bin.
    pub fn delete(&self, id: i64) -> Result<bool> {
        let db = self.lock();
        let binned = db.execute(
            "UPDATE media SET deleted_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
             WHERE id = ?1 AND kept <> 0",
            [id],
        )?;
        if binned == 0 {
            db.execute("DELETE FROM media WHERE id = ?1 AND kept = 0", [id])?;
        }
        Ok(binned > 0)
    }

    pub fn restore(&self, id: i64) -> Result<()> {
        self.lock()
            .execute("UPDATE media SET deleted_at = NULL WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Delete one that's in the bin for good, and its file, if it's one that
    /// Transclip put in a folder of its own. If the file can't be deleted it stays.
    pub fn wipe(&self, id: i64) -> Result<()> {
        let Some(item) = self.one(id)?.filter(|i| i.deleted.is_some()) else {
            return Ok(());
        };
        let folders = self.folders()?;
        if item.media.kept && away(&item.media.path, &folders) {
            return Err(Trouble("the drive it's on isn't here just now".into()));
        }
        if item.media.kept && folders.iter().any(|f| ours(&item.media.path, f)) {
            match std::fs::remove_file(&item.media.path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(Trouble(format!("the file couldn't be deleted: {e}")));
                }
                _ => {}
            }
            // Its folder too, if that was the last thing in it. One that has
            // anything else in it can't be, this way.
            if let Some(folder) = item.media.path.parent()
                && self.is_a_home(folder)
            {
                let _ = std::fs::remove_dir(folder);
            }
        }
        self.lock()
            .execute("DELETE FROM media WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Wipe those whose time is up. One that can't be doesn't stop the others.
    fn is_a_home(&self, folder: &Path) -> bool {
        let sql = "SELECT EXISTS (SELECT 1 FROM homes WHERE path = ?1)";
        let folder = folder.to_str();
        folder.is_some_and(|f| {
            self.lock()
                .query_row(sql, [f], |r| r.get(0))
                .unwrap_or(false)
        })
    }

    pub fn clear_out(&self, keeping: &Keeping, today: Day) -> Result<()> {
        let mut done = Ok(());
        for item in self.binned()? {
            let goes = item.deleted.and_then(|d| keeping.goes(d.day));
            if goes.is_some_and(|day| day <= today) {
                done = done.and(self.wipe(item.id));
            }
        }
        done
    }

    /// What there is at a place, if it isn't in the bin.
    pub fn by_path(&self, path: &Path) -> Result<Option<Item>> {
        let Some(path) = path.to_str() else {
            return Ok(None);
        };
        let found = self.some("path = ?1 AND deleted_at IS NULL", path)?;
        Ok(found.into_iter().next())
    }

    /// Nothing was said in it, by what `model` heard.
    pub fn nothing_said(&self, video_id: &str, model: &str) -> Result<()> {
        self.lock_to_write()?.execute(
            "INSERT OR IGNORE INTO silent (video_id, model) VALUES (?1, ?2)",
            [video_id, model],
        )?;
        Ok(())
    }

    /// The models that heard nothing said in it.
    pub fn silent(&self, video_id: &str) -> Result<Vec<String>> {
        let db = self.lock();
        let mut query = db.prepare("SELECT model FROM silent WHERE video_id = ?1")?;
        let rows = query.query_map([video_id], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// What `whole` is made from, in place of anything said of it before.
    pub fn join(&self, whole: &str, parts: &[Part]) -> Result<()> {
        let mut db = self.lock_to_write()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute("DELETE FROM joins WHERE whole = ?1", [whole])?;
        for (n, p) in (1_i64..).zip(parts) {
            tx.execute(
                "INSERT INTO joins (whole, n, part, title, length, video)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![whole, n, p.key, p.title, p.length, p.video],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// What it's made from, in order; nothing, if it isn't joined.
    /// What's been joined, by its name and what History knows it by.
    pub fn joined(&self) -> Result<Vec<(String, VideoKey)>> {
        let db = self.lock();
        let mut query = db.prepare(
            "SELECT DISTINCT title, video_id FROM media
             WHERE deleted_at IS NULL AND video_id IN (SELECT whole FROM joins)",
        )?;
        let read = |r: &Row| Ok((r.get(0)?, VideoKey::kept_as(&r.get::<_, String>(1)?)));
        let rows = query.query_map([], read)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn made_from(&self, whole: &str) -> Result<Vec<Part>> {
        let db = self.lock();
        let mut query =
            db.prepare("SELECT part, title, length, video FROM joins WHERE whole = ?1 ORDER BY n")?;
        let rows = query.query_map([whole], |r| {
            Ok(Part {
                key: r.get(0)?,
                title: text::strip_controls(&r.get::<_, String>(1)?),
                length: r.get(2)?,
                video: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Those that it's been joined into.
    pub fn part_of(&self, part: &str) -> Result<Vec<String>> {
        let db = self.lock();
        let mut query =
            db.prepare("SELECT DISTINCT whole FROM joins WHERE part = ?1 ORDER BY whole")?;
        let rows = query.query_map([part], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Forget what's known of joined ones that have gone altogether: that
    /// aren't here, in the bin or out of it, and that `there` doesn't know.
    pub fn forget_joins(&self, there: impl Fn(&str) -> bool) -> Result<()> {
        let gone: Vec<String> = {
            let db = self.lock();
            let mut query = db.prepare(
                "SELECT DISTINCT whole FROM joins
                 WHERE whole NOT IN (SELECT video_id FROM media)",
            )?;
            let rows = query.query_map([], |r| r.get(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for whole in gone.iter().filter(|w| !there(w)) {
            self.lock_to_write()?
                .execute("DELETE FROM joins WHERE whole = ?1", [whole])?;
        }
        Ok(())
    }

    /// How much room what Transclip saved takes up, the bin's as well.
    pub fn bytes(&self) -> Result<u64> {
        let sum: i64 = self.lock().query_row(
            "SELECT COALESCE(sum(bytes), 0) FROM media WHERE kept <> 0",
            [],
            |r| r.get(0),
        )?;
        Ok(sum.max(0) as u64)
    }
}

/// Whether the drive a file's on isn't here: it's not that somebody has deleted
/// the file, so it isn't forgotten. `folders`: those that files are kept in.
fn away(path: &Path, folders: &[PathBuf]) -> bool {
    let of = folders.iter().filter(|f| path.starts_with(f));
    // The one it's in, if they're one inside another.
    let folder = of.max_by_key(|f| f.components().count());
    let Some(folder) = folder.map(PathBuf::as_path).or_else(|| path.parent()) else {
        return false;
    };
    let drives = ["/Volumes", "/media", "/mnt"].map(Path::new);
    !folder.exists()
        && folder
            .parent()
            .is_none_or(|p| !p.exists() || drives.contains(&p))
}

/// The folders in Transclip's that it puts files in, however far down. The
/// first two are from when there was one for each kind.
pub const PLACES: [&str; 5] = ["Audio", "Video", "Videos", JOINED, FROM_FILES];
pub const JOINED: &str = "Joined";
pub const FROM_FILES: &str = "From my files";

/// Whether a file is in one of those, and really there: not by a link, or a path
/// that goes up and out. Only those are ever deleted.
fn ours(path: &Path, folder: &Path) -> bool {
    let Some((dir, folder)) = path
        .parent()
        .and_then(|d| d.canonicalize().ok())
        .zip(folder.canonicalize().ok())
    else {
        return false;
    };
    let plain = std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file());
    let inside = dir.strip_prefix(&folder).ok();
    let place = inside.and_then(|inside| inside.components().next());
    // Whatever its capitals, as a Mac's disk doesn't tell them apart.
    let place = place.and_then(|p| p.as_os_str().to_str());
    plain && place.is_some_and(|p| PLACES.iter().any(|place| place.eq_ignore_ascii_case(p)))
}

fn read(r: &Row) -> rusqlite::Result<Option<Item>> {
    let clean = |i| {
        Ok::<_, rusqlite::Error>(
            r.get::<_, Option<String>>(i)?
                .map(|s| text::strip_controls(&s)),
        )
    };
    let when = |i| {
        Ok::<_, rusqlite::Error>(
            r.get::<_, Option<String>>(i)?
                .as_deref()
                .and_then(When::read),
        )
    };
    let Some(added) = when(16)? else {
        return Ok(None);
    };
    Ok(Some(Item {
        id: r.get(0)?,
        added,
        deleted: when(17)?,
        media: Media {
            kind: match r.get::<_, String>(1)?.as_str() {
                "audio" => Kind::Audio,
                _ => Kind::Video,
            },
            video_id: r.get(2)?,
            title: clean(3)?.unwrap_or_default(),
            whose: clean(4)?,
            link: clean(5)?,
            published: clean(6)?,
            path: PathBuf::from(r.get::<_, String>(7)?),
            kept: r.get(8)?,
            imported_from: clean(9)?,
            length: r.get(10)?,
            bytes: r.get::<_, i64>(11)?.max(0) as u64,
            picture: clean(12)?,
            sound: clean(13)?,
            filmed: clean(14)?,
            description: r.get(15)?,
        },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new() -> (tempfile::TempDir, Library, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Transclip");
        for kind in ["audio", "video"] {
            std::fs::create_dir_all(folder.join(kind)).unwrap();
        }
        let library = Library::open(&dir.path().join("library.db")).unwrap();
        library.keeps_in(&folder).unwrap();
        (dir, library, folder)
    }

    fn media(kind: Kind, path: PathBuf, kept: bool) -> Media {
        std::fs::write(&path, "sound").unwrap();
        Media {
            kind,
            video_id: "abc123XYZ_0".into(),
            title: "Beach day".into(),
            whose: Some("Channel name".into()),
            link: kept.then(|| "https://www.youtube.com/watch?v=abc123XYZ_0".into()),
            published: None,
            path,
            kept,
            imported_from: None,
            length: Some(842.0),
            bytes: 5,
            picture: None,
            sound: Some("Opus stereo, 48 kHz".into()),
            filmed: None,
            description: Some("About it.\nMore.".into()),
        }
    }

    /// Cleared, the list of a person's own is only of those since. Nothing's
    /// deleted, and it's the same however it's been written down.
    #[test]
    fn those_that_were_cleared_are_not_listed_and_still_there() {
        let (dir, library, _folder) = new();
        let mine = |name: &str| {
            let mut one = media(Kind::Video, dir.path().join(name), false);
            (one.title, one.video_id) = (name.into(), format!("file {name}"));
            library.add(&one).unwrap()
        };
        let titles = |cleared: Option<&Cleared>| -> Vec<String> {
            let all = library.yours(9, cleared).unwrap();
            all.into_iter().map(|i| i.media.title).collect()
        };
        // With nothing there yet, there's nothing to leave out.
        let empty = library.cleared().unwrap();
        let (first, old) = (mine("one"), mine("two"));
        assert_eq!(titles(Some(&empty)), ["two", "one"]);
        let cleared = library.cleared().unwrap();
        let read = Cleared::read(&cleared.written()).unwrap();
        assert_eq!(read, cleared);
        assert!(titles(Some(&read)).is_empty());
        assert_eq!(titles(None), ["two", "one"]);
        assert_eq!(library.list(Kind::Video).unwrap().len(), 2);
        // One since, though this computer's clock has been put back.
        let new = mine("three");
        let at = |id: i64, when: &str| {
            let sql = "UPDATE media SET added_at = ?1 WHERE id = ?2";
            library.lock().execute(sql, (when, id)).unwrap();
        };
        at(new, "2001-01-01T00:00:00Z");
        assert_eq!(titles(Some(&read)), ["three"]);
        // And one with a number from before, as in a library that's made again.
        at(old, "2999-01-01T00:00:00Z");
        assert_eq!(titles(Some(&read)), ["two", "three"]);
        // One that's used again is back in it, and only then.
        for id in [first, old] {
            at(id, "2001-01-01T00:00:00Z");
        }
        library.used_again(new, &read).unwrap();
        assert_eq!(titles(Some(&read)), ["three"]);
        let before = Cleared {
            at: "2001-01-01T00:00:00Z".into(),
            ..read.clone()
        };
        library.used_again(old, &before).unwrap();
        assert_eq!(titles(Some(&before)), ["two", "three"]);
        // Though the clock was wrong when it was added, or it's the same second.
        for when in ["2999-01-01T00:00:00Z", &library.cleared().unwrap().at] {
            at(first, when);
            let cleared = library.cleared().unwrap();
            assert!(titles(Some(&cleared)).is_empty());
            library.used_again(first, &cleared).unwrap();
            assert_eq!(titles(Some(&cleared)), ["one"], "{when}");
        }
        // Whatever else is written there leaves nothing out.
        for odd in ["", "7", "x 2026", "seven 2026-12-31T00:00:00Z"] {
            assert_eq!(Cleared::read(odd), None, "{odd}");
        }
    }

    #[test]
    fn what_is_saved_goes_in_the_bin_and_its_file_only_once_wiped() {
        let (_dir, library, folder) = new();
        let file = folder.join("audio/Beach day.opus");
        let saved = media(Kind::Audio, file.clone(), true);
        let id = library.add(&saved).unwrap();
        let item = library.one(id).unwrap().unwrap();
        assert_eq!(item.media, saved);
        assert_eq!(item.site(), Some(Site::Known(Platform::YouTube)));
        assert!(!item.own() && item.there());
        assert!(library.list(Kind::Video).unwrap().is_empty());
        // Not in the bin, so there's nothing to wipe.
        library.wipe(id).unwrap();
        assert!(file.exists());

        assert!(library.delete(id).unwrap());
        assert!(library.list(Kind::Audio).unwrap().is_empty());
        assert!(library.of_video("abc123XYZ_0").unwrap().is_empty());
        assert_eq!(library.binned().unwrap().len(), 1);
        assert!(file.exists());
        library.restore(id).unwrap();
        assert_eq!(library.list(Kind::Audio).unwrap().len(), 1);
        library.delete(id).unwrap();
        library.wipe(id).unwrap();
        assert!(!file.exists() && library.binned().unwrap().is_empty());
        assert_eq!(library.bytes().unwrap(), 0);
    }

    #[test]
    fn a_persons_own_file_is_never_touched() {
        let (dir, library, _) = new();
        let file = dir.path().join("Beach day.mp4");
        let id = library
            .add(&media(Kind::Video, file.clone(), false))
            .unwrap();
        assert!(library.list(Kind::Video).unwrap()[0].own());
        assert!(!library.delete(id).unwrap());
        assert!(library.list(Kind::Video).unwrap().is_empty());
        assert!(library.binned().unwrap().is_empty());
        library.wipe(id).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"sound");
    }

    /// Whatever the file of the library says, only what's in Transclip's own
    /// folders is deleted.
    #[test]
    fn nothing_outside_the_folder_is_ever_deleted() {
        let (dir, library, folder) = new();
        let outside = dir.path().join("mine.m4a");
        std::fs::write(&outside, "mine").unwrap();
        #[allow(unused_mut)]
        let mut paths = vec![outside.clone(), folder.join("audio/../../mine.m4a")];
        #[cfg(unix)]
        {
            let link = folder.join("audio/link.m4a");
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            paths.push(link);
        }
        for path in paths {
            let m = Media {
                path: path.clone(),
                ..media(Kind::Audio, folder.join("audio/other"), true)
            };
            let id = library.add(&m).unwrap();
            library.delete(id).unwrap();
            library.wipe(id).unwrap();
            assert_eq!(std::fs::read(&outside).unwrap(), b"mine", "{path:?}");
        }
    }

    /// It's still there to be wiped once the drive is back, and one that can't
    /// be doesn't keep the rest.
    #[test]
    fn what_is_on_a_drive_that_is_out_stays_until_it_is_back() {
        let (dir, library, folder) = new();
        let drive = dir.path().join("drive");
        let kept = drive.join("Transclip");
        for f in [&folder, &kept] {
            std::fs::create_dir_all(f.join("audio")).unwrap();
            library.keeps_in(f).unwrap();
        }
        let (there, out) = (folder.join("audio/a.opus"), kept.join("audio/b.opus"));
        for f in [&there, &out] {
            std::fs::write(f, "sound").unwrap();
            let id = library.add(&media(Kind::Audio, f.clone(), true)).unwrap();
            library.delete(id).unwrap();
        }
        std::fs::rename(&drive, dir.path().join("out")).unwrap();
        let late = Day::today().plus(31, 0, 0);
        assert!(library.clear_out(&Keeping::default(), late).is_err());
        assert_eq!(library.binned().unwrap().len(), 1);
        assert!(!there.exists());
        std::fs::rename(dir.path().join("out"), &drive).unwrap();
        library.clear_out(&Keeping::default(), late).unwrap();
        assert!(library.binned().unwrap().is_empty() && !out.exists());
    }

    #[test]
    fn its_file_is_made_only_when_there_is_something_to_put_in_it() {
        let (dir, _, folder) = new();
        let path = dir.path().join("new.db");
        let library = Library::at(path.clone()).unwrap();
        assert!(library.list(Kind::Audio).unwrap().is_empty());
        assert!(!path.exists());
        library.keeps_in(&folder).unwrap();
        library
            .add(&media(Kind::Audio, folder.join("audio/a.opus"), true))
            .unwrap();
        drop(library);
        let again = Library::at(path).unwrap();
        assert_eq!(again.list(Kind::Audio).unwrap().len(), 1);
    }

    #[test]
    fn what_is_joined_knows_what_it_is_from_until_it_has_gone() {
        let (_dir, library, folder) = new();
        let part = |key: &str| Part {
            key: key.into(),
            title: format!("Called {key}"),
            length: Some(12.5),
            video: key == "a",
        };
        let parts = [part("a"), part("b"), part("a")];
        library.join("joined 1", &parts).unwrap();
        library.join("joined 2", &parts[1..2]).unwrap();
        assert_eq!(library.made_from("joined 1").unwrap(), parts);
        assert!(library.made_from("a").unwrap().is_empty());
        assert_eq!(library.part_of("b").unwrap(), ["joined 1", "joined 2"]);
        assert_eq!(library.part_of("a").unwrap(), ["joined 1"]);
        // Said again, it's as it was said last.
        library.join("joined 2", &parts[..1]).unwrap();
        assert_eq!(library.part_of("b").unwrap(), ["joined 1"]);
        // One with a file here stays, even from the bin. So does one that
        // History has the words of.
        library.keeps_in(&folder).unwrap();
        let mut whole = media(Kind::Audio, folder.join("audio/whole.m4a"), true);
        whole.video_id = "joined 1".into();
        let id = library.add(&whole).unwrap();
        library.delete(id).unwrap();
        library.forget_joins(|key| key == "joined 2").unwrap();
        assert!(!library.made_from("joined 1").unwrap().is_empty());
        assert!(!library.made_from("joined 2").unwrap().is_empty());
        library.forget_joins(|_| false).unwrap();
        assert!(library.made_from("joined 2").unwrap().is_empty());
        library.wipe(id).unwrap();
        library.forget_joins(|_| false).unwrap();
        assert!(library.made_from("joined 1").unwrap().is_empty());
    }

    /// Two pages have it open, and one of them makes the file.
    #[test]
    fn one_that_is_made_meanwhile_is_seen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.db");
        let (first, second) = (
            Library::at(path.clone()).unwrap(),
            Library::at(path).unwrap(),
        );
        assert!(first.list(Kind::Video).unwrap().is_empty());
        let film = media(Kind::Video, dir.path().join("Beach day.mp4"), false);
        second.add(&film).unwrap();
        assert_eq!(first.list(Kind::Video).unwrap().len(), 1);
        first.nothing_said("file a", "Parakeet").unwrap();
        first.nothing_said("file a", "Parakeet").unwrap();
        assert_eq!(second.silent("file a").unwrap(), ["Parakeet"]);
        assert!(second.silent("file b").unwrap().is_empty());
    }

    /// Choosing a file that Transclip kept doesn't make it a person's own.
    #[test]
    fn what_was_kept_stays_what_it_is() {
        let (_dir, library, folder) = new();
        library.keeps_in(&folder).unwrap();
        let mut kept = media(Kind::Audio, folder.join("audio/talk.m4a"), true);
        kept.link = Some("https://youtu.be/abc123XYZ_0".into());
        let id = library.add(&kept).unwrap();
        let mut own = media(Kind::Audio, kept.path.clone(), false);
        own.video_id = "file 1234".into();
        assert_eq!(library.add(&own).unwrap(), id);
        assert_eq!(
            library.by_path(&kept.path).unwrap().unwrap().media.link,
            kept.link
        );
        // The same kept again takes its place, as it did.
        assert_ne!(library.add(&kept).unwrap(), id);
        assert_eq!(library.list(Kind::Audio).unwrap().len(), 1);
    }

    #[test]
    fn the_same_file_is_there_once() {
        let (_dir, library, folder) = new();
        let m = media(Kind::Audio, folder.join("audio/a.opus"), true);
        let first = library.add(&m).unwrap();
        library.delete(first).unwrap();
        let again = library.add(&m).unwrap();
        assert_ne!(first, again);
        assert_eq!(library.list(Kind::Audio).unwrap().len(), 1);
        assert!(library.binned().unwrap().is_empty());
    }

    /// Each joined one, and each file, has a folder of its own. It goes with
    /// the last file in it, but not with anything else there.
    #[test]
    fn a_folder_goes_once_it_is_empty_and_never_with_anything_in_it() {
        let (_dir, library, folder) = new();
        let kept = |name: &str, more: Option<&str>| {
            let home = folder.join("Joined").join(name);
            std::fs::create_dir_all(&home).unwrap();
            library.set_home(name, "Beach day", &home).unwrap();
            assert_eq!(library.home(name, "Beach day").unwrap(), Some(home.clone()));
            assert_eq!(library.home(name, "Other").unwrap(), None);
            if let Some(more) = more {
                std::fs::write(home.join(more), "the words").unwrap();
            }
            let file = home.join("Beach day.mp4");
            let id = library
                .add(&media(Kind::Video, file.clone(), true))
                .unwrap();
            library.delete(id).unwrap();
            library.wipe(id).unwrap();
            assert!(!file.exists());
            home
        };
        assert!(!kept("a", None).exists());
        let home = kept("b", Some("Transcript (Parakeet).txt"));
        assert_eq!(std::fs::read_dir(home).unwrap().count(), 1);
        // One that it didn't make is left, even if it's empty.
        let file = folder.join("Videos/YouTube/Beach day.mp4");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let id = library
            .add(&media(Kind::Video, file.clone(), true))
            .unwrap();
        library.delete(id).unwrap();
        library.wipe(id).unwrap();
        assert!(!file.exists() && file.parent().unwrap().exists());
    }

    /// Only from the places it puts files in, however far down they are.
    #[test]
    fn a_file_is_only_deleted_from_where_transclip_puts_them() {
        let (dir, _, folder) = new();
        let there = |path: &str| {
            let path = folder.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "x").unwrap();
            ours(&path, &folder)
        };
        for yes in [
            "audio/a.opus",
            "video/a.mp4",
            "Audio/Podcasts/The show/a.mp3",
            "Videos/YouTube/a.mp4",
            "Joined/Beach day (30 Dec 2026, 14.05)/Beach day.mp4",
            "From my files/Walk (30 Dec 2026, 14.05)/Walk.m4a",
        ] {
            assert!(there(yes), "{yes}");
        }
        for no in ["a.mp4", "Films/a.mp4", "Joined things/a.mp4"] {
            assert!(!there(no), "{no}");
        }
        // A folder there that's really somewhere else.
        #[cfg(unix)]
        {
            let films = dir.path().join("Films");
            std::fs::create_dir(&films).unwrap();
            std::fs::write(films.join("mine.mp4"), "mine").unwrap();
            std::os::unix::fs::symlink(&films, folder.join("Joined/link")).unwrap();
            assert!(!ours(&folder.join("Joined/link/mine.mp4"), &folder));
        }
        let _ = dir;
    }

    /// Its folder being deleted isn't its drive being taken out.
    #[test]
    fn a_folder_that_was_deleted_is_not_a_drive_that_is_out() {
        let (_dir, library, folder) = new();
        let file = folder.join("Joined/Beach day/Beach day.mp4");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let id = library.add(&media(Kind::Video, file, true)).unwrap();
        library.delete(id).unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
        library.wipe(id).unwrap();
        assert!(library.binned().unwrap().is_empty());
    }
}
