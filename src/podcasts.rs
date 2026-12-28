//! What's remembered about podcasts: where each one's feed is, and how it went
//! when it was last read. In a file of its own beside the history, and only if
//! that's been said yes to, or a person has added or changed one. Otherwise
//! it's forgotten as Transclip closes. Nothing here may ever stop a transcript
//! being made.

use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, Row, Transaction, TransactionBehavior, params};

use crate::database::{self, Result, Trouble};
use crate::dates::{Day, When};
use crate::settings::Settings;
use crate::{text, transcribe};

/// What each version adds, in order (see `database::bring_up_to_date`).
const STEPS: [&str; 1] = ["
CREATE TABLE podcasts (
  -- Apple's number for it.
  show      INTEGER PRIMARY KEY,
  -- The country's Apple Podcasts it was last found in, as 'gb'.
  country   TEXT NOT NULL,
  name      TEXT NOT NULL,
  language  TEXT,
  -- In its feed, when that was last read, and how many list a transcript.
  episodes  INTEGER,
  listed    INTEGER,
  -- Whether its transcripts are to be used.
  used      INTEGER NOT NULL DEFAULT 1,
  -- Added or changed by a person, so it's kept whatever's remembered.
  yours     INTEGER NOT NULL DEFAULT 0,
  -- When an episode of it was last looked for, and how that went.
  last_at   INTEGER,
  last_how  TEXT
);
-- Times are in seconds since 1970. There's no ON DELETE CASCADE, so that nothing
-- done to a podcast takes its addresses with it.
CREATE TABLE addresses (
  id        INTEGER PRIMARY KEY AUTOINCREMENT,
  show      INTEGER NOT NULL REFERENCES podcasts(show),
  url       TEXT NOT NULL,
  whose     TEXT NOT NULL CHECK (whose IN ('apple', 'you')),
  -- Its turn to be tried, from 1. One that isn't used any more has none.
  place     INTEGER,
  confirmed INTEGER NOT NULL DEFAULT 0,
  since     INTEGER NOT NULL,
  until     INTEGER,
  -- When Apple last gave it.
  asked_at  INTEGER,
  tried_at  INTEGER,
  worked_at INTEGER,
  -- In a row.
  failures  INTEGER NOT NULL DEFAULT 0,
  UNIQUE (show, whose, url)
);
-- An address a person set isn't rewritten, or lost while it's in use, whatever a
-- mistake in the program asks for: taking one away makes it an earlier one
-- first. With recursive_triggers on, as it's opened, a REPLACE is held to this
-- too. Each of these stops something the others don't.
CREATE TRIGGER yours_stay_as_written BEFORE UPDATE OF id, show, url, whose ON addresses
WHEN old.whose = 'you'
  AND (new.id, new.show, new.url, new.whose) IS NOT (old.id, old.show, old.url, old.whose)
BEGIN SELECT RAISE(ABORT, 'an address you set is never rewritten'); END;
CREATE TRIGGER yours_are_not_passed_off BEFORE UPDATE OF whose ON addresses
WHEN new.whose = 'you' AND old.whose <> 'you'
BEGIN SELECT RAISE(ABORT, 'only you set your addresses'); END;
CREATE TRIGGER yours_are_not_replaced BEFORE INSERT ON addresses
WHEN EXISTS (SELECT 1 FROM addresses WHERE whose = 'you'
             AND (id = new.id OR (show, whose, url) = (new.show, new.whose, new.url)))
BEGIN SELECT RAISE(ABORT, 'an address you set is never rewritten'); END;
CREATE TRIGGER yours_are_not_dropped BEFORE DELETE ON addresses
WHEN old.whose = 'you' AND old.place IS NOT NULL
BEGIN SELECT RAISE(ABORT, 'an address you set is never rewritten'); END;
CREATE TRIGGER yours_keep_their_podcast BEFORE DELETE ON podcasts
WHEN EXISTS (SELECT 1 FROM addresses WHERE show = old.show AND whose = 'you')
BEGIN SELECT RAISE(ABORT, 'an address you set is never rewritten'); END;
"];

/// How many earlier addresses of Apple's are kept for a podcast. A person's own
/// are until they're forgotten.
const EARLIER: usize = 5;

/// The longest name that's kept, in letters.
const LONGEST_NAME: usize = 300;

/// What a podcast's feed said, when it was read.
#[derive(Clone, Debug, PartialEq)]
pub struct Facts {
    pub episodes: usize,
    /// How many of them list a transcript.
    pub listed: usize,
    pub language: Option<String>,
    pub name: Option<String>,
}

/// What came of looking for an episode.
#[derive(Clone, Debug, Default)]
pub struct Heard {
    /// The country's Apple Podcasts the link was to.
    pub country: String,
    /// What Apple calls the podcast, if it was asked.
    pub name: Option<String>,
    /// Where Apple says its feed is, if it was asked and said.
    pub apple: Option<String>,
    /// Each address that was tried, and what was there. None: nothing that
    /// could be read. The last is what's said of the podcast.
    pub feeds: Vec<(String, Option<Facts>)>,
    /// "passed", or why there was no transcript to use.
    pub last: Option<&'static str>,
    /// One of yours that's certainly the podcast's own now, or isn't any more.
    pub sure: Option<(String, bool)>,
}

/// Something a person asks to be changed about a podcast.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// Whether to use its transcripts.
    Use(bool),
    /// An address of theirs, to be tried first. If the first was theirs, this
    /// takes its place.
    First { url: String, confirmed: bool },
    /// Another, to be tried after theirs and before Apple's.
    Another { url: String, confirmed: bool },
    /// To another place in the order, from 0.
    Move { id: i64, to: usize },
    /// Not to be used any more. It's kept as an earlier one.
    Remove(i64),
    /// An earlier one, to be tried first again.
    Restore { id: i64, confirmed: bool },
    /// An earlier one, for good.
    DropEarlier(i64),
    /// Only Apple's from now on.
    Automatic,
    /// Apple's first, in place of theirs that was.
    UseApples,
}

/// Said when a podcast to change isn't there.
const GONE: &str = "it isn't remembered any more";

/// And when one of its addresses isn't where it was: another Transclip can have
/// changed them.
const MOVED_ON: &str = "its addresses have been changed since";

/// Who gave an address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Whose {
    Apple,
    You,
}

/// An address a podcast's feed is, or was, at.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub id: i64,
    pub url: String,
    pub whose: Whose,
    pub confirmed: bool,
    pub since: Option<When>,
    /// When it stopped being used, if it has.
    pub until: Option<When>,
    /// When Apple last gave it, in seconds since 1970.
    pub asked: Option<i64>,
    pub tried: Option<When>,
    /// The same, in seconds since 1970.
    pub tried_at: Option<i64>,
    pub worked: Option<When>,
    /// In a row, since it last worked.
    pub failures: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Podcast {
    /// Apple's number for it.
    pub show: u64,
    pub country: String,
    /// Empty if nobody's said.
    pub name: String,
    pub language: Option<String>,
    /// In its feed, when that was last read.
    pub episodes: Option<usize>,
    /// How many of them list a transcript.
    pub listed: Option<usize>,
    /// Whether its transcripts are to be used.
    pub on: bool,
    /// Whether a person has added or changed it.
    pub yours: bool,
    /// When an episode was last looked for, and "passed" or why not.
    pub last: Option<(When, String)>,
    /// Where its feed is, in the order they're tried.
    pub now: Vec<Source>,
    /// Where it was, the newest first.
    pub earlier: Vec<Source>,
}

/// In seconds since 1970.
pub fn now() -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |t| t.as_secs() as i64)
}

/// In Transclip's own folder, beside the history.
pub fn path() -> Option<PathBuf> {
    Some(transcribe::app_dir().ok()?.join("podcasts.db"))
}

pub struct Podcasts {
    /// The file, which may not be there. It's opened each time it's used, so
    /// that one deleted or put back meanwhile is no trouble.
    path: Option<PathBuf>,
    /// Whether podcasts are to be remembered. It's asked each time: another
    /// Transclip may have been told otherwise meanwhile.
    remember: Box<dyn Fn() -> bool + Send + Sync>,
    /// It was said not to here. That stands, even if it couldn't be written
    /// down.
    said_no: bool,
    /// What's only known until Transclip closes.
    memory: Mutex<Option<Connection>>,
    /// What went wrong with the file, if something did the last time.
    trouble: Mutex<Option<String>>,
}

impl Podcast {
    /// One that isn't kept yet, and has no address.
    pub fn new(show: u64, heard: &Heard) -> Podcast {
        Podcast {
            show,
            country: heard.country.clone(),
            name: clean_name(heard.name.as_deref().unwrap_or_default()),
            language: None,
            episodes: None,
            listed: None,
            on: true,
            yours: true,
            last: None,
            now: Vec::new(),
            earlier: Vec::new(),
        }
    }
}

impl Podcasts {
    pub fn open(path: Option<PathBuf>, remember: Box<dyn Fn() -> bool + Send + Sync>) -> Podcasts {
        Podcasts {
            path,
            remember,
            said_no: false,
            memory: Mutex::new(database::in_memory(&STEPS).ok()),
            trouble: Mutex::default(),
        }
    }

    /// As it's kept on this computer, and as Options says.
    pub fn here() -> Podcasts {
        Podcasts::open(path(), Box::new(|| Settings::kept().remember == Some(true)))
    }

    /// Whether to remember podcasts was said in this Transclip.
    pub fn said_to_remember(&mut self, on: bool) {
        self.said_no = !on;
    }

    fn remembering(&self) -> bool {
        !self.said_no && (self.remember)()
    }

    /// What's known of a podcast, by Apple's number for it.
    pub fn one(&self, show: u64) -> Option<Podcast> {
        let kept = self.in_file(false, |db| one(db, show)).flatten();
        let here = || self.in_memory(|db| one(db, show)).flatten();
        match kept {
            Some(kept) if kept.yours || self.remembering() => Some(kept),
            // What's been found out since isn't put in the file.
            Some(kept) => here().or(Some(kept)),
            // One used before they were to be remembered is looked for again,
            // to be written down with where it is.
            None if self.remembering() && self.trouble().is_none() => None,
            None => here(),
        }
    }

    /// Forget every podcast that a person hasn't added or changed. Returns how
    /// many were in the file.
    pub fn forget_used(&self) -> Result<usize> {
        *self.memory.lock().unwrap_or_else(PoisonError::into_inner) =
            database::in_memory(&STEPS).ok();
        self.try_file(false, |db| {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            // One with an address someone set is theirs, whatever else is said.
            const USED: &str = "NOT yours AND NOT EXISTS (SELECT 1 FROM addresses a
                                WHERE a.show = podcasts.show AND a.whose = 'you')";
            tx.execute(
                &format!(
                    "DELETE FROM addresses WHERE show IN (SELECT show FROM podcasts WHERE {USED})"
                ),
                [],
            )?;
            let gone = tx.execute(&format!("DELETE FROM podcasts WHERE {USED}"), [])?;
            tx.commit()?;
            Ok(gone)
        })
        .map(Option::unwrap_or_default)
    }

    /// One that's in the file, as it is there: what its page shows and changes.
    pub fn listed(&self, show: u64) -> Option<Podcast> {
        let listed = self.try_file(false, |db| one(db, show));
        listed.ok().flatten().flatten()
    }

    /// Change something about a podcast, as a person asked: it's theirs from
    /// then on, and kept whatever's remembered.
    pub fn change(&self, show: u64, change: Change) -> Result<()> {
        self.change_at(show, change, now())
    }

    fn change_at(&self, show: u64, change: Change, now: i64) -> Result<()> {
        let done = self.try_file(false, |db| {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let sql = "UPDATE podcasts SET yours = 1 WHERE show = ?1";
            if tx.execute(sql, [show as i64])? == 0 {
                return Ok(false);
            }
            if let Change::Use(on) = change {
                let sql = "UPDATE podcasts SET used = ?2 WHERE show = ?1";
                tx.execute(sql, params![show as i64, on])?;
            } else {
                reorder(&tx, show as i64, change, now)?;
            }
            tx.commit()?;
            Ok(true)
        })?;
        match done {
            Some(true) => Ok(()),
            _ => Err(Trouble(GONE.into())),
        }
    }

    /// Add one a person asked for, with what was heard of it. It's theirs, and
    /// kept whatever's remembered.
    pub fn add(&self, show: u64, heard: &Heard) -> Result<()> {
        let added = self.try_file(true, |db| {
            // Adding it isn't using it.
            let heard = Heard {
                last: None,
                ..heard.clone()
            };
            write(db, show, &heard, Kept::Used, now())?;
            let sql = "UPDATE podcasts SET yours = 1 WHERE show = ?1";
            Ok(db.execute(sql, [show as i64])?)
        })?;
        match added {
            Some(_) => Ok(()),
            None => Err(Trouble("there's nowhere to keep it".into())),
        }
    }

    /// Forget a podcast, with its addresses, as a person asked.
    pub fn forget(&self, show: u64) -> Result<()> {
        let show = show as i64;
        self.in_memory(|db| delete(db, show));
        self.try_file(false, |db| delete(db, show)).map(|_| ())
    }

    /// The day it is here.
    pub fn today(&self) -> Option<Day> {
        let now = "SELECT strftime('%Y-%m-%d %H:%M', 'now', 'localtime')";
        self.in_memory(|db| Ok(db.query_row(now, [], |r| when(r, 0))?))
            .flatten()
            .map(|now| now.day)
    }

    /// Note what Transclip found out by itself as it looked for an episode. It
    /// can't change an address a person set, but only note how it went. It
    /// goes in the file if podcasts are to be remembered. If not, one that a
    /// person has added or changed still has its addresses looked after there,
    /// but not a word of when; and the rest is known until Transclip closes.
    pub fn note_at(&self, show: u64, heard: &Heard, now: i64) {
        let remembering = self.remembering();
        let kept = if remembering {
            Kept::Used
        } else {
            Kept::Quietly
        };
        // If there was trouble with the file as it was looked in, nobody waits
        // for it a second time.
        if self.trouble().is_none() {
            let write = |db: &mut Connection| write(db, show, heard, kept, now);
            if self.in_file(remembering, write) == Some(true) {
                return;
            }
        }
        // With no address, there'd be nothing to go by there.
        self.in_memory(|db| match heard.apple.is_some() || has(db, show)? {
            true => write(db, show, heard, Kept::Used, now),
            false => Ok(false),
        });
    }

    /// Note what was found out as a person asked for it, from a podcast's page:
    /// its addresses, and when they were tried, but not that it was used.
    pub fn note_asked(&self, show: u64, heard: &Heard, now: i64) -> Result<()> {
        let write = |db: &mut Connection| write(db, show, heard, Kept::Asked, now);
        match self.try_file(false, write)? {
            Some(true) => Ok(()),
            _ => Err(Trouble(GONE.into())),
        }
    }

    /// The podcasts in the file, by name; or why that can't be told.
    pub fn kept(&self) -> Result<Vec<Podcast>> {
        self.try_file(false, all).map(Option::unwrap_or_default)
    }

    /// What went wrong with the file, if something did the last time.
    fn trouble(&self) -> Option<String> {
        let trouble = self.trouble.lock();
        trouble.unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Do something with the file, if it's there; `make` it if not. None if it
    /// isn't.
    fn try_file<T>(
        &self,
        make: bool,
        f: impl FnOnce(&mut Connection) -> Result<T>,
    ) -> Result<Option<T>> {
        let Some(path) = &self.path else {
            return Ok(None);
        };
        if !make && !path.try_exists().unwrap_or(false) {
            return Ok(None);
        }
        let mut db = database::open(path, &STEPS)?;
        db.pragma_update(None, "foreign_keys", "ON")?;
        db.pragma_update(None, "recursive_triggers", "ON")?;
        f(&mut db).map(Some)
    }

    /// The same, and None if it can't be used, which is noted.
    fn in_file<T>(&self, make: bool, f: impl FnOnce(&mut Connection) -> Result<T>) -> Option<T> {
        let done = self.try_file(make, f);
        *self.trouble.lock().unwrap_or_else(PoisonError::into_inner) =
            done.as_ref().err().map(ToString::to_string);
        done.ok().flatten()
    }

    fn in_memory<T>(&self, f: impl FnOnce(&mut Connection) -> Result<T>) -> Option<T> {
        let mut memory = self.memory.lock().unwrap_or_else(PoisonError::into_inner);
        f(memory.as_mut()?).ok()
    }
}

/// Change which of a podcast's addresses are used, and in what order.
fn reorder(tx: &Transaction, show: i64, change: Change, now: i64) -> Result<()> {
    let mut of = tx.prepare(
        "SELECT id, url, whose, place FROM addresses WHERE show = ?1 ORDER BY place, id",
    )?;
    let all: Vec<(i64, String, bool, bool)> = of
        .query_map([show], |r| {
            let whose: String = r.get(2)?;
            let place: Option<i64> = r.get(3)?;
            Ok((r.get(0)?, r.get(1)?, whose == "you", place.is_some()))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let yours = |id: i64| all.iter().any(|a| a.0 == id && a.2);
    let apples = all.iter().find(|a| !a.2 && a.3).map(|a| a.0);
    let earlier = |id: i64| all.iter().find(|a| a.0 == id && !a.3);
    let before: Vec<i64> = all.iter().filter(|a| a.3).map(|a| a.0).collect();
    let mut order = before.clone();
    let gone = || Trouble(MOVED_ON.into());
    // Theirs at `url`, whatever it was before. Apple's own, if it's where
    // Apple's is.
    let theirs = |url: &str, confirmed: bool| -> Result<i64> {
        if let Some(a) = all.iter().find(|a| !a.2 && a.3 && a.1 == url) {
            return Ok(a.0);
        }
        if let Some(a) = all.iter().find(|a| a.2 && a.1 == url) {
            let sql = "UPDATE addresses SET confirmed = ?2, failures = 0 WHERE id = ?1";
            tx.execute(sql, params![a.0, confirmed])?;
            return Ok(a.0);
        }
        tx.execute(
            "INSERT INTO addresses (show, url, whose, confirmed, since)
             VALUES (?1, ?2, 'you', ?3, ?4)",
            params![show, url, confirmed, now],
        )?;
        Ok(tx.last_insert_rowid())
    };
    // `id` first, in place of the first if that was theirs.
    let first = |order: &mut Vec<i64>, id: i64| {
        if order.first().is_some_and(|f| yours(*f)) {
            order.remove(0);
        }
        order.retain(|other| *other != id);
        order.insert(0, id);
    };
    match change {
        Change::Use(_) => {}
        Change::First { url, confirmed } => first(&mut order, theirs(&url, confirmed)?),
        Change::Another { url, confirmed } => {
            let id = theirs(&url, confirmed)?;
            if !order.contains(&id) {
                let apples_last = order.last().is_some_and(|last| Some(*last) == apples);
                order.insert(order.len() - usize::from(apples_last), id);
            }
        }
        Change::Move { id, to } => {
            let from = order.iter().position(|o| *o == id).ok_or_else(gone)?;
            order.remove(from);
            order.insert(to.min(order.len()), id);
        }
        Change::Remove(id) => {
            let at = order.iter().position(|o| *o == id && yours(id));
            order.remove(at.ok_or_else(gone)?);
        }
        Change::Restore { id, confirmed } => {
            let (_, url, was_yours, _) = earlier(id).ok_or_else(gone)?;
            let restored = theirs(url, confirmed)?;
            if !was_yours {
                tx.execute("DELETE FROM addresses WHERE id = ?1", [id])?;
            }
            first(&mut order, restored);
        }
        Change::DropEarlier(id) => {
            earlier(id).ok_or_else(gone)?;
            tx.execute("DELETE FROM addresses WHERE id = ?1", [id])?;
        }
        Change::Automatic => order.retain(|id| !yours(*id)),
        Change::UseApples => first(&mut order, apples.ok_or_else(gone)?),
    }
    for id in before.iter().filter(|id| !order.contains(id)) {
        let sql = "UPDATE addresses SET place = NULL, until = ?2 WHERE id = ?1";
        tx.execute(sql, [*id, now])?;
    }
    for (at, id) in order.iter().enumerate() {
        let since = if before.contains(id) { None } else { Some(now) };
        tx.execute(
            "UPDATE addresses SET place = ?2, until = NULL, since = COALESCE(?3, since)
             WHERE id = ?1",
            params![id, at as i64 + 1, since],
        )?;
    }
    drop_oldest(tx, show)
}

fn delete(db: &mut Connection, show: i64) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // Taken out of use first, or the file wouldn't let them go.
    tx.execute("UPDATE addresses SET place = NULL WHERE show = ?1", [show])?;
    tx.execute("DELETE FROM addresses WHERE show = ?1", [show])?;
    tx.execute("DELETE FROM podcasts WHERE show = ?1", [show])?;
    tx.commit()?;
    Ok(())
}

fn has(db: &Connection, show: u64) -> Result<bool> {
    let sql = "SELECT EXISTS (SELECT 1 FROM podcasts WHERE show = ?1)";
    Ok(db.query_row(sql, [show as i64], |r| r.get(0))?)
}

/// How what's heard of a podcast is written down.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kept {
    /// All of it, and when it was used.
    Used,
    /// Only of one that a person has added or changed, and to the day at most:
    /// podcasts aren't being remembered.
    Quietly,
    /// Of one that's there, as a person asked. That isn't using it.
    Asked,
}

/// Write down what was heard of a podcast. Returns whether it was.
fn write(db: &mut Connection, show: u64, heard: &Heard, kept: Kept, now: i64) -> Result<bool> {
    const DAY: i64 = 24 * 60 * 60;
    let show = show as i64;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if kept != Kept::Used {
        let sql = "SELECT EXISTS (SELECT 1 FROM podcasts WHERE show = ?1 AND (yours OR ?2))";
        let there: bool = tx.query_row(sql, params![show, kept == Kept::Asked], |r| r.get(0))?;
        if !there {
            return Ok(false);
        }
    }
    let now = match kept {
        Kept::Used | Kept::Asked => now,
        Kept::Quietly => now - now.rem_euclid(DAY),
    };
    let read = heard
        .feeds
        .iter()
        .rev()
        .find_map(|(_, facts)| facts.as_ref());
    let mut named = heard.feeds.iter().rev();
    let named = named.find_map(|(_, facts)| facts.as_ref()?.name.as_ref());
    let name = [heard.name.as_ref(), named]
        .into_iter()
        .flatten()
        .map(|name| clean_name(name))
        .find(|name| !name.is_empty());
    let last = heard.last.filter(|_| kept == Kept::Used);
    tx.execute(
        "INSERT INTO podcasts (show, country, name, language, episodes, listed, last_at, last_how)
         VALUES (?1, ?2, COALESCE(?3, ''), ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT (show) DO UPDATE SET
           country = ?2, name = COALESCE(?3, name), language = COALESCE(?4, language),
           episodes = COALESCE(?5, episodes), listed = COALESCE(?6, listed),
           last_at = COALESCE(?7, last_at), last_how = COALESCE(?8, last_how)",
        params![
            show,
            heard.country,
            name,
            read.and_then(|r| r.language.as_deref()),
            read.map(|r| r.episodes as i64),
            read.map(|r| r.listed as i64),
            last.map(|_| now),
            last,
        ],
    )?;
    if let Some(feed) = &heard.apple {
        apples(&tx, show, feed, now)?;
    }
    for (url, facts) in &heard.feeds {
        tx.execute(
            "UPDATE addresses SET
               tried_at = COALESCE(?3, tried_at),
               worked_at = CASE WHEN ?4 THEN COALESCE(?3, worked_at) ELSE worked_at END,
               failures = CASE WHEN ?4 THEN 0 ELSE failures + 1 END
             WHERE show = ?1 AND url = ?2 AND place IS NOT NULL",
            params![
                show,
                url,
                // The day one didn't answer is kept whatever's remembered, so
                // that it isn't waited for each time.
                (kept != Kept::Quietly || facts.is_none()).then_some(now),
                facts.is_some()
            ],
        )?;
    }
    if let Some((url, sure)) = &heard.sure {
        tx.execute(
            "UPDATE addresses SET confirmed = ?3 WHERE show = ?1 AND url = ?2 AND whose = 'you'",
            params![show, url, sure],
        )?;
    }
    tx.commit()?;
    Ok(true)
}

/// Apple says a podcast's feed is at `feed`. If that's somewhere new, where it
/// was is an earlier address now.
fn apples(tx: &Transaction, show: i64, feed: &str, now: i64) -> Result<()> {
    let old: Option<(i64, String, i64)> = tx
        .query_row(
            "SELECT id, url, place FROM addresses
             WHERE show = ?1 AND whose = 'apple' AND place IS NOT NULL",
            [show],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    if let Some((id, url, _)) = &old
        && url == feed
    {
        tx.execute(
            "UPDATE addresses SET asked_at = ?2 WHERE id = ?1",
            [*id, now],
        )?;
        return Ok(());
    }
    let place = match old {
        Some((id, _, place)) => {
            tx.execute(
                "UPDATE addresses SET place = NULL, until = ?2 WHERE id = ?1",
                [id, now],
            )?;
            place
        }
        None => tx.query_row(
            "SELECT COALESCE(max(place), 0) + 1 FROM addresses WHERE show = ?1",
            [show],
            |r| r.get(0),
        )?,
    };
    tx.execute(
        "INSERT INTO addresses (show, url, whose, place, confirmed, since, asked_at)
         VALUES (?1, ?2, 'apple', ?3, 1, ?4, ?4)
         ON CONFLICT (show, whose, url) DO UPDATE SET
           place = ?3, until = NULL, since = ?4, asked_at = ?4, failures = 0",
        params![show, feed, place, now],
    )?;
    drop_oldest(tx, show)
}

/// Only ever Apple's.
fn drop_oldest(tx: &Transaction, show: i64) -> Result<()> {
    tx.execute(
        "DELETE FROM addresses WHERE show = ?1 AND whose = 'apple' AND place IS NULL
           AND id NOT IN (SELECT id FROM addresses
                          WHERE show = ?1 AND whose = 'apple' AND place IS NULL
                          ORDER BY until DESC, id DESC LIMIT ?2)",
        [show, EARLIER as i64],
    )?;
    Ok(())
}

/// A podcast's name, which anyone can write, as it's kept.
///
/// On one line, and in the order it's written, so that it can't be made to
/// look like something else that's said.
pub fn clean_name(name: &str) -> String {
    let turns = |c: char| matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    let name = text::strip_controls(name).replace(turns, "");
    let words: Vec<&str> = name.split_whitespace().collect();
    words.join(" ").chars().take(LONGEST_NAME).collect()
}

/// A podcast's own columns, then an address's: times as they're shown.
const PODCAST: &str = "
SELECT show, country, name, language, episodes, listed, used, yours,
       strftime('%Y-%m-%d %H:%M', last_at, 'unixepoch', 'localtime'), last_how
FROM podcasts";
const ADDRESS: &str = "
SELECT id, url, whose, confirmed,
       strftime('%Y-%m-%d %H:%M', since, 'unixepoch', 'localtime'),
       strftime('%Y-%m-%d %H:%M', until, 'unixepoch', 'localtime'),
       asked_at,
       strftime('%Y-%m-%d %H:%M', tried_at, 'unixepoch', 'localtime'),
       strftime('%Y-%m-%d %H:%M', worked_at, 'unixepoch', 'localtime'),
       failures, tried_at
FROM addresses WHERE show = ?1";

fn one(db: &mut Connection, show: u64) -> Result<Option<Podcast>> {
    let sql = format!("{PODCAST} WHERE show = ?1");
    let podcast = db.query_row(&sql, [show as i64], podcast).optional()?;
    podcast.map(|p| with_addresses(db, p)).transpose()
}

fn all(db: &mut Connection) -> Result<Vec<Podcast>> {
    let podcasts: Vec<Podcast> = db
        .prepare(&format!("{PODCAST} ORDER BY name COLLATE NOCASE, show"))?
        .query_map([], podcast)?
        .collect::<rusqlite::Result<_>>()?;
    podcasts
        .into_iter()
        .map(|p| with_addresses(db, p))
        .collect()
}

fn podcast(r: &Row) -> rusqlite::Result<Podcast> {
    let count = |column| -> rusqlite::Result<Option<usize>> {
        let n: Option<i64> = r.get(column)?;
        Ok(n.map(|n| n.max(0) as usize))
    };
    let last = when(r, 8)?.zip(r.get::<_, Option<String>>(9)?);
    Ok(Podcast {
        show: r.get::<_, i64>(0)? as u64,
        country: r.get(1)?,
        name: text::strip_controls(&r.get::<_, String>(2)?),
        language: r.get(3)?,
        episodes: count(4)?,
        listed: count(5)?,
        on: r.get(6)?,
        yours: r.get(7)?,
        last,
        now: Vec::new(),
        earlier: Vec::new(),
    })
}

fn with_addresses(db: &Connection, podcast: Podcast) -> Result<Podcast> {
    let read = |which: &str| -> Result<Vec<Source>> {
        let mut found = db.prepare(&format!("{ADDRESS} AND {which}"))?;
        let found = found.query_map([podcast.show as i64], source)?;
        Ok(found.collect::<rusqlite::Result<_>>()?)
    };
    Ok(Podcast {
        now: read("place IS NOT NULL ORDER BY place, id")?,
        earlier: read("place IS NULL ORDER BY until DESC, id DESC")?,
        ..podcast
    })
}

fn source(r: &Row) -> rusqlite::Result<Source> {
    Ok(Source {
        id: r.get(0)?,
        url: r.get(1)?,
        whose: match r.get::<_, String>(2)?.as_str() {
            "you" => Whose::You,
            _ => Whose::Apple,
        },
        confirmed: r.get(3)?,
        since: when(r, 4)?,
        until: when(r, 5)?,
        asked: r.get(6)?,
        tried: when(r, 7)?,
        worked: when(r, 8)?,
        failures: r.get(9)?,
        tried_at: r.get(10)?,
    })
}

fn when(r: &Row, column: usize) -> rusqlite::Result<Option<When>> {
    Ok(r.get::<_, Option<String>>(column)?
        .and_then(|s| When::read(&s)))
}

#[cfg(test)]
impl Podcasts {
    /// Whether to remember them doesn't change.
    pub fn fixed(path: Option<PathBuf>, remember: bool) -> Podcasts {
        Podcasts::open(path, Box::new(move || remember))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    /// A file with podcast 1 in it, with an address of yours (its id is 1) and
    /// then Apple's.
    fn with_yours() -> (TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("podcasts.db");
        let db = database::open(&path, &STEPS).unwrap();
        db.execute_batch(
            "INSERT INTO podcasts (show, country, name, yours) VALUES (1, 'gb', 'Harbour Lights', 1);
             INSERT INTO addresses (show, url, whose, place, confirmed, since) VALUES
               (1, 'https://mine.com/a', 'you', 1, 0, 1797321600),
               (1, 'https://apples.com/a', 'apple', 2, 1, 1797321600);",
        )
        .unwrap();
        (dir, path)
    }

    const NOW: i64 = 1_797_321_600;

    fn facts(episodes: usize, listed: usize) -> Facts {
        Facts {
            episodes,
            listed,
            language: Some("en".into()),
            name: Some("The feed's name".into()),
        }
    }

    /// Apple gave `feed`, and it was read.
    fn heard(country: &str, feed: &str) -> Heard {
        Heard {
            country: country.into(),
            name: Some("Harbour Lights".into()),
            apple: Some(feed.into()),
            feeds: vec![(feed.into(), Some(facts(12, 7)))],
            last: Some("passed"),
            sure: None,
        }
    }

    fn urls(sources: &[Source]) -> Vec<&str> {
        sources.iter().map(|s| s.url.as_str()).collect()
    }

    /// Whatever's asked of the database itself, as a mistake here one day might.
    #[test]
    fn an_address_you_set_cannot_be_rewritten() {
        let (_dir, path) = with_yours();
        let podcasts = Podcasts::fixed(Some(path.clone()), true);
        let mine = |of: &Podcasts| of.one(1).unwrap().now[0].clone();
        let before = mine(&podcasts);
        assert_eq!(
            (before.url.as_str(), before.whose),
            ("https://mine.com/a", Whose::You)
        );
        let ask = |sql: &str| {
            podcasts
                .in_file(false, |db| Ok(db.execute(sql, []).is_ok()))
                .unwrap()
        };
        for refused in [
            "UPDATE addresses SET url = 'https://other.com/'",
            "UPDATE addresses SET url = 'https://other.com/' WHERE id = 1",
            "UPDATE addresses SET whose = 'apple' WHERE id = 1",
            "INSERT INTO addresses (show, url, whose, since) VALUES (1, 'https://mine.com/a', 'you', 0)
             ON CONFLICT (show, whose, url) DO UPDATE SET url = 'https://other.com/'",
            "INSERT OR REPLACE INTO addresses (id, show, url, whose, since)
             VALUES (1, 1, 'https://other.com/', 'apple', 0)",
            "INSERT OR REPLACE INTO addresses (show, url, whose, since)
             VALUES (1, 'https://mine.com/a', 'you', 0)",
            "UPDATE addresses SET id = 9 WHERE id = 1",
            "UPDATE OR REPLACE addresses SET id = 1 WHERE id = 2",
            "DELETE FROM addresses",
            "DELETE FROM podcasts",
            "INSERT OR REPLACE INTO podcasts (show, country, name) VALUES (1, 'us', '')",
        ] {
            assert!(!ask(refused), "{refused}");
            assert_eq!(mine(&podcasts), before, "{refused}");
        }
        // What's noted of how it went is.
        assert!(ask(
            "UPDATE addresses SET failures = 2, tried_at = 1797321600"
        ));
        assert_eq!(mine(&podcasts).failures, 2);
    }

    #[test]
    fn an_apple_address_cannot_become_yours() {
        let (_dir, path) = with_yours();
        let db = database::open(&path, &STEPS).unwrap();
        assert!(
            db.execute("UPDATE addresses SET whose = 'you' WHERE id = 2", [])
                .is_err()
        );
        assert!(
            db.execute(
                "UPDATE addresses SET url = 'https://b.com/' WHERE id = 2",
                []
            )
            .is_ok()
        );
    }

    #[test]
    fn nothing_is_written_until_something_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        for remember in [false, true] {
            let podcasts = Podcasts::fixed(Some(dir.path().join("podcasts.db")), remember);
            assert_eq!(podcasts.one(1), None);
            assert_eq!(podcasts.kept().unwrap(), []);
            assert_eq!(podcasts.trouble(), None);
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        }
    }

    #[test]
    fn a_file_that_cannot_be_used_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("podcasts.db");
        let newer = {
            let db = Connection::open(&path).unwrap();
            db.execute_batch("CREATE TABLE later (x); PRAGMA user_version = 99")
                .unwrap();
            drop(db);
            std::fs::read(&path).unwrap()
        };
        for (what, says) in [
            (vec![b'?'; 100], "damaged"),
            (newer, "a newer version of Transclip made it"),
        ] {
            std::fs::write(&path, &what).unwrap();
            let podcasts = Podcasts::fixed(Some(path.clone()), true);
            assert_eq!(podcasts.one(1), None);
            assert!(podcasts.trouble().unwrap().contains(says));
            podcasts.note_at(1, &heard("gb", "https://a.com/"), NOW);
            assert!(podcasts.one(1).is_some());
            assert!(podcasts.kept().unwrap_err().to_string().contains(says));
            assert_eq!(std::fs::read(&path).unwrap(), what);
        }
    }

    #[test]
    fn the_same_podcast_from_two_countries_is_one() {
        let dir = tempfile::tempdir().unwrap();
        let podcasts = Podcasts::fixed(Some(dir.path().join("podcasts.db")), true);
        podcasts.note_at(1, &heard("gb", "https://a.com/"), NOW);
        podcasts.note_at(1, &heard("us", "https://a.com/"), NOW + 60);
        let [one] = &podcasts.kept().unwrap()[..] else {
            panic!("{:?}", podcasts.kept().unwrap());
        };
        assert_eq!(
            (one.country.as_str(), one.name.as_str()),
            ("us", "Harbour Lights")
        );
        assert_eq!((one.episodes, one.listed), (Some(12), Some(7)));
        assert_eq!(one.language.as_deref(), Some("en"));
        assert_eq!(one.last.as_ref().unwrap().1, "passed");
        assert_eq!(urls(&one.now), ["https://a.com/"]);
        assert_eq!(one.now[0].asked, Some(NOW + 60));
        assert!(one.on && !one.yours && one.now[0].confirmed);
    }

    #[test]
    fn a_name_is_the_one_apple_gives_or_the_feeds_and_is_cleaned() {
        let podcasts = Podcasts::fixed(None, false);
        let mut said = heard("gb", "https://a.com/");
        said.name = Some("  \x1bHarbour\u{7}\nLights ".into());
        podcasts.note_at(1, &said, NOW);
        assert_eq!(podcasts.one(1).unwrap().name, "Harbour Lights");
        said.name = None;
        podcasts.note_at(2, &said, NOW);
        assert_eq!(podcasts.one(2).unwrap().name, "The feed's name");
        // Nobody says, so what was known stays.
        said.feeds[0].1.as_mut().unwrap().name = Some(" ".into());
        podcasts.note_at(2, &said, NOW);
        assert_eq!(podcasts.one(2).unwrap().name, "The feed's name");
        said.name = Some("a".repeat(10_000));
        podcasts.note_at(3, &said, NOW);
        assert_eq!(podcasts.one(3).unwrap().name.len(), LONGEST_NAME);
    }

    /// It's a record of what someone listens to, so that isn't added to.
    #[test]
    fn when_not_remembering_nothing_new_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("podcasts.db");
        let podcasts = Podcasts::fixed(Some(path.clone()), false);
        podcasts.note_at(1, &heard("gb", "https://a.com/"), NOW);
        assert!(!path.exists());
        // Known until Transclip closes.
        assert_eq!(urls(&podcasts.one(1).unwrap().now), ["https://a.com/"]);
        assert_eq!(podcasts.kept().unwrap(), []);
        assert_eq!(Podcasts::fixed(Some(path.clone()), false).one(1), None);
        // Nor is one that's in the file from before touched. What's found out is
        // known until Transclip closes.
        Podcasts::fixed(Some(path.clone()), true).note_at(2, &heard("gb", "https://b.com/"), NOW);
        let before = std::fs::read(&path).unwrap();
        podcasts.note_at(2, &heard("gb", "https://b.com/new"), NOW + 86_400);
        assert_eq!(urls(&podcasts.one(2).unwrap().now), ["https://b.com/new"]);
        assert_eq!(std::fs::read(&path).unwrap(), before);
        // With nothing new found out, the address in the file still goes.
        Podcasts::fixed(Some(path.clone()), true).note_at(3, &heard("gb", "https://c.com/"), NOW);
        let same = Heard {
            apple: None,
            ..heard("gb", "https://c.com/")
        };
        podcasts.note_at(3, &same, NOW + 86_400);
        assert_eq!(urls(&podcasts.one(3).unwrap().now), ["https://c.com/"]);
    }

    /// One a person has changed is looked after all the same, but it's nobody's
    /// business when it was used.
    #[test]
    fn without_remembering_yours_is_noted_without_when() {
        let (_dir, path) = with_yours();
        let podcasts = Podcasts::fixed(Some(path.clone()), false);
        let mut said = heard("us", "https://new.com/");
        said.feeds.insert(0, ("https://mine.com/a".into(), None));
        podcasts.note_at(1, &said, NOW + 3 * 86_400 + 12_345);
        let one = podcasts.one(1).unwrap();
        assert_eq!(urls(&one.now), ["https://mine.com/a", "https://new.com/"]);
        assert_eq!((one.now[0].failures, one.listed), (1, Some(7)));
        assert_eq!(one.last, None);
        let db = Connection::open(&path).unwrap();
        let times: String = db
            .query_row(
                "SELECT group_concat(concat_ws(',', since, until, asked_at, tried_at, worked_at), ' ')
                 FROM addresses WHERE whose = 'apple'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        // To the day, and when Apple's changed at that.
        let day = (NOW + 3 * 86_400 + 12_345) / 86_400 * 86_400;
        assert_eq!(times, format!("{NOW},{day} {day},{day}"));
        // And of one that didn't answer, so that it isn't waited for each time.
        let tried = "SELECT concat_ws(',', tried_at, worked_at) FROM addresses WHERE whose = 'you'";
        let tried: String = db.query_row(tried, [], |r| r.get(0)).unwrap();
        assert_eq!(tried, day.to_string());
    }

    /// Two Transclips open: a no said in one is heard in the other, which
    /// doesn't bring back what was forgotten.
    #[test]
    fn a_no_said_in_another_transclip_is_heard() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("podcasts.db");
        let says = Arc::new(AtomicBool::new(true));
        let asks = || {
            let says = says.clone();
            Podcasts::open(Some(path.clone()), Box::new(move || says.load(Relaxed)))
        };
        let (mut here, there) = (asks(), asks());
        there.note_at(1, &heard("gb", "https://a.com/"), NOW);
        assert_eq!(here.kept().unwrap().len(), 1);
        says.store(false, Relaxed);
        here.forget_used().unwrap();
        there.note_at(1, &heard("gb", "https://a.com/"), NOW);
        there.note_at(2, &heard("gb", "https://b.com/"), NOW);
        assert_eq!(here.kept().unwrap(), []);
        // And a no that couldn't be written down stands where it was said.
        says.store(true, Relaxed);
        here.said_to_remember(false);
        here.note_at(1, &heard("gb", "https://a.com/"), NOW);
        assert_eq!(here.kept().unwrap(), []);
        here.said_to_remember(true);
        here.note_at(1, &heard("gb", "https://a.com/"), NOW);
        assert_eq!(here.kept().unwrap().len(), 1);
    }

    /// The addresses in use, and the earlier ones, by the last piece of each.
    /// Yours are marked "*", and one that isn't confirmed "?".
    fn order(podcasts: &Podcasts) -> (String, String) {
        let one = podcasts.one(1).unwrap();
        let said = |all: &[Source]| {
            let each = all.iter().map(|s| {
                let name = s.url.rsplit('/').next().unwrap();
                let yours = if s.whose == Whose::You { "*" } else { "" };
                let sure = if s.confirmed { "" } else { "?" };
                format!("{name}{yours}{sure}")
            });
            each.collect::<Vec<_>>().join(" ")
        };
        (said(&one.now), said(&one.earlier))
    }

    fn first(name: &str) -> Change {
        Change::First {
            url: format!("https://s.com/{name}"),
            confirmed: false,
        }
    }

    fn another(name: &str) -> Change {
        Change::Another {
            url: format!("https://s.com/{name}"),
            confirmed: true,
        }
    }

    #[test]
    fn each_change_leaves_the_order_as_said() {
        let dir = tempfile::tempdir().unwrap();
        let podcasts = Podcasts::fixed(Some(dir.path().join("podcasts.db")), true);
        podcasts.note_at(1, &heard("gb", "https://s.com/A"), NOW);
        let id = |name: &str| {
            let one = podcasts.one(1).unwrap();
            let mut all = one.now.iter().chain(&one.earlier);
            all.find(|s| s.url.ends_with(name)).unwrap().id
        };
        let mut at = NOW;
        let mut change = |what: Change| {
            at += 60;
            podcasts.change_at(1, what, at).unwrap();
            order(&podcasts)
        };
        let is = |now: &str, earlier: &str| (now.to_string(), earlier.to_string());
        // Apple's is second, and yours that was first is an earlier one.
        assert_eq!(change(first("b")), is("b*? A", ""));
        assert_eq!(change(first("c")), is("c*? A", "b*?"));
        // Before Apple's, in the order they came.
        assert_eq!(change(another("d")), is("c*? d* A", "b*?"));
        assert_eq!(change(another("e")), is("c*? d* e* A", "b*?"));
        // One that's there already isn't there twice.
        assert_eq!(change(another("d")), is("c*? d* e* A", "b*?"));
        assert_eq!(change(first("e")), is("e*? d* A", "c*? b*?"));
        let to = |id, to| Change::Move { id, to };
        assert_eq!(change(to(id("A"), 0)), is("A e*? d*", "c*? b*?"));
        assert_eq!(change(to(id("A"), 1)), is("e*? A d*", "c*? b*?"));
        assert_eq!(change(to(id("e"), 9)), is("A d* e*?", "c*? b*?"));
        // After Apple's, if that isn't the last.
        assert_eq!(change(another("f")), is("A d* e*? f*", "c*? b*?"));
        assert_eq!(
            change(Change::Remove(id("d"))),
            is("A e*? f*", "d* c*? b*?")
        );
        assert_eq!(
            change(Change::DropEarlier(id("c"))),
            is("A e*? f*", "d* b*?")
        );
        let restore = Change::Restore {
            id: id("d"),
            confirmed: true,
        };
        assert_eq!(change(restore), is("d* A e*? f*", "b*?"));
        assert_eq!(change(Change::UseApples), is("A e*? f*", "d* b*?"));
        assert_eq!(change(Change::Automatic), is("A", "f* e*? d* b*?"));
        // The one Apple gives, by its address: it's Apple's still.
        assert_eq!(change(first("b")), is("b*? A", "f* e*? d*"));
        assert_eq!(change(first("A")), is("A", "b*? f* e*? d*"));
        assert_eq!(change(another("A")), is("A", "b*? f* e*? d*"));
        assert!(podcasts.one(1).unwrap().yours);
    }

    #[test]
    fn one_added_is_kept_with_remembering_off() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("podcasts.db");
        let podcasts = Podcasts::fixed(Some(path.clone()), false);
        podcasts.add(1, &heard("gb", "https://a.com/")).unwrap();
        // Used since, with only how its address did noted of that.
        podcasts.note_at(1, &heard("gb", "https://a.com/"), NOW);
        drop(podcasts);
        let podcasts = Podcasts::fixed(Some(path), false);
        assert_eq!(podcasts.forget_used().unwrap(), 0);
        let one = podcasts.kept().unwrap().remove(0);
        assert_eq!(urls(&one.now), ["https://a.com/"]);
        assert_eq!((one.yours, one.on, one.last), (true, true, None));
        // With no feed, there's still somewhere to put an address.
        let bare = Heard {
            country: "gb".into(),
            name: Some("Bare".into()),
            ..Heard::default()
        };
        podcasts.add(2, &bare).unwrap();
        podcasts.change(2, first("b")).unwrap();
        let two = podcasts.one(2).unwrap();
        assert_eq!((two.name.as_str(), two.now.len()), ("Bare", 1));
        // With nowhere to keep it, that's said.
        assert!(Podcasts::fixed(None, true).add(1, &bare).is_err());
    }

    #[test]
    fn what_cannot_be_changed_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let podcasts = Podcasts::fixed(Some(dir.path().join("podcasts.db")), true);
        podcasts.note_at(1, &heard("gb", "https://s.com/A"), NOW);
        podcasts.change(1, first("b")).unwrap();
        let one = podcasts.one(1).unwrap();
        let (mine, apples) = (one.now[0].id, one.now[1].id);
        for (show, what) in [
            (1, Change::Remove(apples)),
            (1, Change::Remove(99)),
            (1, Change::Move { id: 99, to: 0 }),
            // In use, or not there.
            (1, Change::DropEarlier(mine)),
            (1, Change::DropEarlier(99)),
            (
                1,
                Change::Restore {
                    id: mine,
                    confirmed: false,
                },
            ),
            (2, first("b")),
            (2, Change::Automatic),
        ] {
            let said = format!("{what:?}");
            assert!(podcasts.change(show, what).is_err(), "{said}");
            assert_eq!(order(&podcasts), ("b*? A".into(), "".into()), "{said}");
        }
        assert_eq!(podcasts.one(2), None);
        // Another podcast's address can't be changed as if it were this one's.
        podcasts.note_at(2, &heard("gb", "https://s.com/Z"), NOW);
        assert!(podcasts.change(2, Change::Remove(mine)).is_err());
        assert!(
            podcasts
                .change(2, Change::Move { id: mine, to: 0 })
                .is_err()
        );
        assert_eq!(order(&podcasts).0, "b*? A");
    }

    /// With remembering off, what's been found out since is only in memory, with
    /// ids of its own.
    #[test]
    fn a_page_is_about_what_is_in_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("podcasts.db");
        let podcasts = Podcasts::fixed(Some(path.clone()), true);
        for (n, name) in ["A", "B", "C"].iter().enumerate() {
            let feed = format!("https://s.com/{name}");
            podcasts.note_at(1, &heard("gb", &feed), NOW + n as i64);
        }
        let there = podcasts.one(1).unwrap();
        let podcasts = Podcasts::fixed(Some(path), false);
        podcasts.note_at(1, &heard("gb", "https://s.com/Z"), NOW + 9);
        assert_eq!(urls(&podcasts.one(1).unwrap().now), ["https://s.com/Z"]);
        assert_eq!(podcasts.listed(1), Some(there));
        assert_eq!(podcasts.listed(2), None);
    }

    /// Apple's old one, once it's a person's choice, is theirs: Apple giving
    /// another doesn't take it away.
    #[test]
    fn restoring_an_address_of_apples_makes_it_yours() {
        let dir = tempfile::tempdir().unwrap();
        let podcasts = Podcasts::fixed(Some(dir.path().join("podcasts.db")), true);
        for (n, name) in ["A", "B"].iter().enumerate() {
            let at = NOW + n as i64;
            podcasts.note_at(1, &heard("gb", &format!("https://s.com/{name}")), at);
        }
        assert_eq!(order(&podcasts), ("B".into(), "A".into()));
        let id = podcasts.one(1).unwrap().earlier[0].id;
        podcasts
            .change(
                1,
                Change::Restore {
                    id,
                    confirmed: false,
                },
            )
            .unwrap();
        assert_eq!(order(&podcasts), ("A*? B".into(), "".into()));
        podcasts.note_at(1, &heard("gb", "https://s.com/C"), NOW + 9);
        assert_eq!(order(&podcasts), ("A*? C".into(), "B".into()));
        // Even that one, again.
        podcasts.note_at(1, &heard("gb", "https://s.com/A"), NOW + 10);
        assert_eq!(order(&podcasts), ("A*? A".into(), "C B".into()));
    }

    /// Only a person takes away what a person set, and by saying so.
    #[test]
    fn every_earlier_one_of_yours_is_kept_and_five_of_apples() {
        let dir = tempfile::tempdir().unwrap();
        let podcasts = Podcasts::fixed(Some(dir.path().join("podcasts.db")), true);
        for (n, name) in "bcdefghijk".chars().enumerate() {
            let at = NOW + 2 * n as i64;
            let feed = format!("https://s.com/{}", name.to_uppercase());
            podcasts.note_at(1, &heard("gb", &feed), at);
            let change = first(&name.to_string());
            podcasts.change_at(1, change, at + 1).unwrap();
        }
        let count = |of: Whose| {
            let earlier = podcasts.one(1).unwrap().earlier;
            earlier.iter().filter(|s| s.whose == of).count()
        };
        assert_eq!(order(&podcasts).0, "k*? K");
        assert_eq!((count(Whose::You), count(Whose::Apple)), (9, EARLIER));
        podcasts.change_at(1, Change::Automatic, NOW + 99).unwrap();
        assert_eq!((count(Whose::You), count(Whose::Apple)), (10, EARLIER));
        let oldest = podcasts.one(1).unwrap().earlier;
        let oldest = oldest.iter().find(|s| s.url.ends_with("/b")).unwrap().id;
        podcasts.change(1, Change::DropEarlier(oldest)).unwrap();
        assert_eq!(count(Whose::You), 9);
    }

    #[test]
    fn trouble_that_has_passed_leaves_nothing_half_written() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("podcasts.db");
        std::fs::write(&path, [b'?'; 100]).unwrap();
        let podcasts = Podcasts::fixed(Some(path.clone()), true);
        assert_eq!(podcasts.one(1), None);
        podcasts.note_at(1, &heard("gb", "https://a.com/"), NOW);
        assert_eq!(urls(&podcasts.one(1).unwrap().now), ["https://a.com/"]);
        std::fs::remove_file(&path).unwrap();
        // It's looked for again, so that it's written down with its address.
        assert_eq!(podcasts.one(1), None);
        podcasts.note_at(1, &heard("gb", "https://a.com/"), NOW);
        assert_eq!(urls(&podcasts.kept().unwrap()[0].now), ["https://a.com/"]);
    }

    #[test]
    fn one_used_before_remembering_is_written_down_whole_the_next_time() {
        let dir = tempfile::tempdir().unwrap();
        let podcasts = Podcasts::fixed(Some(dir.path().join("podcasts.db")), false);
        podcasts.note_at(1, &heard("gb", "https://a.com/"), NOW);
        assert!(podcasts.one(1).is_some());
        let podcasts = Podcasts {
            remember: Box::new(|| true),
            ..podcasts
        };
        assert_eq!(podcasts.one(1), None);
        podcasts.note_at(1, &heard("gb", "https://a.com/"), NOW);
        assert_eq!(urls(&podcasts.one(1).unwrap().now), ["https://a.com/"]);
        assert_eq!(podcasts.kept().unwrap().len(), 1);
    }

    #[test]
    fn forgetting_leaves_yours() {
        let (_dir, path) = with_yours();
        let podcasts = Podcasts::fixed(Some(path.clone()), true);
        for show in 2..=4 {
            podcasts.note_at(show, &heard("gb", "https://a.com/"), NOW);
        }
        // Turned off, or added, by a person, with no address of theirs.
        let db = database::open(&path, &STEPS).unwrap();
        db.execute("UPDATE podcasts SET yours = 1, used = 0 WHERE show = 2", [])
            .unwrap();
        db.execute("UPDATE podcasts SET yours = 0 WHERE show = 1", [])
            .unwrap();
        let yours = podcasts.one(1);
        assert_eq!(podcasts.forget_used().unwrap(), 2);
        let left: Vec<u64> = podcasts.kept().unwrap().iter().map(|p| p.show).collect();
        assert_eq!(left, [1, 2]);
        assert_eq!(podcasts.one(1), yours);
        let addresses: i64 = db
            .query_row("SELECT count(*) FROM addresses", [], |r| r.get(0))
            .unwrap();
        assert_eq!(addresses, 3);
        // Nor is what was only known until Transclip closes.
        let podcasts = Podcasts::fixed(Some(path), false);
        podcasts.note_at(9, &heard("gb", "https://a.com/"), NOW);
        assert_eq!(podcasts.forget_used().unwrap(), 0);
        assert_eq!(podcasts.one(9), None);
        // With no file there's nothing to forget, and none is made.
        assert_eq!(Podcasts::fixed(None, false).forget_used().unwrap(), 0);
    }

    #[test]
    fn apples_new_address_replaces_apples_old_one() {
        let podcasts = Podcasts::fixed(None, false);
        for (day, feed) in ["a", "b", "c", "d", "e", "f", "g"].iter().enumerate() {
            let feed = format!("https://{feed}.com/");
            podcasts.note_at(1, &heard("gb", &feed), NOW + day as i64 * 86_400);
        }
        let one = podcasts.one(1).unwrap();
        assert_eq!(urls(&one.now), ["https://g.com/"]);
        // Five at most.
        assert_eq!(
            urls(&one.earlier),
            [
                "https://f.com/",
                "https://e.com/",
                "https://d.com/",
                "https://c.com/",
                "https://b.com/"
            ]
        );
        assert!(one.earlier.iter().all(|s| s.until.is_some()));
        // One that comes back is the same one again.
        podcasts.note_at(1, &heard("gb", "https://e.com/"), NOW + 8 * 86_400);
        let one = podcasts.one(1).unwrap();
        assert_eq!(urls(&one.now), ["https://e.com/"]);
        assert_eq!((one.now[0].until, one.earlier.len()), (None, 5));
        assert_eq!(one.earlier[0].url, "https://g.com/");
    }

    #[test]
    fn how_each_address_went_is_noted() {
        let podcasts = Podcasts::fixed(None, false);
        podcasts.note_at(1, &heard("gb", "https://a.com/"), NOW);
        let failed = Heard {
            name: None,
            apple: None,
            feeds: vec![("https://a.com/".into(), None)],
            last: Some("couldn't check"),
            ..heard("gb", "")
        };
        podcasts.note_at(1, &failed, NOW + 60);
        podcasts.note_at(1, &failed, NOW + 120);
        let one = podcasts.one(1).unwrap();
        assert_eq!(one.now[0].failures, 2);
        assert_ne!(one.now[0].tried, one.now[0].worked);
        // What was known of its feed still is.
        assert_eq!((one.listed, one.name.as_str()), (Some(7), "Harbour Lights"));
        assert_eq!(one.last.unwrap().1, "couldn't check");
        podcasts.note_at(1, &heard("gb", "https://a.com/"), NOW + 180);
        assert_eq!(podcasts.one(1).unwrap().now[0].failures, 0);
    }

    /// Everything Transclip does by itself comes through `note`.
    #[test]
    fn noting_never_touches_an_address_you_set() {
        let (_dir, path) = with_yours();
        let podcasts = Podcasts::fixed(Some(path.clone()), true);
        let db = database::open(&path, &STEPS).unwrap();
        // More of yours, no longer used, than are kept of Apple's.
        for n in 0..EARLIER + 2 {
            db.execute(
                "INSERT INTO addresses (show, url, whose, since, until) VALUES (1, ?1, 'you', 1, 2)",
                [format!("https://mine.com/{n}")],
            )
            .unwrap();
        }
        // Each with everything a mistake could change.
        let yours = || -> Vec<String> {
            db.prepare(
                "SELECT concat_ws(' ', id, url, place, confirmed, since, until, asked_at)
                 FROM addresses WHERE whose = 'you' ORDER BY id",
            )
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
        };
        let before = yours();
        assert_eq!(before.len(), EARLIER + 3);
        // Apple's changes, over and over; is the same as yours; and yours fails.
        for feed in ["b", "c", "d", "e", "f", "g", "h"] {
            podcasts.note_at(1, &heard("us", &format!("https://{feed}.com/")), NOW);
        }
        podcasts.note_at(1, &heard("us", "https://mine.com/a"), NOW);
        let mut failed = heard("us", "https://z.com/");
        failed.feeds.insert(0, ("https://mine.com/a".into(), None));
        podcasts.note_at(1, &failed, NOW);
        assert_eq!(yours(), before);
        let one = podcasts.one(1).unwrap();
        assert_eq!(urls(&one.now), ["https://mine.com/a", "https://z.com/"]);
        assert_eq!((one.now[0].failures, one.yours, one.on), (1, true, true));
    }

    #[test]
    fn two_at_once_both_keep_what_they_wrote() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("podcasts.db");
        let started = std::time::Instant::now();
        std::thread::scope(|s| {
            for one in 0..2 {
                let path = path.clone();
                s.spawn(move || {
                    let podcasts = Podcasts::fixed(Some(path), true);
                    for n in 0..20 {
                        podcasts.note_at(n * 2 + one, &heard("gb", "https://a.com/"), NOW);
                    }
                    assert_eq!(podcasts.trouble(), None);
                });
            }
        });
        assert_eq!(
            Podcasts::fixed(Some(path.clone()), false)
                .kept()
                .unwrap()
                .len(),
            40
        );
        // While another program has it all to itself, one episode waits for it
        // once, and what's found out is still known.
        let other = database::open(&path, &STEPS).unwrap();
        other
            .pragma_update(None, "locking_mode", "EXCLUSIVE")
            .unwrap();
        other
            .execute("UPDATE podcasts SET country = 'gb'", [])
            .unwrap();
        let podcasts = Podcasts::fixed(Some(path), true);
        let waiting = std::time::Instant::now();
        assert_eq!(podcasts.one(100), None);
        podcasts.note_at(100, &heard("gb", "https://a.com/"), NOW);
        let waited = waiting.elapsed();
        assert!(
            waited < std::time::Duration::from_millis(1900),
            "{waited:?}"
        );
        assert_eq!(
            podcasts.trouble().as_deref(),
            Some("another program is using it")
        );
        assert!(podcasts.one(100).is_some());
        assert!(started.elapsed() < std::time::Duration::from_secs(30));
    }

    #[cfg(unix)]
    #[test]
    fn only_its_owner_can_read_the_file() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, path) = with_yours();
        // Held open, so what SQLite puts beside it is there too.
        let db = database::open(&path, &STEPS).unwrap();
        db.execute("UPDATE podcasts SET name = 'x'", []).unwrap();
        let mut seen = 0;
        for file in std::fs::read_dir(dir.path()).unwrap() {
            let file = file.unwrap();
            let mode = file.metadata().unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "{:?}", file.file_name());
            seen += 1;
        }
        assert_eq!(seen, 3);
    }
}
