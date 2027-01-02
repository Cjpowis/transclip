//! The bin: transcripts that have been deleted, kept whole in a table of their
//! own until their time is up. Nothing in it is listed, counted or found by a
//! search. What's wiped from it is gone for good.

use rusqlite::{Connection, OptionalExtension, params};

use super::{BREAK, History, Mark, Result, blocks, cleaned, known, pinned, set_pinned, taken};
use super::{VideoKey, unpin_gone};
use crate::dates::{Day, When};
use crate::look::Strand;
use crate::platform::Site;
use crate::text::Block;

/// Every column of `transcripts`, which `bin` has too.
const ALL: &str = "id, mark, video_id, link, title, channel, channel_id, length_seconds,
  clip_from, clip_to, transcribed_at, source, model, language, words, transclip_version,
  body, chosen, video_language, had_nothing";

/// How long what's deleted stays in the bin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Keeping {
    pub days: u32,
    pub months: u32,
    pub years: u32,
    /// In place of those: all of it goes on this day.
    pub until: Option<Day>,
}

impl Default for Keeping {
    fn default() -> Keeping {
        Keeping {
            days: 30,
            months: 0,
            years: 0,
            until: None,
        }
    }
}

impl Keeping {
    /// The day that something deleted on `day` goes; None for never. A date to
    /// empty it on is only for what was deleted before it.
    pub fn goes(&self, day: Day) -> Option<Day> {
        match self.until {
            Some(until) if until > day => Some(until),
            Some(_) => Keeping::default().goes(day),
            None if self.days + self.months + self.years == 0 => None,
            None => Some(day.plus(self.days, self.months, self.years)),
        }
    }
}

impl Keeping {
    /// What's said once something has been deleted.
    pub fn until_when(&self, today: Day) -> String {
        match self.goes(today) {
            Some(day) => format!("In the bin until {}.", day.full()),
            None => "In the bin until you empty it.".into(),
        }
    }
}

/// One that's in the bin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binned {
    pub id: i64,
    pub title: String,
    pub words: usize,
    /// When it was deleted.
    pub when: When,
    pub site: Site,
    /// What it is, if it's a person's own.
    pub own: Option<Strand>,
}

impl History {
    /// Put these in the bin, all at once. Any that have gone are no trouble.
    pub fn bin_ids(&self, ids: &[i64]) -> Result<()> {
        self.change_bin(ids, |tx| {
            let pins = pinned(tx)?;
            for id in ids {
                let video: Option<String> = tx
                    .query_row(
                        "SELECT video_id FROM transcripts WHERE id = ?1",
                        [id],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(video) = video else { continue };
                tx.execute(
                    &format!(
                        "INSERT INTO bin ({ALL}, deleted_at, pinned)
                         SELECT {ALL}, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'), ?2
                         FROM transcripts WHERE id = ?1"
                    ),
                    params![id, pins.contains(&video)],
                )?;
                tx.execute("DELETE FROM transcripts WHERE id = ?1", [id])?;
                tx.execute("DELETE FROM transcript_search WHERE rowid = ?1", [id])?;
            }
            // The index only notes that they've gone until it's next tidied.
            tx.execute(
                "INSERT INTO transcript_search (transcript_search) VALUES ('optimize')",
                [],
            )?;
            unpin_gone(tx)
        })
    }

    /// Every copy of a video, the last made first.
    pub fn ids_of(&self, video: &str) -> Result<Vec<i64>> {
        let open = self.lock();
        let mut query = open
            .db
            .prepare("SELECT id FROM transcripts WHERE video_id = ?1 ORDER BY id DESC")?;
        let rows = query.query_map([video], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The same for one, if it's still the one that's meant.
    pub fn bin(&self, mark: &Mark) -> Result<()> {
        match self.mark(mark.id)? {
            Some(there) if there == *mark => self.bin_ids(&[mark.id]),
            _ => Ok(()),
        }
    }

    /// Put these back as they were: found by a search again, and pinned if
    /// their video was.
    pub fn restore(&self, ids: &[i64]) -> Result<()> {
        self.change_bin(ids, |tx| {
            let mut pins = pinned(tx)?;
            for id in ids {
                let there = tx
                    .query_row(
                        "SELECT title, body, video_id, pinned FROM bin WHERE id = ?1",
                        [id],
                        |r| {
                            Ok((
                                r.get::<_, String>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, String>(2)?,
                                r.get::<_, bool>(3)?,
                            ))
                        },
                    )
                    .optional()?;
                let Some((title, body, video, was_pinned)) = there else {
                    continue;
                };
                // Another copy may have been chosen since.
                let sql = format!(
                    "INSERT INTO transcripts ({ALL}) SELECT {} FROM bin WHERE id = ?1",
                    ALL.replace(
                        "chosen",
                        "chosen AND NOT EXISTS (SELECT 1 FROM transcripts AS t
                           WHERE t.video_id = bin.video_id AND t.chosen <> 0)"
                    )
                    .replace(
                        "transcribed_at",
                        "strftime('%Y-%m-%dT%H:%M:%SZ', transcribed_at, ?2)"
                    )
                );
                // One made again in the second it was made in has that time, so
                // it goes just before.
                (0..600)
                    .map(|earlier| tx.execute(&sql, params![id, format!("-{earlier} seconds")]))
                    .find(|done| !matches!(done, Err(e) if taken(e)))
                    .unwrap_or(Err(rusqlite::Error::InvalidQuery))?;
                let paragraphs = blocks(&body)?;
                let words: Vec<&str> = paragraphs.iter().map(Block::words).collect();
                tx.execute(
                    "INSERT INTO transcript_search (rowid, title, text) VALUES (?1, ?2, ?3)",
                    params![id, title, words.join(BREAK)],
                )?;
                tx.execute("DELETE FROM bin WHERE id = ?1", [id])?;
                if was_pinned && !pins.contains(&video) {
                    pins.push(video);
                    set_pinned(tx, &pins)?;
                }
            }
            Ok(())
        })
    }

    /// Wipe these from the bin, for good.
    pub fn wipe(&self, ids: &[i64]) -> Result<()> {
        self.change_bin(ids, |tx| {
            for id in ids {
                tx.execute("DELETE FROM bin WHERE id = ?1", [id])?;
            }
            Ok(())
        })
    }

    /// Wipe those whose time is up. How many there were.
    pub fn clear_out(&self, keeping: &Keeping) -> Result<usize> {
        let today = self.today()?;
        let due: Vec<i64> = self
            .binned()?
            .iter()
            .filter(|b| keeping.goes(b.when.day).is_some_and(|day| day <= today))
            .map(|b| b.id)
            .collect();
        self.wipe(&due)?;
        Ok(due.len())
    }

    /// What's in the bin, the last deleted first.
    pub fn binned(&self) -> Result<Vec<Binned>> {
        self.in_bin("1 OR ?1 IS NULL", None)
    }

    /// The last copy of this video that was deleted, if it's in the bin.
    pub fn binned_of(&self, video: &VideoKey) -> Result<Option<Binned>> {
        let found = self.in_bin("video_id = ?1", Some(video.as_str()))?;
        Ok(found.into_iter().next())
    }

    /// Whether one of this video that was paid for is in the bin.
    pub fn paid_in_bin(&self, video: &VideoKey) -> Result<bool> {
        let open = self.lock();
        let mut query = open
            .db
            .prepare("SELECT model FROM bin WHERE video_id = ?1 AND model IS NOT NULL")?;
        let models = query.query_map([video.as_str()], |r| r.get::<_, String>(0))?;
        let models = models.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(models.iter().any(|m| crate::scribe::who(m).is_some()))
    }

    /// Every copy of this video that's in the bin.
    pub fn binned_ids(&self, video: &VideoKey) -> Result<Vec<i64>> {
        let found = self.in_bin("video_id = ?1", Some(video.as_str()))?;
        Ok(found.iter().map(|b| b.id).collect())
    }

    fn in_bin(&self, which: &str, video: Option<&str>) -> Result<Vec<Binned>> {
        let open = self.lock();
        let mut query = open.db.prepare(&format!(
            "SELECT id, title, words, strftime('%Y-%m-%d %H:%M', deleted_at, 'localtime'),
               video_id, link
             FROM bin WHERE {which} ORDER BY deleted_at DESC, id DESC"
        ))?;
        let rows = query.query_map([video], |r| {
            let Some(when) = super::when(r, 3)? else {
                return Ok(None);
            };
            let key = VideoKey(r.get(4)?);
            let link = cleaned(r, 5)?;
            Ok(Some(Binned {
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

    /// All of it or none.
    fn change_bin(&self, ids: &[i64], change: impl Fn(&Connection) -> Result<()>) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let mut open = self.lock_to_write()?;
        let tx = open
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        change(&tx)?;
        tx.commit()?;
        open.all_in_one_file();
        Ok(())
    }
}
