//! Making what's wanted of files, a thing at a time: their words, their audio,
//! and what's joined of them. Each is kept as soon as it's ready, so stopping
//! loses nothing that's done.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use anyhow::Result;

use crate::files::{Chosen, Files, Plan};
use crate::history::{Video, VideoKey};
use crate::keep::Keep;
use crate::library::{Cleared, Item, Kind, Library};
use crate::look::Strand;
use crate::made::{Made, What};
use crate::paid::{About, Paid, Seen};
use crate::saver::Papers;
use crate::saving::{self, Saving};
use crate::scribe::{self, Model, Scribe};
use crate::show::{Job, JobState, Show, Stage};
use crate::spoken::Spoken;
use crate::text::{self, Block};
use crate::{
    OnDisk, Source, Transcript, by_which, cleanup, hear_with, media, plain, saver, show, transcribe,
};

/// One thing to make, and which of the files it's from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// From another drive.
    Copy(usize),
    Words(usize),
    /// Those of them all, in one.
    AllWords,
    Audio(usize),
    AllAudio,
    AllVideo,
}

/// What there is to do, in order. `new`: those with no transcript yet.
pub fn steps(plan: &Plan, new: &[usize]) -> Vec<Step> {
    let mut steps: Vec<Step> = plan.copied.iter().map(|i| Step::Copy(*i)).collect();
    // Joined before their words are made, as that can cost money.
    steps.extend((!plan.video_joined.is_empty()).then_some(Step::AllVideo));
    steps.extend((!plan.audio_joined.is_empty()).then_some(Step::AllAudio));
    steps.extend(new.iter().map(|i| Step::Words(*i)));
    steps.extend((!plan.words_joined.is_empty()).then_some(Step::AllWords));
    steps.extend(plan.audio.iter().map(|i| Step::Audio(*i)));
    steps
}

impl Step {
    pub fn job(self, page: &Files, plan: &Plan) -> Job {
        let title = |i: usize| page.files[i].title.as_str();
        let (strand, what) = match self {
            Step::Copy(i) => (
                match page.files[i].facts.picture {
                    Some(_) => Strand::Video,
                    None => Strand::Audio,
                },
                format!("Copy of {}", title(i)),
            ),
            Step::Words(i) => (Strand::Words, format!("Words of {}", title(i))),
            Step::AllWords => (Strand::Words, "All their words, in one".into()),
            Step::Audio(i) => (Strand::Audio, format!("Audio of {}", title(i))),
            Step::AllAudio => {
                let films = plan.audio_joined.iter();
                let films = films.filter(|i| page.files[**i].facts.picture.is_some());
                let n = plan.audio_joined.len();
                let what = match films.count() {
                    0 => format!("Join the {n} recordings"),
                    _ => format!("Join the sound of the {n} videos"),
                };
                (Strand::Audio, what)
            }
            Step::AllVideo => {
                let n = plan.video_joined.len();
                (Strand::Video, format!("Join the {n} videos"))
            }
        };
        Job {
            strand,
            what,
            state: JobState::Waiting,
        }
    }
}

#[derive(Default)]
pub struct Done {
    pub made: Vec<Made>,
    /// What couldn't be, and why.
    pub failed: Vec<(String, String)>,
    /// Transcripts that were only wanted for those of all in one.
    pub quiet: Vec<Made>,
    /// Those that are longer than they said they were, and by how it is.
    pub longer: Vec<(usize, f64)>,
    /// What there is to say of what was saved beside them.
    pub notes: Vec<String>,
    /// Where it's all been put.
    pub folders: Vec<PathBuf>,
    /// What was paid for that's only here, with History off: until it's left.
    pub seen: Vec<Seen>,
}

/// What's needed to make them.
pub struct Making<'a> {
    pub keep: &'a Keep,
    pub saving: &'a Saving,
    pub library: &'a Library,
    /// Up to where the list of recent files has been cleared.
    pub cleared: Option<&'a Cleared>,
    pub page: &'a Files,
    pub plan: &'a Plan,
    /// To send them, rather than listen here.
    pub scribe: Option<&'a Scribe>,
    /// What's been made so far, to be there even if it's stopped.
    pub made: &'a Mutex<Done>,
}

/// What's known of a file's words.
enum Heard {
    /// They're in History, or haven't been asked for.
    Before,
    Now(Vec<Block>, Spoken),
    /// They couldn't be made.
    Not,
}

/// As it goes from one to the next.
struct Going {
    /// Where each file is, once it's been copied in.
    paths: Vec<PathBuf>,
    heard: Vec<Heard>,
    loaded: Option<transcribe::Loaded>,
    /// One was sent and it went wrong, so no more are.
    refused: bool,
}

impl Making<'_> {
    /// Make them all. An error only if it's stopped.
    pub fn all(&self, steps: &[Step], show: &Show) -> Result<()> {
        let files = &self.page.files;
        let mut going = Going {
            paths: files.iter().map(|f| f.path.clone()).collect(),
            heard: files.iter().map(|_| Heard::Before).collect(),
            loaded: None,
            refused: false,
        };
        for (n, step) in steps.iter().enumerate() {
            show.carry_on()?;
            show.job(
                n,
                JobState::Working {
                    share: None,
                    detail: String::new(),
                },
            );
            // It takes up a lot of memory, so not for longer than it's needed.
            if !steps[n..].iter().any(|s| matches!(s, Step::Words(_))) {
                going.loaded = None;
            }
            let done = self.one(*step, n, &mut going, show);
            if done.is_err() {
                // Stopped, rather than gone wrong.
                show.carry_on()?;
            }
            show.job(
                n,
                match done {
                    Ok(end) => JobState::Done(end),
                    Err(e) => {
                        let why = format!("{e:#}");
                        let what = step.job(self.page, self.plan).what;
                        self.done(|d| d.failed.push((what, why.clone())));
                        JobState::Failed(why)
                    }
                },
            );
        }
        Ok(())
    }

    fn done(&self, f: impl FnOnce(&mut Done)) {
        f(&mut self.made.lock().unwrap_or_else(PoisonError::into_inner));
    }

    fn keep_made(&self, what: What, joined: bool, key: &VideoKey) -> String {
        let key = key.clone();
        if let What::Kept(item) = &what {
            let folder = item.media.path.parent().unwrap_or(&item.media.path);
            self.put_in(folder);
        }
        let made = Made {
            what,
            joined,
            key,
            text: None,
        };
        let end = made.end();
        self.done(|d| d.made.push(made));
        end
    }

    fn put_in(&self, folder: &Path) {
        self.done(|d| {
            if !d.folders.iter().any(|f| f == folder) {
                d.folders.push(folder.to_path_buf());
            }
        });
    }

    /// Save what's written of one beside it. Where the text is, if it's there.
    /// If it can't be, the words are still kept, and it's said. And whether every
    /// word that was paid for is somewhere.
    fn papers(
        &self,
        key: &VideoKey,
        name: &str,
        joined: bool,
        all: &Papers,
    ) -> (Option<PathBuf>, bool) {
        let which = &self.saving.papers;
        let any = which.text || which.subtitles || which.original || !all.whole;
        if !any {
            return (None, true);
        }
        let (text, said, kept) = match saver::home_of(key, name, joined, self.saving, self.library)
        {
            Ok(folder) => {
                self.put_in(&folder);
                all.save(&folder, which)
            }
            Err(e) => {
                let said = format!("Couldn't save its files: {e:#}.");
                (None, vec![said], all.whole)
            }
        };
        self.done(|d| d.notes.extend(said));
        (text, kept)
    }

    /// Make one of them, and keep it. What to say of it, beside its name.
    fn one(&self, step: Step, n: usize, going: &mut Going, show: &Show) -> Result<String> {
        let files = &self.page.files;
        let mut tell = |share: f64| {
            show.job(
                n,
                JobState::Working {
                    share: Some(share),
                    detail: String::new(),
                },
            );
            show.carry_on()
        };
        Ok(match step {
            Step::Copy(i) => {
                let file = &files[i];
                let item = match self.had(&file.key, kind_of(i, files), None) {
                    Some(item) => item,
                    None => {
                        let piece = self.piece(i, going);
                        saver::copy_in(&piece, self.saving, self.library, &mut tell)?
                    }
                };
                going.paths[i] = item.media.path;
                saving::size(item.media.bytes)
            }
            Step::Words(i) => self.words(i, going, show)?,
            Step::AllWords => self.all_words(going, show)?,
            Step::Audio(i) => {
                let file = &files[i];
                // One that's kept from a link knows more than its file does.
                let kept = self.had(&file.key, Kind::Video, None);
                let kept = kept.filter(|_| file.link.is_some());
                let item = match (self.had(&file.key, Kind::Audio, None), kept) {
                    (Some(item), _) => item,
                    (None, Some(video)) => saver::from_kept(&video, self.saving, self.library)?,
                    (None, None) => saver::from_own(
                        &going.paths[i],
                        &file.key,
                        &file.title,
                        self.saving,
                        self.library,
                    )?,
                };
                self.list(&[i], going);
                self.keep_made(What::Kept(Box::new(item)), false, &file.key)
            }
            Step::AllAudio | Step::AllVideo => {
                let (kind, which) = match step {
                    Step::AllAudio => (Kind::Audio, &self.plan.audio_joined),
                    _ => (Kind::Video, &self.plan.video_joined),
                };
                let name = &self.page.called();
                let pieces: Vec<saver::Piece> =
                    which.iter().map(|i| self.piece(*i, going)).collect();
                // The same files in the same order make the same one.
                let key = self.key_of_all(which);
                let item = match self.had(&key, kind, Some(name)) {
                    Some(item) => item,
                    None => {
                        saver::joined(&pieces, kind, name, self.saving, self.library, &mut tell)?
                    }
                };
                self.list(which, going);
                self.keep_made(What::Kept(Box::new(item)), true, &key)
            }
        })
    }

    fn piece<'a>(&'a self, i: usize, going: &'a Going) -> saver::Piece<'a> {
        let file = &self.page.files[i];
        saver::Piece {
            path: &going.paths[i],
            key: &file.key,
            title: &file.title,
            facts: &file.facts,
            bytes: file.bytes,
        }
    }

    fn key_of_all(&self, which: &[usize]) -> VideoKey {
        let keys: Vec<VideoKey> = which
            .iter()
            .map(|i| self.page.files[*i].key.clone())
            .collect();
        VideoKey::joined(&keys)
    }

    /// One that Transclip has kept already.
    fn had(&self, key: &VideoKey, kind: Kind, title: Option<&str>) -> Option<Item> {
        let all = self.library.of_video(key.as_str()).ok()?;
        all.into_iter().find(|i| {
            i.media.kind == kind
                && i.media.kept
                && title.is_none_or(|t| i.media.title == t)
                && i.there()
        })
    }

    /// They're in the list from then on. If one can't be, what's been made of
    /// it still is.
    fn list(&self, which: &[usize], going: &Going) {
        for i in which {
            let file = &self.page.files[*i];
            let _ = saver::made_from(
                &going.paths[*i],
                &file.key,
                &file.facts,
                self.library,
                self.cleared,
            );
        }
    }

    /// Those that are of the same film, which can be there twice.
    fn same(&self, i: usize) -> impl Iterator<Item = usize> {
        let files = &self.page.files;
        (0..files.len()).filter(move |j| files[*j].key == files[i].key)
    }

    fn words(&self, i: usize, going: &mut Going, show: &Show) -> Result<String> {
        for j in self.same(i) {
            going.heard[j] = Heard::Not;
        }
        if going.refused {
            return Err(plain("It wasn't sent, as the one before it went wrong."));
        }
        let file = &self.page.files[i];
        let one = OnDisk::chosen(file, &going.paths[i]);
        let heard = words_of(&one, &file.facts, self.scribe, &mut going.loaded, show);
        if let Err(e) = &heard {
            going.refused = show.began(Stage::Online);
            if let Some(longer) = e.downcast_ref::<scribe::Longer>() {
                self.done(|d| d.longer.push((i, longer.is)));
            }
        }
        let of = saver::Of {
            key: &one.key,
            title: &one.title,
            site: &one.site,
            whose: one.channel.as_deref(),
        };
        let heard = heard.map_err(|e| of.unread(e))?;
        let (blocks, spoken) = heard.as_ref().map_or_else(Default::default, |h| {
            (h.t.blocks.clone(), h.t.spoken.clone())
        });
        for j in self.same(i) {
            going.heard[j] = Heard::Now(blocks.clone(), spoken.clone());
        }
        let Some(Listened {
            t,
            answer,
            whole,
            paid,
            ..
        }) = heard
        else {
            // It would have been paid for, so it's not to be asked again.
            let model = self.page.model.name();
            let _ = self.library.nothing_said(file.key.as_str(), model);
            return Err(plain("There's nothing said in it."));
        };
        let id = self.save(&t, &one.key, show);
        self.list(&[i], going);
        // What Transclip kept from a link has its words in History.
        let (text, kept) = match (&file.link, answer.as_deref().filter(|_| !whole)) {
            (Some(_), Some(all)) => {
                let (missing, kept) = of.some_missing(all);
                self.done(|d| d.notes.push(missing));
                (None, kept)
            }
            (Some(_), None) => (None, true),
            (None, _) => self.papers_of(i, &t, answer.as_deref(), whole),
        };
        let seen = paid.and_then(|paid| paid.settle(self.keep, &one.key, &t, kept));
        self.done(|d| d.seen.extend(seen));
        let made = Made {
            what: What::Words(Box::new(t), id),
            joined: false,
            key: one.key,
            text,
        };
        let end = made.end();
        // Those that are only wanted for the words of all are kept as well, but
        // they aren't what was asked for.
        self.done(|d| match self.plan.words_each {
            true => d.made.push(made),
            false => d.quiet.push(made),
        });
        Ok(end)
    }

    /// Save what's written of a file: in its own folder, or if it's only wanted
    /// for those of them all, its part of what was paid for in theirs.
    fn papers_of(
        &self,
        i: usize,
        t: &Transcript,
        answer: Option<&[u8]>,
        whole: bool,
    ) -> (Option<PathBuf>, bool) {
        let file = &self.page.files[i];
        let by = self.page.model.name();
        if self.plan.words_each {
            let all = Papers {
                by,
                text: t.clipboard_text(false, false),
                spoken: &t.spoken,
                answer: answer.map(|all| (all, None)),
                whole,
            };
            let joined = saver::is_joined(&file.key, self.library);
            return self.papers(&file.key, &file.title, joined, &all);
        }
        if let Some(answer) = answer {
            let all = Papers {
                by,
                text: String::new(),
                spoken: &Spoken::default(),
                answer: Some((answer, Some(&file.title))),
                whole,
            };
            let key = self.key_of_all(&self.plan.words_joined);
            return (None, self.papers(&key, &self.page.called(), true, &all).1);
        }
        (None, true)
    }

    /// Put the words of them all together, from what each has.
    fn all_words(&self, going: &Going, show: &Show) -> Result<String> {
        let which = &self.plan.words_joined;
        let files = &self.page.files;
        let mut all = Vec::new();
        let mut spoken = Vec::new();
        for i in which {
            let file = &files[*i];
            let (blocks, said) = match &going.heard[*i] {
                Heard::Now(blocks, spoken) => (blocks.clone(), spoken.clone()),
                Heard::Before if file.facts.sound.is_none() || self.silent(file) => {
                    (Vec::new(), Spoken::default())
                }
                Heard::Before => self.had_before(&file.key).ok_or_else(|| {
                    plain(format!("The words of {} couldn't be read.", file.title))
                })?,
                Heard::Not => {
                    let title = &file.title;
                    return Err(plain(format!("The words of {title} couldn't be made.")));
                }
            };
            spoken.push(said);
            all.push((file.title.clone(), file.facts.length, blocks));
        }
        let mut t = together(&self.page.called(), &all)?;
        t.spoken = spoken_together(&all, &spoken);
        let key = self.key_of_all(which);
        let id = self.save(&t, &key, show);
        let parts: Vec<_> = which.iter().map(|i| self.piece(*i, going).part()).collect();
        // Without this its own page can't say what it's from, but it's there.
        let _ = self.library.join(key.as_str(), &parts);
        self.list(which, going);
        let papers = Papers {
            by: self.page.model.name(),
            text: t.clipboard_text(false, false),
            spoken: &t.spoken,
            answer: None,
            whole: true,
        };
        let (text, _) = self.papers(&key, &self.page.called(), true, &papers);
        if t.spoken.is_empty() && self.saving.papers.subtitles {
            self.done(|d| {
                d.notes.push(
                    "There are no subtitles, as some of it was transcribed before Transclip kept when each word is said. Transcribe it again for them."
                        .into(),
                );
            });
        }
        let made = Made {
            what: What::Words(Box::new(t), id),
            joined: true,
            key,
            text,
        };
        let end = made.end();
        self.done(|d| d.made.push(made));
        Ok(end)
    }

    /// Nothing was said in it, the last time.
    fn silent(&self, file: &Chosen) -> bool {
        let (done, model) = (&file.done, &self.page.model);
        done.nothing.contains(model) && !done.made.contains(model)
    }

    /// Its newest transcript by the model that's chosen, in History or still to
    /// be saved there.
    fn had_before(&self, key: &VideoKey) -> Option<(Vec<Block>, Spoken)> {
        already(self.keep, key, self.page.model).map(|(t, _)| (t.blocks, t.spoken))
    }

    /// Keep one in History. Its number there, if it's kept.
    fn save(&self, t: &Transcript, key: &VideoKey, show: &Show) -> Option<i64> {
        let video = Video {
            id: key.clone(),
            link: t.url.clone(),
            channel_id: None,
            language: None,
            had_nothing: Vec::new(),
        };
        cleanup::deliver(|| self.keep.save(t, &video));
        // Another program can have the file for a moment. If it's for longer,
        // it's tried again as each page is shown.
        for _ in 0..TRIES {
            if self.keep.save_waiting() || show.wait(Duration::from_millis(500)).is_err() {
                break;
            }
        }
        self.keep.number_of(key, t)
    }
}

/// How often one that couldn't be saved is tried again before going on.
const TRIES: usize = 4;

/// The newest transcript of a file by a model, and its number in History; or
/// none, if it's still to be saved there.
pub fn already(keep: &Keep, key: &VideoKey, model: Model) -> Option<(Transcript, Option<i64>)> {
    let waiting = keep.waiting(key);
    let by = |t: &Transcript| match t.source {
        Source::Parakeet => Some(Model::Parakeet),
        Source::Online { .. } => Some(Model::ElevenLabs),
        _ => None,
    };
    if let Some(t) = waiting.into_iter().rev().find(|t| by(t) == Some(model)) {
        return Some((t, None));
    }
    let history = keep.kept()?;
    let copies = history.copies(key).ok()?;
    let mine = copies.iter().filter(|c| by_which(c) == Some(model));
    let id = mine.map(|c| c.id).max()?;
    Some((history.saved(id).ok()??.t, Some(id)))
}

/// When each word is said in several files that run on from one to the next.
/// Empty, if it isn't known for one that has any.
pub fn spoken_together(all: &[(String, Option<f64>, Vec<Block>)], spoken: &[Spoken]) -> Spoken {
    let each = text::starts(all).into_iter().zip(all).zip(spoken);
    let with_words = each.filter(|((_, (.., blocks)), _)| !blocks.is_empty());
    let with_words: Vec<(f64, &Spoken)> = with_words
        .map(|((from, _), spoken)| (from, spoken))
        .collect();
    Spoken::together(&with_words).unwrap_or_default()
}

/// The words of several files in one transcript, called `name`: for each, what
/// it's called, how long it is, and its words.
pub fn together(name: &str, all: &[(String, Option<f64>, Vec<Block>)]) -> Result<Transcript> {
    let blocks = text::together(all);
    if !blocks.iter().any(|b| matches!(b, Block::Para { .. })) {
        return Err(plain("There's nothing said in them."));
    }
    let titles: Vec<&str> = all.iter().map(|(title, ..)| title.as_str()).collect();
    Ok(Transcript {
        title: name.to_string(),
        channel: Some(saver::from_so_many(all.len())),
        url: titles.join(", "),
        duration: Some(all.iter().filter_map(|(_, length, _)| *length).sum()),
        source: Source::Joined(all.len()),
        blocks,
        spoken: Default::default(),
    })
}

fn kind_of(i: usize, files: &[crate::files::Chosen]) -> Kind {
    match files[i].facts.picture {
        Some(_) => Kind::Video,
        None => Kind::Audio,
    }
}

/// What was heard in a file.
pub struct Listened {
    pub t: Transcript,
    /// How long it took, in seconds.
    pub took: f64,
    /// All that a service answered with.
    pub answer: Option<Vec<u8>>,
    /// Whether every word in that is in the transcript.
    pub whole: bool,
    /// What was paid for, to be settled once it's saved.
    pub paid: Option<Paid>,
}

/// The words of a file that's here: by listening, or with `scribe` by sending
/// it. None, if nothing's said in it. `loaded`: the
/// speech model, if it is already, and afterwards.
pub fn words_of(
    one: &OnDisk,
    facts: &media::Facts,
    scribe: Option<&Scribe>,
    loaded: &mut Option<transcribe::Loaded>,
    show: &Show,
) -> Result<Option<Listened>> {
    if facts.sound.is_none() {
        return Err(plain("There's no sound in that file."));
    }
    show.video(&one.title, one.channel.as_deref(), facts.length, &one.site);
    show.checking(show::Which::Mac, "Transcribing");
    transcribe::ffmpeg_there()?;
    let tmp = cleanup::TempFolder::new()?;
    let (mut answer, mut whole, mut paid) = (None, true, None);
    let (source, items, spoken, took) = if let Some(scribe) = scribe {
        show.stages(&[Stage::Prepare, Stage::Online]);
        let about = About {
            video: one.video(),
            title: one.title.clone(),
            channel: one.channel.clone(),
            url: one.link.clone(),
            length: facts.length,
            chapters: Vec::new(),
            file: Some(one.file.clone()).filter(|f| f.to_str().is_some()),
            model: scribe.made_by(),
        };
        let (file, long) = (&one.file, facts.length);
        let heard = scribe::transcribe(file, scribe, long, &about, tmp.path(), show)?;
        let model = scribe.made_by();
        let language = heard.language;
        (answer, whole, paid) = (Some(heard.answer), heard.whole, heard.paid);
        let source = Source::Online { model, language };
        (source, heard.items, heard.spoken, heard.took)
    } else {
        let mut stages = Vec::new();
        if transcribe::model_missing() {
            stages.push(Stage::Model);
        }
        stages.extend([Stage::Prepare, Stage::Load, Stage::Transcribe]);
        show.stages(&stages);
        let model = transcribe::ensure_model(show)?;
        show.carry_on()?;
        let (items, took) = hear_with(&one.file, &model, tmp.path(), show, loaded)?;
        let spoken = Spoken::of(&items);
        (Source::Parakeet, items, spoken, took)
    };
    let blocks = text::blocks(&items, &[]);
    if !blocks.iter().any(|b| matches!(b, Block::Para { .. })) {
        if let Some(paid) = paid {
            paid.settled();
        }
        return Ok(None);
    }
    let t = Transcript {
        title: one.title.clone(),
        channel: one.channel.clone(),
        url: one.link.clone(),
        duration: facts.length,
        source,
        blocks,
        spoken,
    };
    Ok(Some(Listened {
        t,
        took,
        answer,
        whole,
        paid,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_there_is_to_do_is_in_order() {
        let plan = Plan {
            words: vec![0, 1, 2],
            words_each: true,
            words_joined: vec![0, 1, 2],
            audio: vec![0, 1],
            audio_joined: vec![0, 1, 2],
            video_joined: vec![0, 1],
            copied: vec![1],
        };
        // The words of the first are there already.
        assert_eq!(
            steps(&plan, &[1, 2]),
            [
                Step::Copy(1),
                Step::AllVideo,
                Step::AllAudio,
                Step::Words(1),
                Step::Words(2),
                Step::AllWords,
                Step::Audio(0),
                Step::Audio(1),
            ]
        );
        assert!(steps(&Plan::default(), &[]).is_empty());
    }
}
