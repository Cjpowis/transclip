//! A file of Transclip's own on this computer, kept with SQLite: only for its
//! user to read, and brought up to date as it's opened.

use std::cell::Cell;
use std::path::Path;
use std::time::{Duration, Instant};

use rusqlite::{Connection, ErrorCode};

/// Another copy of Transclip may be saving, which takes a moment. Nothing on
/// the screen waits for this more than once.
const WAIT: Duration = Duration::from_secs(1);

/// Why a file couldn't be used, in a few words.
#[derive(Debug)]
pub struct Trouble(pub String);

impl std::fmt::Display for Trouble {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<rusqlite::Error> for Trouble {
    fn from(e: rusqlite::Error) -> Trouble {
        Trouble(match e.sqlite_error_code() {
            Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => {
                "another program is using it".into()
            }
            Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase) => {
                "its file is damaged".into()
            }
            Some(ErrorCode::DiskFull) => "the disk is full".into(),
            Some(ErrorCode::ReadOnly | ErrorCode::PermissionDenied) => {
                "its file can't be changed".into()
            }
            Some(ErrorCode::CannotOpen) => "its file can't be opened".into(),
            _ => e.to_string(),
        })
    }
}

pub type Result<T> = std::result::Result<T, Trouble>;

/// Whether to try again, after a moment, for a file another program has. SQLite
/// can wait by itself, but adds up the sleeps it asks for and not how long they
/// take: on a Mac a second of them took nearly three (28 December 2026).
fn wait(tries: i32) -> bool {
    thread_local! {
        static SINCE: Cell<Option<Instant>> = const { Cell::new(None) };
    }
    if tries == 0 {
        SINCE.set(Some(Instant::now()));
    }
    let more = SINCE.get().is_some_and(|since| since.elapsed() < WAIT);
    if more {
        std::thread::sleep(Duration::from_millis(10));
    }
    more
}

/// Open the one at `path`, making it first if there isn't one.
pub fn open(path: &Path, steps: &[&str]) -> Result<Connection> {
    make_private(path);
    let mut db = Connection::open(path)?;
    db.busy_handler(Some(wait))?;
    // Before anything is changed: a newer one is left as it is.
    not_newer(version(&db)?, steps)?;
    // Not being able to doesn't matter (a file that can't be changed can
    // still be read), unless it's that another program has it.
    let since = Instant::now();
    while let Err(e) = db.pragma_update(None, "journal_mode", "WAL") {
        match e.sqlite_error_code() {
            // Two making it at the same moment: SQLite doesn't wait for that.
            Some(ErrorCode::DatabaseBusy) if since.elapsed() < WAIT => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Some(ErrorCode::DatabaseBusy | ErrorCode::NotADatabase) => return Err(e.into()),
            _ => break,
        }
    }
    // What's deleted is written over.
    db.pragma_update(None, "secure_delete", "ON")?;
    bring_up_to_date(&mut db, steps)?;
    Ok(db)
}

/// One that's gone when Transclip closes.
pub fn in_memory(steps: &[&str]) -> Result<Connection> {
    let mut db = Connection::open_in_memory()?;
    bring_up_to_date(&mut db, steps)?;
    Ok(db)
}

/// Only for this computer's user to read, as far as that can be said. The
/// files SQLite puts beside it are made the same.
fn make_private(path: &Path) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let _ = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path);
        // One that was there already, from a backup maybe.
        use std::os::unix::fs::PermissionsExt;
        if let Ok(file) = std::fs::metadata(path) {
            let mode = file.permissions().mode();
            if mode & 0o077 != 0 {
                let only_mine = std::fs::Permissions::from_mode(mode & 0o700);
                let _ = std::fs::set_permissions(path, only_mine);
            }
        }
    }
}

/// How many of the steps it has had.
fn version(db: &Connection) -> Result<usize> {
    let n: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    Ok(n.max(0) as usize)
}

fn not_newer(has: usize, steps: &[&str]) -> Result<()> {
    if has > steps.len() {
        return Err(Trouble("a newer version of Transclip made it".into()));
    }
    Ok(())
}

/// `steps`: what each version adds, in order. Only ever added to: the file says
/// how many of them it has had.
pub fn bring_up_to_date(db: &mut Connection, steps: &[&str]) -> Result<()> {
    if version(db)? == steps.len() {
        return Ok(());
    }
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    // Another copy of Transclip, maybe a newer one, may have done it meanwhile.
    let has = version(&tx)?;
    not_newer(has, steps)?;
    for step in steps.iter().skip(has) {
        tx.execute_batch(step)?;
    }
    if has < steps.len() {
        tx.pragma_update(None, "user_version", steps.len() as i64)?;
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// SQLite turned one away at once in about 3 of 100 (28 December 2026).
    #[test]
    fn two_can_make_a_file_at_once() {
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    for _ in 0..50 {
                        let dir = tempfile::tempdir().unwrap();
                        let path = dir.path().join("a.db");
                        let make = || open(&path, &["CREATE TABLE a (b)"]).map(|_| ());
                        std::thread::scope(|s| {
                            let both = [s.spawn(make), s.spawn(make)];
                            for one in both {
                                one.join().unwrap().unwrap();
                            }
                        });
                    }
                });
            }
        });
    }

    /// Time after time, and not only the first.
    #[test]
    fn a_file_another_program_has_is_waited_for_about_a_second() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.db");
        let steps = ["CREATE TABLE a (b)"];
        let other = open(&path, &steps).unwrap();
        other
            .pragma_update(None, "locking_mode", "EXCLUSIVE")
            .unwrap();
        other.execute("INSERT INTO a VALUES (1)", []).unwrap();
        for _ in 0..2 {
            let started = Instant::now();
            let e = open(&path, &steps).unwrap_err();
            let waited = started.elapsed();
            assert_eq!(e.to_string(), "another program is using it");
            assert!(waited >= WAIT, "{waited:?}");
            assert!(waited < WAIT * 19 / 10, "{waited:?}");
        }
        // And one that's let go meanwhile is opened.
        let letting_go = std::thread::spawn(move || {
            std::thread::sleep(WAIT / 4);
            drop(other);
        });
        assert!(open(&path, &steps).is_ok());
        letting_go.join().unwrap();
    }
}
