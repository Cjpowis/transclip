//! How a run says what it's doing: as lines in the terminal, with spinners
//! and bars (`--print`, or output going to a file or another program), or
//! by updating what the live screen draws.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use indicatif::ProgressBar;

use crate::library::Kind;
use crate::look::Strand;
use crate::platform::{Platform, Site};
use crate::progress::{self, AMBER, GREEN, MUTED, RESET, TICK};
use crate::viewer::{Outcome, Under};

/// The site a link is to, by its address. A bare id is YouTube's: yt-dlp
/// takes one for a link to it. Anything else is where a person's own file is.
pub fn site_of(link: &str) -> Site {
    Site::of_link(link).unwrap_or_else(|| {
        match link.is_empty() || crate::links::bare_id(link).is_some() {
            true => Site::Known(Platform::YouTube),
            false => Site::Own,
        }
    })
}

/// The three places the words can come from, in the order they're tried.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Which {
    Captions,
    Auto,
    Mac,
}

/// The stages of listening on this Mac.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Only the first time: the speech model isn't downloaded yet.
    Model,
    Audio,
    Prepare,
    Load,
    Transcribe,
    /// In place of those two, when ElevenLabs does it.
    Online,
    Copy,
}

impl Stage {
    /// What the live screen calls it: before, during and after.
    pub fn words(self) -> [&'static str; 3] {
        match self {
            Stage::Model => [
                "Get the speech model",
                "Getting speech model",
                "Got the speech model",
            ],
            Stage::Audio => ["Download audio", "Downloading audio", "Downloaded audio"],
            Stage::Prepare => ["Prepare audio", "Preparing audio", "Prepared audio"],
            Stage::Load => [
                "Load the speech model",
                "Loading speech model",
                "Loaded the speech model",
            ],
            Stage::Transcribe => ["Transcribe", "Transcribing", "Transcribed"],
            Stage::Online => [
                "Send to ElevenLabs",
                "ElevenLabs is transcribing",
                "Transcribed by ElevenLabs",
            ],
            Stage::Copy => [
                "Copy to your clipboard",
                "Copying to clipboard",
                "Copied to your clipboard",
            ],
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum SourceState {
    Waiting,
    Checking,
    Done(Outcome),
}

#[derive(Clone, Debug, PartialEq)]
pub enum StageState {
    Waiting,
    /// `share` is how far through, when that's known.
    Working {
        share: Option<f64>,
        detail: String,
    },
    Done(String),
}

/// One of several things that are made one after another.
#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    pub strand: Strand,
    /// "Words of Beach day 1".
    pub what: String,
    pub state: JobState,
}

#[derive(Clone, Debug, PartialEq)]
pub enum JobState {
    Waiting,
    Working {
        /// How far through, when that's known.
        share: Option<f64>,
        /// What it's doing, or how long is left.
        detail: String,
    },
    /// "2,104 words".
    Done(String),
    /// Why not.
    Failed(String),
}

/// Whether the work on one video may carry on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Going {
    #[default]
    Yes,
    /// Esc, to go back to the home screen: the work ends at its next step.
    Stopping,
    /// The transcript is made, and about to be saved if `--save` was used, so
    /// it's too late to stop and say nothing was kept.
    Made,
}

/// What the live screen shows while the work goes on.
#[derive(Clone, Debug, PartialEq)]
pub struct Live {
    pub going: Going,
    /// Where the video is from: as its link says, until it's looked up.
    pub site: Site,
    pub title: Option<String>,
    pub channel: Option<String>,
    pub duration: Option<f64>,
    pub sources: [SourceState; 3],
    /// More about how a podcast's own transcript went.
    pub under: Option<Under>,
    /// Empty until it starts listening on this Mac; then every stage at once.
    pub stages: Vec<(Stage, StageState)>,
    /// It's not for its words, but to keep its audio or its video.
    pub keeping: Option<Kind>,
    /// Several things, in place of one video's stages.
    pub jobs: Vec<Job>,
    /// History is off, so the words of those aren't kept.
    pub loose: bool,
    /// How many files are being looked at, before anything's made of them.
    pub reading: usize,
    /// Warnings and notes the screen has no room for, to print when it
    /// closes, as they'd have been printed before.
    pub notes: Vec<String>,
}

impl Live {
    /// For a video, before it's looked up.
    pub fn of(link: &str) -> Live {
        Live {
            site: site_of(link),
            ..Live::default()
        }
    }
}

impl Default for Live {
    fn default() -> Self {
        Live {
            going: Going::Yes,
            site: Site::Known(Platform::YouTube),
            title: None,
            channel: None,
            duration: None,
            sources: [
                SourceState::Waiting,
                SourceState::Waiting,
                SourceState::Waiting,
            ],
            under: None,
            stages: Vec::new(),
            keeping: None,
            jobs: Vec::new(),
            loose: false,
            reading: 0,
            notes: Vec::new(),
        }
    }
}

/// How a source went, as a line in the terminal.
pub enum Said {
    Done(String),
    Warn(String),
    Note(String),
    /// Nothing to print (it was said already, or will be).
    Quiet,
}

pub enum Show<'a> {
    /// Lines in the terminal, and the spinner or bar showing now.
    Lines(Mutex<Option<ProgressBar>>),
    Live(&'a Mutex<Live>),
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Show<'_> {
    pub fn lines() -> Show<'static> {
        Show::Lines(Mutex::new(None))
    }

    fn live(&self, f: impl FnOnce(&mut Live)) {
        if let Show::Live(state) = self {
            f(&mut lock(state));
        }
    }

    /// An error once the work is being stopped, so that it goes no further.
    /// Asked before each step.
    pub fn carry_on(&self) -> Result<()> {
        match self {
            Show::Live(state) if lock(state).going == Going::Stopping => Err(anyhow!("stopped")),
            _ => Ok(()),
        }
    }

    /// The transcript is made, so from here it's too late to stop. An error
    /// if it's being stopped already.
    pub fn made(&self) -> Result<()> {
        if let Show::Live(state) = self {
            let mut live = lock(state);
            if live.going == Going::Stopping {
                return Err(anyhow!("stopped"));
            }
            live.going = Going::Made;
        }
        Ok(())
    }

    /// Wait, unless the work is stopped meanwhile.
    pub fn wait(&self, time: Duration) -> Result<()> {
        let started = Instant::now();
        loop {
            self.carry_on()?;
            let left = time.saturating_sub(started.elapsed());
            if left.is_zero() {
                return Ok(());
            }
            std::thread::sleep(left.min(Duration::from_millis(100)));
        }
    }

    /// Lines only: show `pb` in place of any spinner or bar.
    fn put(&self, pb: ProgressBar) {
        if let Show::Lines(now) = self
            && let Some(old) = lock(now).replace(pb)
        {
            old.finish_and_clear();
        }
    }

    fn take(&self) -> Option<ProgressBar> {
        match self {
            Show::Lines(now) => lock(now).take(),
            Show::Live(_) => None,
        }
    }

    /// A short wait with only a spinner to show, like looking up the video.
    /// The live screen has a spinner of its own for this.
    pub fn busy(&self, msg: &str) {
        if matches!(self, Show::Lines(_)) {
            self.put(progress::spinner(msg.to_string()));
        }
    }

    /// Clear any spinner or bar, after an error or a step with no line.
    pub fn clear(&self) {
        if let Some(pb) = self.take() {
            pb.finish_and_clear();
        }
    }

    pub fn video(&self, title: &str, channel: Option<&str>, duration: Option<f64>, site: &Site) {
        match self {
            Show::Lines(_) => {
                self.clear();
                eprintln!("{GREEN}{TICK}{RESET} {title}");
            }
            Show::Live(_) => self.live(|l| {
                l.site = site.clone();
                l.title = Some(title.to_string());
                l.channel = channel.map(str::to_string);
                l.duration = duration;
            }),
        }
    }

    /// A line in the terminal, like "TikTok refused the download". The live
    /// screen keeps it for when it closes.
    pub fn note(&self, msg: &str) {
        match self {
            Show::Lines(_) => {
                self.clear();
                eprintln!("{MUTED}•{RESET} {msg}");
            }
            Show::Live(_) => self.live(|l| l.notes.push(format!("{MUTED}•{RESET} {msg}"))),
        }
    }

    /// A warning in the terminal, like `note` but marked `!`, that only piped
    /// output needs: the full screen shows it in a place of its own.
    pub fn warn_piped(&self, msg: &str) {
        if matches!(self, Show::Lines(_)) {
            self.clear();
            eprintln!("{AMBER}!{RESET} {msg}");
        }
    }

    pub fn checking(&self, which: Which, msg: &str) {
        self.busy(msg);
        self.live(|l| l.sources[which as usize] = SourceState::Checking);
    }

    pub fn checked(&self, which: Which, outcome: Outcome, said: Said) {
        if matches!(self, Show::Lines(_)) {
            let pb = self.take();
            match (said, pb) {
                (Said::Done(m), Some(pb)) => progress::done(&pb, m),
                (Said::Done(m), None) => eprintln!("{GREEN}{TICK}{RESET} {m}"),
                (Said::Warn(m), Some(pb)) => progress::warn(&pb, m),
                (Said::Warn(m), None) => eprintln!("{AMBER}!{RESET} {m}"),
                (Said::Note(m), pb) => {
                    if let Some(pb) = pb {
                        pb.finish_and_clear();
                    }
                    eprintln!("{MUTED}•{RESET} {m}");
                }
                (Said::Quiet, pb) => {
                    if let Some(pb) = pb {
                        pb.finish_and_clear();
                    }
                }
            }
            return;
        }
        self.live(|l| {
            // The row says what happened; the reason is kept for later.
            if let Said::Warn(m) = &said {
                l.notes.push(format!("{AMBER}!{RESET} {m}"));
            }
            l.sources[which as usize] = SourceState::Done(outcome);
        });
    }

    /// More about how a podcast's own transcript went, for the live screen.
    /// It's drawn once the place itself is `checked`.
    pub fn under(&self, under: &Under) {
        self.live(|l| l.under = Some(under.clone()));
    }

    /// Listening on this Mac is starting: every stage it will go through.
    pub fn stages(&self, list: &[Stage]) {
        self.live(|l| {
            l.sources[Which::Mac as usize] = SourceState::Checking;
            l.stages = list.iter().map(|s| (*s, StageState::Waiting)).collect();
        });
    }

    /// Whether it's got as far as this stage of the one that's being made.
    pub fn began(&self, stage: Stage) -> bool {
        match self {
            Show::Live(state) => lock(state)
                .stages
                .iter()
                .any(|(s, state)| *s == stage && *state != StageState::Waiting),
            Show::Lines(_) => false,
        }
    }

    /// How the `n`th of several things is getting on.
    pub fn job(&self, n: usize, state: JobState) {
        self.live(|l| {
            if let Some(job) = l.jobs.get_mut(n) {
                job.state = state;
            }
        });
    }

    fn set(&self, stage: Stage, state: StageState) {
        self.live(|l| {
            // It's a stage of the one that's being made.
            let making = l
                .jobs
                .iter_mut()
                .find(|j| matches!(j.state, JobState::Working { .. }));
            if let (Some(job), StageState::Working { share, detail }) = (making, &state) {
                let through = matches!(stage, Stage::Model | Stage::Audio | Stage::Transcribe);
                job.state = JobState::Working {
                    share: share.filter(|_| through),
                    detail: match detail.is_empty() {
                        true => stage.words()[1].to_string(),
                        false => detail.clone(),
                    },
                };
            }
            if let Some(s) = l.stages.iter_mut().find(|(s, _)| *s == stage) {
                s.1 = state;
            }
        });
    }

    /// A stage starts. `msg` is its line in the terminal.
    pub fn start(&self, stage: Stage, msg: &str) {
        // Spinners and bars draw themselves, so they're only made for lines.
        if matches!(self, Show::Lines(_)) {
            match stage {
                Stage::Audio => {
                    let bar = progress::bar(msg.to_string());
                    // yt-dlp can take a little while before the first bytes.
                    bar.set_prefix("starting…");
                    self.put(bar);
                }
                Stage::Transcribe => self.put(progress::bar(msg.to_string())),
                Stage::Model => self.note(msg),
                Stage::Copy => {}
                Stage::Prepare | Stage::Load | Stage::Online => self.busy(msg),
            }
        }
        self.set(
            stage,
            StageState::Working {
                share: None,
                detail: String::new(),
            },
        );
    }

    /// How far through a stage is, and a few words about it ("3.6/6.9 MB").
    pub fn progress(&self, stage: Stage, share: Option<f64>, detail: &str) {
        if let Show::Lines(now) = self
            && let Some(pb) = lock(now).as_ref()
        {
            if let Some(s) = share {
                pb.set_position((s * 1000.0) as u64);
            }
            if !detail.is_empty() {
                pb.set_prefix(detail.to_string());
            }
        }
        self.set(
            stage,
            StageState::Working {
                share,
                detail: detail.to_string(),
            },
        );
    }

    /// A stage is done. `line` is said in the terminal (or the spinner just
    /// goes); `detail` sits beside it on the live screen ("6.9 MB").
    pub fn finish(&self, stage: Stage, line: Option<String>, detail: &str) {
        match (line, self.take()) {
            (Some(m), Some(pb)) => progress::done(&pb, m),
            (Some(m), None) if matches!(self, Show::Lines(_)) => {
                eprintln!("{GREEN}{TICK}{RESET} {m}")
            }
            (_, Some(pb)) => pb.finish_and_clear(),
            _ => {}
        }
        self.set(stage, StageState::Done(detail.to_string()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_a_persons_own_and_not_youtubes() {
        for own in [
            "~/Movies/Beach day.mp4",
            "/Volumes/Films/a.mov",
            r"C:\Films\a.mov",
            "Beach day 1, Beach day 2",
        ] {
            assert_eq!(site_of(own), Site::Own, "{own}");
        }
        let youtube = Site::Known(Platform::YouTube);
        for link in ["https://youtu.be/abc123XYZ_0", "abc123XYZ_0", ""] {
            assert_eq!(site_of(link), youtube, "{link}");
        }
        assert_eq!(site_of("https://example.com/a").name(), "example.com");
    }

    #[test]
    fn the_live_screen_follows_the_work() {
        let state = Mutex::new(Live::default());
        let show = Show::Live(&state);
        show.video(
            "A video",
            Some("A channel"),
            Some(60.0),
            &Site::Known(Platform::TikTok),
        );
        assert_eq!(lock(&state).site, Site::Known(Platform::TikTok));
        show.checking(Which::Captions, "Fetching captions (en)");
        assert_eq!(lock(&state).sources[0], SourceState::Checking);
        show.checked(
            Which::Captions,
            Outcome::Nothing("none"),
            Said::Note("No usable captions with the video".into()),
        );
        show.stages(&[Stage::Audio, Stage::Transcribe]);
        show.start(Stage::Audio, "Downloading ");
        show.progress(Stage::Audio, Some(0.5), "3.4/6.9 MB");
        show.finish(Stage::Audio, Some("Downloaded audio".into()), "6.9 MB");
        let l = lock(&state).clone();
        assert_eq!(l.title.as_deref(), Some("A video"));
        assert_eq!(l.sources[0], SourceState::Done(Outcome::Nothing("none")));
        assert_eq!(l.sources[2], SourceState::Checking);
        assert_eq!(
            l.stages[0],
            (Stage::Audio, StageState::Done("6.9 MB".into()))
        );
        assert_eq!(l.stages[1], (Stage::Transcribe, StageState::Waiting));
    }

    #[test]
    fn warnings_and_notes_are_kept_for_when_the_screen_closes() {
        let state = Mutex::new(Live::default());
        let show = Show::Live(&state);
        show.note("Captions again in 30 min");
        show.checked(
            Which::Captions,
            Outcome::Nothing("couldn't fetch"),
            Said::Warn("Couldn't use the captions (HTTP 403)".into()),
        );
        // Said only to fill in the row, so not kept.
        show.checked(
            Which::Auto,
            Outcome::Nothing("none"),
            Said::Note("No automatic transcript either".into()),
        );
        let notes = lock(&state).notes.clone();
        assert_eq!(notes.len(), 2, "{notes:?}");
        assert!(notes[0].ends_with("Captions again in 30 min"));
        assert!(notes[1].ends_with("Couldn't use the captions (HTTP 403)"));
    }

    /// The transcript screen says it, so it isn't said again once that
    /// closes.
    #[test]
    fn a_warning_the_screen_shows_itself_is_not_kept_for_after() {
        let state = Mutex::new(Live::default());
        Show::Live(&state).warn_piped("YouTube doesn't say what language this video is in");
        assert_eq!(lock(&state).notes, Vec::<String>::new());
    }

    #[test]
    fn work_being_stopped_goes_no_further() {
        let state = Mutex::new(Live::default());
        let show = Show::Live(&state);
        assert!(show.carry_on().is_ok());
        lock(&state).going = Going::Stopping;
        assert!(show.carry_on().is_err());
        assert!(show.made().is_err());
        // A wait ends there and then.
        let started = Instant::now();
        assert!(show.wait(Duration::from_secs(60)).is_err());
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(lock(&state).going, Going::Stopping);
        // Lines can't be stopped to go back anywhere.
        assert!(Show::lines().carry_on().is_ok());
    }

    #[test]
    fn once_the_transcript_is_made_it_is_too_late_to_stop() {
        let state = Mutex::new(Live::default());
        let show = Show::Live(&state);
        assert!(show.made().is_ok());
        assert_eq!(lock(&state).going, Going::Made);
        assert!(show.carry_on().is_ok());
    }

    #[test]
    fn a_stage_that_is_not_listed_changes_nothing() {
        let state = Mutex::new(Live::default());
        let show = Show::Live(&state);
        show.stages(&[Stage::Audio]);
        show.finish(Stage::Copy, None, "");
        assert_eq!(
            lock(&state).stages,
            vec![(Stage::Audio, StageState::Waiting)]
        );
    }
}
