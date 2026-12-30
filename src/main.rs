/// What messages call this computer: "this Mac", or "this PC" on Windows.
/// A macro so screen text can be joined to it with `concat!`.
#[cfg(not(windows))]
macro_rules! here {
    () => {
        "this Mac"
    };
}
#[cfg(windows)]
macro_rules! here {
    () => {
        "this PC"
    };
}

/// A tick and a cross. Windows 10's console font has no ✓ or ✗ (they show as
/// empty boxes), so Windows gets √ and ×, which it has. Macros, so screen
/// text can be joined to them with `concat!`.
#[cfg(not(windows))]
macro_rules! tick {
    () => {
        "✓"
    };
}
#[cfg(windows)]
macro_rules! tick {
    () => {
        "√"
    };
}
#[cfg(not(windows))]
macro_rules! cross {
    () => {
        "✗"
    };
}
#[cfg(windows)]
macro_rules! cross {
    () => {
        "×"
    };
}
/// The spinner's first frame, for tests (see `progress::SPINNER`).
#[cfg(all(test, not(windows)))]
macro_rules! spin0 {
    () => {
        "⠋"
    };
}
#[cfg(all(test, windows))]
macro_rules! spin0 {
    () => {
        "|"
    };
}

/// Messages, here and in every module below: the standard `eprintln!` panics
/// when the terminal has gone (an SSH connection dropped), and these don't. A
/// message nobody can see is no reason to stop before tidying up. They also
/// leave out the colours when it isn't a terminal they're going to.
macro_rules! eprintln {
    ($($message:tt)*) => {
        $crate::say(std::format!($($message)*) + "\n")
    };
}
macro_rules! eprint {
    ($($message:tt)*) => {
        $crate::say(std::format!($($message)*))
    };
}

mod addresses;
mod again;
mod browse;
mod captions;
mod checking;
mod cleanup;
mod clipboard;
mod commands;
mod cooldown;
mod database;
mod dates;
mod falling;
mod feed;
mod field;
mod history;
mod home;
mod icons;
mod keep;
mod leaving;
mod links;
mod locale;
mod look;
mod options;
mod platform;
mod podcasts;
mod program;
mod progress;
mod publisher;
mod question;
mod rain;
mod rain_page;
mod report;
mod same;
mod save;
mod settings;
mod show;
mod source;
mod sources;
mod text;
mod tools;
mod transcribe;
mod typing;
mod video;
mod viewer;
mod web;
#[cfg(windows)]
mod windows;
mod ytdlp;

use std::io::{IsTerminal, Write};
use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use clap::Parser;
use ratatui::DefaultTerminal;
use ratatui::crossterm::event::Event;

use crate::again::{Choice, Now};
use crate::browse::Browse;
use crate::history::{Place, Search, Video, VideoKey};
use crate::keep::Keep;
use crate::platform::{Platform, Site, capitalised};
use crate::podcasts::Podcasts;
use crate::progress::{AMBER, CROSS, GREEN, MUTED, RED, RESET, TICK};
use crate::question::Answer;
use crate::show::{Said, Show, Stage, Which};
use crate::text::{Block, Timed};
use crate::viewer::{Outcome, Start, Under};

/// "this Mac", or "this PC" on Windows, for messages.
pub const HERE: &str = here!();

/// Write a message to standard error (see `eprintln!`).
pub(crate) fn say(message: String) {
    let mut out = std::io::stderr();
    let message = if out.is_terminal() {
        message
    } else {
        text::strip_colours(&message)
    };
    let _ = out.write_all(message.as_bytes());
}

/// Get the transcript of a YouTube or Facebook video, or an Apple Podcasts
/// episode.
///
/// Tries, in order: the video's own captions, the site's automatic
/// transcript (if it's punctuated), then transcribing the audio on this
/// computer with NVIDIA Parakeet. For a podcast episode, the transcript its
/// publisher lists in the podcast's feed, then the same. The transcript is
/// copied to your clipboard (over SSH too, through your terminal app) and
/// shown in a scrollable viewer. Finished transcripts are kept in a history
/// on this computer once you say yes to that, which is asked the first time
/// `transclip` is run on its own. Nothing else is kept on disk but the
/// speech model, what's chosen in Options (O on the home screen), the
/// podcasts you've used if you say yes to that there, the last
/// error message, and a note of when to try captions again if YouTube says
/// they were asked for too often.
#[derive(Parser, Debug)]
#[command(name = "transclip", version, about, long_about)]
#[command(after_help = if cfg!(windows) {
    ""
} else {
    "To see and look after the podcasts Transclip remembers: transclip podcasts --help"
})]
struct Args {
    /// Link to the video or episode (leave it off and you'll be asked to paste it)
    url: Option<String>,

    /// Caption language to look for first, like fr or de (default: this
    /// computer's language, or the podcast's own)
    #[arg(long, value_name = "CODE")]
    lang: Option<String>,

    /// Skip the site's captions and transcript, or a podcast's own, and
    /// always transcribe on this computer (English only)
    #[arg(short, long)]
    transcribe: bool,

    /// Print the transcript instead of opening the viewer
    #[arg(short, long)]
    print: bool,

    /// Don't copy to the clipboard automatically
    #[arg(long)]
    no_copy: bool,

    /// Leave the title and link off the top of the copied text
    #[arg(long)]
    text_only: bool,

    /// Put the time each paragraph starts, like [12:40], in front of it
    #[arg(long)]
    timestamps: bool,

    /// Also save the transcript as a text file: in Downloads, or in the
    /// folder given (made if it's missing)
    #[arg(long, value_name = "FOLDER", num_args = 0..=1)]
    save: Option<Option<String>>,

    /// Delete the downloaded speech model (about 650 MB) and exit. It
    /// downloads again the next time it's needed.
    #[arg(long)]
    delete_model: bool,

    /// Copy a short report for a GitHub issue: versions, setup and the last
    /// problem (no links, video IDs or your folder names)
    #[arg(long)]
    report: bool,

    /// For installers: download the speech model into this folder and exit.
    /// Running it again after a failure fetches only what's missing.
    #[arg(long, value_name = "FOLDER", hide = true)]
    fetch_model_into: Option<PathBuf>,

    /// For the Windows installer: download yt-dlp, ffmpeg and Deno into this
    /// folder and exit. Running it again fetches only what's missing.
    #[arg(long, value_name = "FOLDER", hide = true)]
    fetch_tools_into: Option<PathBuf>,

    /// For the Windows installer's Skip download button, with either of
    /// those: stop when the Windows event with this name is set, deleting
    /// what's half-downloaded.
    #[cfg(windows)]
    #[arg(long, value_name = "EVENT", hide = true)]
    stop_on: Option<String>,
}

#[derive(Clone)]
pub enum Source {
    Captions(String),
    AutoCaptions(String),
    Parakeet,
}

#[derive(Clone)]
pub struct Transcript {
    pub title: String,
    pub channel: Option<String>,
    pub url: String,
    pub duration: Option<f64>,
    pub source: Source,
    /// Chapter headings and paragraphs.
    pub blocks: Vec<Block>,
}

impl Transcript {
    /// The transcript itself: chapter headings, and paragraphs with the time
    /// they start in front when asked.
    pub fn body(&self, timestamps: bool) -> String {
        // Asked for on the command line, or chosen in Options.
        let stamps = if timestamps {
            settings::stamps().max(1)
        } else {
            settings::stamps()
        };
        self.body_as(stamps)
    }

    /// The words, with a time in front of nothing (0), each paragraph (1) or
    /// each sentence (2).
    fn body_as(&self, stamps: u8) -> String {
        let starts: Vec<Option<f32>> = self
            .blocks
            .iter()
            .map(|b| match b {
                Block::Para { start, .. } => Some(*start),
                Block::Heading(_) => None,
            })
            .collect();
        self.blocks
            .iter()
            .enumerate()
            .map(|(i, b)| match b {
                Block::Heading(h) => format!("## {h}"),
                Block::Para { start, text } if stamps == 2 => {
                    // Each sentence, at a time spread between this paragraph's
                    // start and the next one's, by how far into it it is.
                    let end = starts[i + 1..]
                        .iter()
                        .flatten()
                        .next()
                        .copied()
                        .unwrap_or(*start + text.split_whitespace().count() as f32 / 2.5);
                    sentences(text)
                        .into_iter()
                        .map(|(at, s)| {
                            let t = start + (end - start) * at as f32 / text.len().max(1) as f32;
                            format!("[{}] {s}", text::clock(f64::from(t)))
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                }
                Block::Para { start, text } if stamps == 1 => {
                    format!("[{}] {text}", text::clock(f64::from(*start)))
                }
                Block::Para { text, .. } => text.clone(),
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    /// What's copied and saved: title and link on top unless asked not to.
    /// The link is without Facebook's tracking; `url` itself is left as
    /// yt-dlp gave it, as History may know an older copy by that.
    pub fn clipboard_text(&self, text_only: bool, timestamps: bool) -> String {
        if text_only {
            self.body(timestamps)
        } else {
            let link = links::without_tracking(&self.url);
            format!("{}\n{link}\n\n{}", self.title, self.body(timestamps))
        }
    }

    /// Words spoken: headings and timestamps don't count.
    pub fn words(&self) -> usize {
        self.blocks
            .iter()
            .map(|b| match b {
                Block::Para { text, .. } => text.split_whitespace().count(),
                Block::Heading(_) => 0,
            })
            .sum()
    }
}

/// The sentences in a paragraph, each with where it starts in it.
fn sentences(text: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut from = 0;
    let bytes = text.as_bytes();
    for (i, c) in text.char_indices() {
        let ends = matches!(c, '.' | '?' | '!')
            && bytes.get(i + 1) == Some(&b' ')
            && text[i + 2..].starts_with(|n: char| n.is_uppercase() || n.is_numeric() || n == '"');
        if ends {
            out.push((from, text[from..=i].trim()));
            from = i + 2;
        }
    }
    if from < text.len() {
        out.push((from, text[from..].trim()));
    }
    out.retain(|(_, s)| !s.is_empty());
    out
}

/// A plain answer rather than something going wrong: the link is a
/// playlist, the video's private, and so on. These aren't followed by the
/// line about reporting a bug, however Transclip is run: the one exception to
/// what --print and piped output write staying as it was (README, "In
/// scripts").
#[derive(Debug)]
pub(crate) struct Plain(String);

impl std::fmt::Display for Plain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Plain {}

/// What follows something going wrong.
pub(crate) fn report_it() -> String {
    format!(
        "If this looks like a bug, run transclip --report and paste it at {}",
        report::NEW_ISSUE
    )
}

/// Stop with a plain answer (see `Plain`).
pub(crate) fn plain(msg: impl Into<String>) -> anyhow::Error {
    Plain(msg.into()).into()
}

fn main() {
    // Windows 10's console prints colour codes as text unless they're
    // switched on. Windows Terminal has them on already.
    #[cfg(windows)]
    let _ = ratatui::crossterm::ansi_support::supports_ansi();
    // --help, --version and a mistyped option end the program here, so this
    // comes before anything that has to be tidied up.
    let podcasts = commands::given();
    let args = podcasts.is_none().then(Args::parse);
    // The colours and clock everywhere; the rest only on screen (see `run`).
    settings::Settings::kept().apply_look();
    #[cfg(windows)]
    {
        cleanup::own_temp_folder();
        windows::find_helper_programs();
        windows::name_own_window();
    }
    let result = match args {
        Some(args) => run(args),
        None => look_after_podcasts(podcasts.flatten().as_ref()),
    };
    cleanup::wait_if_stopping();
    cleanup::finish();
    if let Err(e) = result {
        let msg = format!("{e:#}");
        eprintln!("{RED}{CROSS}{RESET} {msg}");
        report::record_error(&msg);
        if e.downcast_ref::<Plain>().is_none() {
            eprintln!("{MUTED}  {}{RESET}", report_it());
        }
        #[cfg(windows)]
        windows::pause_before_closing();
        std::process::exit(1);
    }
    leaving::leave_prompt();
}

fn run(args: Args) -> Result<()> {
    cleanup::install();
    #[cfg(windows)]
    if let Some(event) = &args.stop_on {
        cleanup::stop_on(event);
    }

    if let Some(folder) = &args.fetch_model_into {
        #[cfg(windows)]
        windows::NO_PAUSE.store(true, std::sync::atomic::Ordering::Relaxed);
        return transcribe::fetch_model_into(folder);
    }
    if let Some(folder) = &args.fetch_tools_into {
        #[cfg(windows)]
        windows::NO_PAUSE.store(true, std::sync::atomic::Ordering::Relaxed);
        return tools::fetch_into(folder);
    }

    if args.delete_model {
        let freed = transcribe::delete_model()?;
        if transcribe::model_installed() {
            eprintln!(
                "{MUTED}•{RESET} The speech model that came with Transclip stays until Transclip itself is uninstalled"
            );
        }
        if freed == 0 {
            eprintln!("{MUTED}•{RESET} There was no downloaded speech model to delete");
        } else {
            eprintln!(
                "{GREEN}{TICK}{RESET} Deleted the speech model ({} MB freed)",
                text::thousands((freed / 1_000_000) as usize)
            );
        }
        return Ok(());
    }

    if args.report {
        let text = report::build();
        println!("{text}");
        if !args.no_copy {
            match clipboard::copy(&text) {
                Ok(()) => eprintln!(
                    "{GREEN}{TICK}{RESET} Copied. Paste it into a new issue at {}",
                    report::NEW_ISSUE
                ),
                Err(e) => eprintln!(
                    "{AMBER}!{RESET} Couldn't copy it ({e:#}). Copy the text above into a new issue at {}",
                    report::NEW_ISSUE
                ),
            }
        }
        return Ok(());
    }

    // `--save` takes an optional folder, so in `transclip --save <link>` the
    // link would be read as the folder. Spot that and treat it as the link.
    let mut url_arg = args.url.clone();
    let mut save_arg = args.save.clone();
    if url_arg.is_none()
        && let Some(Some(v)) = &save_arg
        && looks_like_link(v)
    {
        url_arg = Some(v.clone());
        save_arg = Some(None);
    }
    // Check (and make) the save folder before anything else happens.
    let save_dir = match &save_arg {
        Some(folder) => Some(save::prepare(folder.as_deref())?),
        None => None,
    };

    let interactive =
        !args.print && std::io::stdout().is_terminal() && std::io::stdin().is_terminal();
    // What's chosen in Options for copying, timestamps and where the words
    // come from, only on screen: what a script is given stays as it was.
    if interactive {
        settings::Settings::kept().apply();
    }
    let link = match url_arg {
        Some(u) => u,
        None if interactive => return from_home(&args, save_dir.as_deref()),
        None => ask_for_link()?,
    };
    let link = links::given(&link).map_err(plain)?;
    if let Some(answer) = links::plain_answer(&link) {
        return Err(plain(answer));
    }
    let (link, note) = playlists_sorted(link)?;
    if let Some(note) = note {
        eprintln!("{note}");
    }

    if interactive {
        // Saved as well where Options says, unless the command line said.
        let save_dir = save_dir.or_else(|| options_folder(&settings::Settings::kept()));
        return one_link(&args, &link, save_dir.as_deref());
    }
    let show = Show::lines();
    let podcasts = Podcasts::here();
    let job = Job {
        link: &link,
        only: None,
        looked: None,
        podcasts: &podcasts,
    };
    let mut got = fetch(&args, job, save_dir.as_deref(), &show)?;
    got.copied = copy_transcript(&args, &got.t, &show);
    let text = got.t.clipboard_text(args.text_only, args.timestamps);
    // Through the gate that stopping shuts (see `cleanup::deliver`), as are
    // the copy above and the save in `fetch`: nothing is printed or kept once
    // the run is being stopped.
    let written = cleanup::deliver(|| writeln!(std::io::stdout().lock(), "{text}"));
    // What's written here stays as it always was, so trouble with the history
    // goes unsaid.
    // The save, and its retry at the end, each through the gate: no new try
    // to keep it starts once the run is being stopped.
    let keep = Keep::open_if_there();
    cleanup::deliver(|| keep.save(&got.t, &got.video));
    cleanup::deliver(|| keep.finish_while(|| !cleanup::stopping()));
    // Piping into something like `head` closes the pipe early; that's fine.
    if let Err(e) = written
        && e.kind() != std::io::ErrorKind::BrokenPipe
    {
        return Err(e.into());
    }
    let (lines, problem) = copied_and_saved(got, None);
    eprint!("{lines}");
    problem.map_or(Ok(()), Err)
}

/// Sort out playlists and Mixes before YouTube is asked: it takes several
/// seconds to describe one. Returns the link to a video, and what to say if
/// that isn't the link given.
fn playlists_sorted(link: String) -> Result<(String, Option<String>)> {
    match ytdlp::read_link(&link) {
        ytdlp::Link::Playlist => Err(plain(
            "That link is a playlist. Give me a link to a single video.",
        )),
        ytdlp::Link::Mix(video) => Ok((
            format!("https://www.youtube.com/watch?v={video}"),
            Some(format!(
                "{MUTED}•{RESET} That's a YouTube Mix, so transcribing the video it starts from"
            )),
        )),
        ytdlp::Link::Other => Ok((link, None)),
    }
}

/// `transclip <link>`: straight to that video, on the full screen, unless it's
/// in the history already.
fn one_link(args: &Args, link: &str, save_dir: Option<&Path>) -> Result<()> {
    let mut terminal = open_screen()?;
    let keep = Keep::open_if_there();
    let live = Mutex::new(show::Live::of(link));
    let first = looks_first(args, &keep, link);
    let looked = first.then(|| look_up_on_screen(&mut terminal, link, &live, Start::default()));
    let ended = match looked.transpose() {
        Ok(Some(viewer::Worked::Done(looked))) => after_looking(
            &mut terminal,
            args,
            &keep,
            link,
            Some(looked),
            save_dir,
            &live,
        ),
        Ok(None) => after_looking(&mut terminal, args, &keep, link, None, save_dir, &live),
        Ok(Some(viewer::Worked::Failed(e))) => {
            after_one(&mut terminal, Ok(Ended::Failed(e)), &live, &keep)
        }
        Ok(Some(viewer::Worked::Stopped)) => {
            cleanup::close_screen();
            Ok(())
        }
        Err(e) => {
            cleanup::close_screen();
            Err(e)
        }
    };
    cleanup::deliver(|| keep.finish_while(|| !cleanup::stopping()));
    eprint!("{}", keep.trouble());
    ended
}

/// The rest of `transclip <link>`, once what's known before its words are
/// got is known: whether the video is in the history already, and then its
/// words, or the saved one.
fn after_looking(
    terminal: &mut DefaultTerminal,
    args: &Args,
    keep: &Keep,
    link: &str,
    looked: Option<Looked>,
    save_dir: Option<&Path>,
    live: &Mutex<show::Live>,
) -> Result<()> {
    match already_have(terminal, args, keep, link, looked.as_ref(), None, false) {
        Next::Work(only) => {
            let podcasts = Podcasts::here();
            let job = Job {
                link,
                only,
                looked: looked.as_ref(),
                podcasts: &podcasts,
            };
            let start = Start::default();
            let ended = one_video(terminal, args, job, save_dir, live, start, keep);
            after_one(terminal, ended, live, keep)
        }
        Next::Open(open) => {
            let opened = open_saved(terminal, args, keep, open, save_dir);
            let opened = opened.inspect_err(|_| cleanup::close_screen())?;
            leave(terminal, &opened.lines, keep, opened.problem.as_ref());
            eprint!("{}", opened.lines);
            opened.problem.map_or(Ok(()), Err)
        }
        Next::Back | Next::Quit => {
            leave(terminal, "", keep, None);
            Ok(())
        }
    }
}

/// Close the full screen as Transclip is left, raining it away. Not when
/// something went wrong: that's said at once. Nor when something's still to be
/// saved, which mustn't wait for it, as the connection could go meanwhile.
/// `after` and `problem`: what's about to be printed, and how the run ends.
fn leave(
    terminal: &mut DefaultTerminal,
    after: &str,
    keep: &Keep,
    problem: Option<&anyhow::Error>,
) {
    if problem.is_none() && keep.trouble().is_empty() {
        leaving::close_screen(terminal, after);
    } else {
        cleanup::close_screen();
    }
}

/// Close the screen after the one video of `transclip <link>`: what stays in
/// the terminal, and how the run ends.
fn after_one(
    terminal: &mut DefaultTerminal,
    ended: Result<Ended>,
    live: &Mutex<show::Live>,
    keep: &Keep,
) -> Result<()> {
    if let Ok(Ended::Left { got, saved, .. }) = ended {
        let mut after = summary(&got, &notes(live));
        let (lines, problem) = copied_and_saved(*got, saved);
        after.push_str(&lines);
        leave(terminal, &after, keep, problem.as_ref());
        eprint!("{after}");
        return problem.map_or(Ok(()), Err);
    }
    cleanup::close_screen();
    match ended? {
        Ended::Failed(e) => {
            for note in notes(live) {
                eprintln!("{note}");
            }
            Err(e)
        }
        // With no home screen to go back to, stopping ends the program.
        Ended::Left { .. } | Ended::Stopped => Ok(()),
    }
}

/// Whether a video has to be looked up before it can be told whether it's
/// in the history already: History is kept, and the link isn't to a YouTube
/// video named in it (whose id says which it is without asking).
fn looks_first(args: &Args, keep: &Keep, link: &str) -> bool {
    !args.transcribe && VideoKey::from_link(link).is_none() && keep.on().is_some()
}

/// Look the video up on the live screen, before anything else is done.
fn look_up_on_screen(
    terminal: &mut DefaultTerminal,
    link: &str,
    live: &Mutex<show::Live>,
    start: Start,
) -> Result<viewer::Worked<Looked>> {
    let show = Show::Live(live);
    viewer::work(terminal, live, start, || look_up(link, &show))
}

/// What to do about a link.
enum Next {
    /// Get its words: from one place and no other, if it says.
    Work(Option<Place>),
    /// Open a saved one.
    Open(Open),
    Back,
    Quit,
}

/// Ask what to do, if this video is in the history already: as its link
/// says, for a YouTube video, or else as it was `looked` up. `pressed` is a
/// key that was meant for whatever comes next.
fn already_have(
    terminal: &mut DefaultTerminal,
    args: &Args,
    keep: &Keep,
    link: &str,
    looked: Option<&Looked>,
    pressed: Option<Event>,
    has_home: bool,
) -> Next {
    // Which way to do it has been said. Options saying this computer still
    // asks: opening the one saved is quicker than either.
    if args.transcribe {
        return Next::Work(None);
    }
    let key = match looked {
        Some(looked) => Some(keep.key_for(&looked.key, &looked.url)),
        None => VideoKey::from_link(link),
    };
    let Some(key) = key else {
        return Next::Work(None);
    };
    let site = looked.map_or_else(|| show::site_of(link), |l| l.site.clone());
    let now = |today| Now::here(!args.no_copy, today);
    let Some((mut question, choices)) = keep.already_have(&key, link, &site, now, has_home) else {
        return Next::Work(None);
    };
    // As on the home screen it carries on from.
    question.top_right = icons::kept().spans();
    match question.ask(terminal, pressed) {
        Ok(Answer::Picked(n)) => match choices[n] {
            Choice::Open(id) => Next::Open(open_from_link(id, false, has_home)),
            Choice::OpenInstead(id) => Next::Open(open_from_link(id, true, has_home)),
            Choice::Again(place) => Next::Work(Some(place)),
        },
        Ok(Answer::Back) => Next::Back,
        Ok(Answer::Quit) => Next::Quit,
        Err(e) => terminal_gone(e),
    }
}

/// Where Options says to save a text file of each new transcript, made if
/// it's missing, as `--save` does. None if it's off, or the folder can't be
/// used (a file is in the way): the transcript is still made and copied.
fn options_folder(settings: &settings::Settings) -> Option<PathBuf> {
    save::ready(settings.save_folder()?, false).ok()
}

/// `transclip` on its own: the home screen, then each video started from it,
/// all on one full screen, until it's left.
fn from_home(args: &Args, save_dir: Option<&Path>) -> Result<()> {
    let mut terminal = open_screen()?;
    let mut keep = Keep::open();
    let mut podcasts = Podcasts::here();
    let mut home = home::Home::new();
    let mut settings = settings::Settings::kept();
    home.set_settings(settings.clone());
    // As it was last in the file, to tell what another Transclip keeps there.
    let mut rain_kept = settings.rain.clone();
    keep.tidy(settings.tidy);
    // Said once, after an update.
    const WHATS_NEW: &str = "layout-1";
    if settings.seen != WHATS_NEW {
        home.tell(
            "New: pin videos with P, an Overview, History sorts with s, and Options \
             has a live preview (O). Press ? for every key.",
        );
        settings.seen = WHATS_NEW.into();
        let _ = settings.keep();
    }
    // What stays in the terminal once the full screen closes.
    let mut after = String::new();
    let mut problem = None;
    if keep.should_ask() {
        match question::first_run().ask(&mut terminal, None) {
            Ok(Answer::Picked(0)) => keep.turn(true),
            Ok(Answer::Picked(_)) => {
                keep.turn(false);
                // Any kept before it was asked are deleted only if that's
                // chosen. Otherwise they stay, to open, search and delete.
                if let Some((n @ 1.., Some(last))) = keep.kept_so_far() {
                    match question::kept_before(n).ask(&mut terminal, None) {
                        Ok(Answer::Picked(1)) => keep.delete_up_to(&last),
                        Ok(Answer::Picked(_)) => {}
                        Ok(Answer::Back | Answer::Quit) => {
                            leave(&mut terminal, "", &keep, None);
                            cleanup::deliver(|| keep.finish_while(|| !cleanup::stopping()));
                            eprint!("{}", keep.trouble());
                            return Ok(());
                        }
                        Err(e) => terminal_gone(e),
                    }
                }
            }
            Ok(Answer::Back | Answer::Quit) => {
                leave(&mut terminal, "", &keep, None);
                return Ok(());
            }
            Err(e) => terminal_gone(e),
        }
    }
    // The last transcript that couldn't be saved is what it ends with; those
    // before it are said in their place.
    let left = |lines: String, e, after: &mut String, problem: &mut Option<anyhow::Error>| {
        after.push_str(&lines);
        if let Some(e) = e
            && let Some(before) = problem.replace(e)
        {
            after.push_str(&failure_line(&before));
        }
    };
    let ended = loop {
        // Saved as well where Options says, unless the command line said.
        let save_here = save_dir
            .map(Path::to_path_buf)
            .or_else(|| options_folder(&settings));
        home.show_recent(keep.recent());
        let pasted = match home.ask(&mut terminal) {
            Ok(home::Asked::Link(pasted)) => pasted,
            Ok(home::Asked::Open(id)) => {
                let open = Open {
                    id,
                    search: None,
                    choose: false,
                    to_file: false,
                    has_home: true,
                };
                match open_saved(&mut terminal, args, &keep, open, save_here.as_deref()) {
                    Ok(opened) => {
                        left(opened.lines, opened.problem, &mut after, &mut problem);
                        if opened.left == viewer::Left::Quit {
                            break Ok(());
                        }
                    }
                    Err(e) => home.went_wrong(&e),
                }
                continue;
            }
            Ok(asked @ (home::Asked::History | home::Asked::HistoryList)) => {
                let in_list = asked == home::Asked::HistoryList;
                let save_here = save_here.as_deref();
                let mut link = None;
                let after = (&mut after, &mut link);
                let left = browse(&mut terminal, args, &keep, in_list, save_here, after);
                if let Some(link) = link {
                    home.paste(&link);
                }
                // History keeps the sort chosen there itself, so Options
                // doesn't put back the one from before.
                settings.sort = settings::Settings::kept().sort;
                match left {
                    Ok(viewer::Left::Quit) => break Ok(()),
                    Ok(_) => {}
                    Err(e) => home.went_wrong(&e),
                }
                continue;
            }
            Ok(home::Asked::Options) => {
                // What's deleted is what there was when it was asked about,
                // not what another Transclip has saved since.
                let before = keep.kept_so_far();
                let copies = keep.other_copies();
                // Another Transclip may have been told otherwise since.
                let remember = || settings::Settings::kept().remember;
                settings.remember = remember();
                let known = how_podcasts_are(&podcasts);
                let info = options::Info {
                    keep_on: keep.on().is_some(),
                    copies: copies.len(),
                    model: transcribe::model_size().map(|(bytes, _)| bytes),
                    older: [30, 90, 365].map(|days| keep.older_than(days)),
                    podcasts: known.used,
                    sources: known.all,
                };
                // Whether to remember them, as it was when Options was opened
                // or came back to.
                let was = std::cell::Cell::new(settings.remember);
                let mut sources = |terminal: &mut DefaultTerminal, chosen: options::Pending| {
                    let mut pending = options::Pending::default();
                    if let Some(on) = chosen.remember {
                        podcasts.said_to_remember(on);
                        if cleanup::deliver(|| settings::Settings::keep_remember(on)).is_err() {
                            pending.remember = Some(on);
                        }
                    }
                    if chosen.forget_used {
                        pending.forget_used = cleanup::deliver(|| podcasts.forget_used()).is_err();
                    }
                    let left = sources::Page::new(&podcasts).ask(terminal, &mut podcasts)?;
                    let known = how_podcasts_are(&podcasts);
                    was.set(known.remember);
                    Ok((left, known, pending))
                };
                let left = options::Options::new(settings.clone(), keep.recent(), info.clone())
                    .ask(&mut terminal, &mut sources);
                settings.remember = was.get();
                let quit = matches!(left, Ok(options::Left::Quit(..)));
                match left {
                    Ok(
                        options::Left::Done(mut chosen, asks)
                        | options::Left::Quit(mut chosen, asks),
                    ) => {
                        match chosen.remember {
                            Some(on) if chosen.remember != settings.remember => {
                                podcasts.said_to_remember(on);
                            }
                            // Not changed here, so as it is now.
                            _ => (chosen.remember, settings.remember) = (remember(), remember()),
                        }
                        let mut said = Vec::new();
                        let changed = chosen != settings;
                        if changed {
                            // Not over a profile saved in another since.
                            let now = settings::Settings::kept().rain;
                            chosen.rain = chosen.rain.with_kept_since(&rain_kept, now.clone());
                            rain_kept = now;
                        }
                        chosen.apply();
                        home.set_settings(chosen.clone());
                        if changed {
                            // Not cut off halfway by a signal to stop.
                            let kept =
                                icons::path().map(|path| cleanup::deliver(|| chosen.write(&path)));
                            match kept {
                                Some(Err(e)) => {
                                    said.push(format!("Couldn't keep that for next time: {e:#}."));
                                }
                                _ => rain_kept = chosen.rain.clone(),
                            }
                        }
                        settings = chosen;
                        if asks.forget_used {
                            said.push(match cleanup::deliver(|| podcasts.forget_used()) {
                                Ok(1) => "Forgot 1 podcast.".to_string(),
                                Ok(n) => format!("Forgot {n} podcasts."),
                                Err(e) => format!("Couldn't forget your podcasts: {e}."),
                            });
                        }
                        if let Some(on) = asks.keep_on.filter(|on| *on != info.keep_on) {
                            keep.turn(on);
                            said.push(
                                if on {
                                    "History is on."
                                } else {
                                    "History is off."
                                }
                                .to_string(),
                            );
                        }
                        if asks.delete_all {
                            if let Some((n @ 1.., Some(last))) = &before {
                                keep.delete_up_to(last);
                                said.push(format!("Deleted all {n} transcripts."));
                            }
                            keep.clear_pins();
                        } else {
                            if asks.delete_copies {
                                keep.delete_ids(&copies);
                                said.push(format!("Deleted {} older copies.", copies.len()));
                            }
                            // Said yes to in Options.
                            if asks.tidy {
                                keep.tidy(settings.tidy);
                            }
                        }
                        if asks.delete_model {
                            match transcribe::delete_model() {
                                Ok(freed) => said.push(format!(
                                    "Deleted the speech model ({} MB freed).",
                                    freed / 1_000_000
                                )),
                                Err(e) => {
                                    said.push(format!("Couldn't delete the speech model: {e:#}"))
                                }
                            }
                        }
                        if !said.is_empty() {
                            home.tell(&said.join(" "));
                        }
                    }
                    Err(e) => terminal_gone(e),
                }
                if quit {
                    break Ok(());
                }
                continue;
            }
            Ok(home::Asked::Pin(id)) => {
                if keep.pin(id, settings.pins_most) == keep::Pinned::Full {
                    home.tell(&format!(
                        "You can pin up to {}. Unpin one first, or allow more in Options.",
                        settings.pins_most
                    ));
                }
                continue;
            }
            Ok(home::Asked::Quit) => break Ok(()),
            Err(e) => terminal_gone(e),
        };
        let link = match links::read(&pasted) {
            Ok(link) => link,
            Err(answer) => {
                home.answer(answer);
                continue;
            }
        };
        let (link, note) = match playlists_sorted(link) {
            Ok(sorted) => sorted,
            Err(e) => {
                home.answer(&e.to_string());
                continue;
            }
        };
        let mut pressed = home.leave();
        let live = Mutex::new(show::Live {
            notes: note.into_iter().collect(),
            ..show::Live::of(&link)
        });
        // Looked up first, if that's the only way to tell whether it's had.
        let mut looked = None;
        if looks_first(args, &keep, &link) {
            // If it ends here, with q while it's looked up.
            keep.write_answer();
            let problem_line = problem.as_ref().map_or(String::new(), failure_line);
            let so_far = format!("{after}{}{problem_line}", keep.trouble());
            let start = Start {
                home: true,
                earlier: &so_far,
                pressed: pressed.take(),
            };
            match look_up_on_screen(&mut terminal, &link, &live, start) {
                Ok(viewer::Worked::Done(found)) => looked = Some(found),
                Ok(viewer::Worked::Failed(e)) => {
                    failed_from_home(&e, &live, &mut after, &mut home);
                    continue;
                }
                Ok(viewer::Worked::Stopped) => {
                    home.note(&stopped(&link));
                    continue;
                }
                Err(e) => break Err(e),
            }
        }
        let only = match already_have(
            &mut terminal,
            args,
            &keep,
            &link,
            looked.as_ref(),
            pressed.clone(),
            true,
        ) {
            Next::Work(None) => None,
            Next::Work(only) => {
                pressed = None;
                only
            }
            Next::Open(open) => {
                match open_saved(&mut terminal, args, &keep, open, save_here.as_deref()) {
                    Ok(opened) => {
                        left(opened.lines, opened.problem, &mut after, &mut problem);
                        if opened.left == viewer::Left::Quit {
                            break Ok(());
                        }
                        home.clear();
                    }
                    Err(e) => home.went_wrong(&e),
                }
                continue;
            }
            Next::Back => continue,
            Next::Quit => break Ok(()),
        };
        // If it ends here, with q while this one's worked on. Transcripts not
        // saved yet are tried again only at the very end (see `Keep::finish`).
        keep.write_answer();
        let problem_line = problem.as_ref().map_or(String::new(), failure_line);
        let so_far = format!("{after}{}{problem_line}", keep.trouble());
        let start = Start {
            home: true,
            earlier: &so_far,
            pressed,
        };
        let job = Job {
            link: &link,
            only,
            looked: looked.as_ref(),
            podcasts: &podcasts,
        };
        match one_video(
            &mut terminal,
            args,
            job,
            save_here.as_deref(),
            &live,
            start,
            &keep,
        ) {
            Ok(Ended::Left {
                got,
                saved,
                left: how,
            }) => {
                after.push_str(&summary(&got, &notes(&live)));
                let (lines, e) = copied_and_saved(*got, saved);
                left(lines, e, &mut after, &mut problem);
                if how == viewer::Left::Quit {
                    break Ok(());
                }
                home.clear();
            }
            Ok(Ended::Failed(e)) => failed_from_home(&e, &live, &mut after, &mut home),
            Ok(Ended::Stopped) => home.note(&stopped(&link)),
            Err(e) => break Err(e),
        }
    };
    match &ended {
        Ok(()) => leave(&mut terminal, &after, &keep, problem.as_ref()),
        Err(_) => cleanup::close_screen(),
    }
    eprint!("{after}");
    // This may wait a moment, for another program to have done with the file.
    // Not once the run is being stopped (see `cleanup::deliver`).
    cleanup::deliver(|| keep.finish_while(|| !cleanup::stopping()));
    eprint!("{}", keep.trouble());
    ended?;
    problem.map_or(Ok(()), Err)
}

/// `transclip podcasts`: the page, or without a screen, the list.
fn look_after_podcasts(what: Option<&commands::What>) -> Result<()> {
    cleanup::install();
    if cfg!(windows) {
        return Err(plain(
            "Transclip doesn't look for podcasts' own transcripts on Windows yet.",
        ));
    }
    let mut podcasts = Podcasts::here();
    if let Some(what) = what {
        return commands::run(what, &podcasts);
    }
    if !std::io::stdout().is_terminal() || !std::io::stdin().is_terminal() {
        return commands::run(&commands::What::List { json: false }, &podcasts);
    }
    settings::Settings::kept().apply();
    let mut terminal = open_screen()?;
    let left = sources::Page::new(&podcasts).ask(&mut terminal, &mut podcasts);
    match &left {
        Ok(_) => leaving::close_screen(&mut terminal, ""),
        Err(_) => cleanup::close_screen(),
    }
    left.map(|_| ())
}

/// For Options: how things are with podcasts, as they're kept now.
fn how_podcasts_are(podcasts: &Podcasts) -> options::Known {
    let kept = podcasts.kept().ok();
    options::Known {
        remember: settings::Settings::kept().remember,
        used: kept
            .as_ref()
            .map(|all| all.iter().filter(|p| !p.yours).count()),
        all: kept.map(|all| all.len()),
    }
}

/// What the home screen says once the work on `link` is stopped.
fn stopped(link: &str) -> String {
    let noun = show::site_of(link).noun();
    format!("Stopped. Nothing was kept from that {noun}.")
}

/// A video started from the home screen couldn't be done: it's said there,
/// and kept for `--report`.
fn failed_from_home(
    e: &anyhow::Error,
    live: &Mutex<show::Live>,
    after: &mut String,
    home: &mut home::Home,
) {
    let msg = format!("{e:#}");
    report::record_error(&msg);
    // Its warnings (when captions will be asked for again, say) were never on
    // the screen, so they stay in the terminal.
    let notes = notes(live);
    if !notes.is_empty() {
        after.push_str(&(notes.join("\n") + "\n"));
        after.push_str(&failure_line(e));
    }
    home.went_wrong(e);
}

/// The History screen, and each transcript opened from it, until it's left.
/// `after`: what stays in the terminal. `link`: one that was started there, and
/// is for the home screen.
fn browse(
    terminal: &mut DefaultTerminal,
    args: &Args,
    keep: &Keep,
    in_list: bool,
    save_dir: Option<&Path>,
    (after, link): (&mut String, &mut Option<String>),
) -> Result<viewer::Left> {
    let Some(history) = keep.kept() else {
        return Ok(viewer::Left::Back);
    };
    let mut browse = Browse::new(history).map_err(cannot_open)?;
    if in_list {
        browse.start_in_list();
    }
    loop {
        let (id, search) = match browse.ask(terminal, history) {
            Ok(browse::Asked::Open(id, search)) => (id, search),
            Ok(browse::Asked::Link(started)) => {
                *link = Some(started);
                return Ok(viewer::Left::Back);
            }
            Ok(browse::Asked::Back) => return Ok(viewer::Left::Back),
            Ok(browse::Asked::Quit) => return Ok(viewer::Left::Quit),
            Err(e) => terminal_gone(e),
        };
        let open = Open {
            id,
            search,
            choose: false,
            to_file: false,
            has_home: true,
        };
        let opened = open_saved(terminal, args, keep, open, save_dir);
        // What stays in the terminal does, whatever happens to the list.
        if let Ok(opened) = &opened {
            after.push_str(&opened.lines);
            if opened.left == viewer::Left::Quit {
                return Ok(viewer::Left::Quit);
            }
        }
        browse.refresh(history).map_err(cannot_open)?;
        match opened {
            // Said on the home screen, if there's nothing left to say it here.
            Err(e) if browse.is_empty() => return Err(e),
            Err(e) => browse.say(format!("{e:#}")),
            Ok(_) if browse.is_empty() => return Ok(viewer::Left::Back),
            Ok(_) => {}
        }
    }
}

fn cannot_open(e: history::Trouble) -> anyhow::Error {
    anyhow::anyhow!("Couldn't open your history: {e}")
}

/// A saved transcript that was opened, and how that went.
struct Opened {
    left: viewer::Left,
    /// What stays in the terminal.
    lines: String,
    /// It was to be saved as a file as well, and couldn't be.
    problem: Option<anyhow::Error>,
}

/// Which saved transcript to open, and how.
struct Open {
    id: i64,
    /// What was searched for, if it was found that way.
    search: Option<Search>,
    /// Make it the one to use for its video.
    choose: bool,
    /// Save it as a file too, if that was asked for with `--save`.
    to_file: bool,
    has_home: bool,
}

/// The saved one, in place of doing a link again.
fn open_from_link(id: i64, choose: bool, has_home: bool) -> Open {
    Open {
        id,
        search: None,
        choose,
        to_file: true,
        has_home,
    }
}

/// Show a saved transcript, at the first place with what was searched for if
/// it was found that way, and copy it as one that's just been made is.
fn open_saved(
    terminal: &mut DefaultTerminal,
    args: &Args,
    keep: &Keep,
    open: Open,
    save_dir: Option<&Path>,
) -> Result<Opened> {
    let Open { id, has_home, .. } = open;
    let history = keep
        .kept()
        .ok_or_else(|| plain("Your history can't be opened just now."))?;
    let saved = history
        .saved(id)
        .map_err(|e| anyhow::anyhow!("Couldn't open that transcript: {e}"))?
        .ok_or_else(|| plain("That transcript isn't in your history any more."))?;
    let matches = open.search.and_then(|search| {
        let (hits, _) = keep.read(history.hits(&search, id))?;
        Some(viewer::Matches {
            said: search.said(),
            at: hits.at,
        })
    });
    let t = saved.t;
    // Copied on opening, as a new one is when it's done, unless Options says
    // only with c.
    let copied = (!args.no_copy && settings::copy_when_done())
        .then(|| clipboard::copy(&t.clipboard_text(args.text_only, args.timestamps)));
    let file = save_dir.filter(|_| open.to_file).map(|dir| {
        let text = t.clipboard_text(false, args.timestamps);
        save::write(dir, &t.title, &text)
    });
    let used = |place: Place| {
        if place == saved.place {
            Outcome::Used
        } else {
            Outcome::NotNeeded
        }
    };
    let options = viewer::Options {
        text_only: args.text_only,
        timestamps: args.timestamps,
        trail: viewer::Trail {
            captions: used(Place::Captions),
            auto: used(Place::Auto),
            mac: used(Place::Here),
        },
        transcribed_in: None,
        save_dir: save_dir.map(Path::to_path_buf),
        saved: shown_file(&file),
        unknown_language: unknown_language(&t, saved.video_language.as_deref()),
        other_language: other_language(&t, saved.video_language.as_deref()),
        // How far it ran isn't kept, nor where it can be watched.
        under: None,
        videos: Vec::new(),
        looking: None,
    };
    if open.choose {
        keep.changed(history.choose(&saved.mark));
    }
    let mut delete = || history.delete(&saved.mark).map_err(|e| e.to_string());
    // Whether its video is pinned, to say so before it's deleted.
    let pinned = match (history.video_of(saved.mark.id), history.pins()) {
        (Ok(Some(video)), Ok(pins)) => pins.contains(&video),
        _ => false,
    };
    // Which copy of its video this is, if there's more than one.
    let copy = history.videos().ok().and_then(|videos| {
        videos.into_iter().find_map(|v| {
            let at = v.copies.iter().position(|c| c.id == saved.mark.id)?;
            (v.copies.len() > 1).then(|| {
                let star = if at == v.main {
                    "⭐ default copy"
                } else {
                    "copy"
                };
                format!(" · {star}, {} of {}", at + 1, v.copies.len())
            })
        })
    });
    let from_history = viewer::FromHistory {
        when: saved.when.written() + &copy.unwrap_or_default(),
        model: saved.model,
        matches,
        delete: &mut delete,
        pinned,
    };
    let copied_ok = copied.as_ref().map(|r| r.is_ok());
    let shown = viewer::finished(
        terminal,
        &t,
        copied_ok,
        options,
        Some(from_history),
        has_home,
    );
    let (left, saved_in_viewer) = match shown {
        Ok(shown) => (shown.left, shown.saved),
        Err(e) => terminal_gone(e),
    };
    let lines = match copied {
        Some(Ok(())) => format!(
            "{GREEN}{TICK}{RESET} Copied from your history: {}\n",
            t.title
        ),
        Some(Err(e)) => format!("{AMBER}!{RESET} Couldn't copy to the clipboard: {e:#}\n"),
        None => String::new(),
    };
    let (files, problem) = saved_lines(file, saved_in_viewer);
    Ok(Opened {
        left,
        lines: lines + &files,
        problem,
    })
}

/// How saving a file went, for the finished screen.
fn shown_file(file: &Option<Result<PathBuf>>) -> Option<Result<PathBuf, String>> {
    let file = file.as_ref()?;
    Some(file.as_ref().cloned().map_err(|e| format!("{e:#}")))
}

fn failure_line(e: &anyhow::Error) -> String {
    format!("{RED}{CROSS}{RESET} {e:#}\n")
}

fn open_screen() -> Result<ManuallyDrop<DefaultTerminal>> {
    cleanup::open_screen().context("couldn't open the screen")
}

/// The terminal has gone: a connection dropped, and the signal that says so
/// may not be here yet. Stop, as that does.
fn terminal_gone(e: anyhow::Error) -> ! {
    cleanup::close_screen();
    eprintln!("{CROSS} {e:#}");
    cleanup::stop()
}

/// How one video on the full screen ended.
enum Ended {
    /// It was transcribed, and the finished screen left, having saved the
    /// transcript with `s` here if it did.
    Left {
        got: Box<Got>,
        saved: Option<PathBuf>,
        left: viewer::Left,
    },
    Failed(anyhow::Error),
    /// Stopped to go back to the home screen.
    Stopped,
}

/// A video to get the words of.
#[derive(Clone, Copy)]
struct Job<'a> {
    link: &'a str,
    /// The one place to get them from, if it isn't to be the first that has
    /// them.
    only: Option<Place>,
    /// The video, if it's been looked up already.
    looked: Option<&'a Looked>,
    /// What's known of podcasts.
    podcasts: &'a Podcasts,
}

/// A video yt-dlp has looked up: what it said of it, and its answer itself,
/// for the downloads to reuse (see `ytdlp::Origin::Lookup`).
struct Looked {
    info: ytdlp::VideoInfo,
    answer: Vec<u8>,
    title: String,
    /// Its address, as yt-dlp gives it, which tells which video it is (an
    /// older History may know it by this). What's shown and kept is without
    /// Facebook's tracking (see `links::without_tracking`).
    url: String,
    channel: Option<String>,
    /// Where it's from.
    site: Site,
    /// What History knows it by, and the link that's kept with it (without
    /// Facebook's tracking).
    key: VideoKey,
    link: String,
}

/// Look the video up once, and refuse a playlist or a live stream: there's
/// nothing to do with those.
fn look_up(link: &str, show: &Show) -> Result<Looked> {
    let accepted = links::given(link).map_err(plain)?;
    show.busy(&format!("Looking up {}", show::site_of(link).noun()));
    let probed = ytdlp::probe(&accepted);
    show.clear();
    show.carry_on()?;
    let (info, answer) = probed?;
    // A site Transclip doesn't get videos from, by choice, however the link
    // led there.
    let refused = info
        .extractor_key
        .as_deref()
        .and_then(platform::refused_extractor)
        .or_else(|| info.webpage_url.as_deref().and_then(platform::refused_link));
    if let Some(answer) = refused {
        return Err(plain(answer));
    }
    // A supported share link must not turn into a download from a site
    // Transclip doesn't support. (One that leads from Facebook to a YouTube
    // video is that video, taken as YouTube's: `Site::of_video`.) Older
    // metadata can omit the extractor or canonical URL.
    if info
        .extractor_key
        .as_deref()
        .is_some_and(|key| !Platform::from_extractor(key).is_some_and(Platform::supported))
        || info
            .webpage_url
            .as_deref()
            .is_some_and(|url| !links::supported_link(url))
    {
        return Err(plain(links::UNSUPPORTED_SITE));
    }
    if info.kind.as_deref() == Some("playlist") {
        return Err(plain(
            "That link is a playlist. Give me a link to a single video.",
        ));
    }
    match info.live_status.as_deref() {
        Some("is_live") => {
            return Err(plain(
                "That's a live stream. Try again once it has finished.",
            ));
        }
        Some("is_upcoming") => return Err(plain("That stream hasn't started yet.")),
        _ => {}
    }
    // Text from the internet is printed to the terminal, so strip anything
    // that could act as an escape code.
    let url = text::strip_controls(info.webpage_url.as_deref().unwrap_or(link));
    let channel = info
        .channel
        .as_deref()
        .or(info.uploader.as_deref())
        .or(info.series.as_deref())
        .map(text::strip_controls);
    let site = Site::of_video(info.extractor_key.as_deref(), &url, link);
    let podcast = site == Site::Known(Platform::ApplePodcasts);
    if podcast && ytdlp::episode_sound(&answer) == ytdlp::EpisodeSound::ForSubscribers {
        return Err(plain(ytdlp::EPISODE_WITHOUT_SOUND));
    }
    let untitled = format!("Untitled {}", site.noun());
    let title = info.title.as_deref().unwrap_or(&untitled);
    let title = match site {
        Site::Known(Platform::Facebook) => {
            ytdlp::facebook_title(title, info.uploader.as_deref().or(info.channel.as_deref()))
        }
        _ => title,
    };
    let title = text::strip_controls(title);
    show.video(&title, channel.as_deref(), info.duration, &site);
    let (key, kept) = known_as(&info, &url, link);
    Ok(Looked {
        info,
        answer,
        title,
        url,
        channel,
        site,
        key,
        link: text::strip_controls(&links::without_tracking(&kept)),
    })
}

/// One video on the full screen: the live screen while the work goes on,
/// then the transcript on the same screen, while it's put in the history.
fn one_video(
    terminal: &mut DefaultTerminal,
    args: &Args,
    job: Job,
    save_dir: Option<&Path>,
    live: &Mutex<show::Live>,
    start: Start,
    keep: &Keep,
) -> Result<Ended> {
    let show = Show::Live(live);
    let has_home = start.home;
    let mut got = match viewer::work(terminal, live, start, || fetch(args, job, save_dir, &show))? {
        viewer::Worked::Done(got) => got,
        viewer::Worked::Failed(e) => return Ok(Ended::Failed(e)),
        viewer::Worked::Stopped => return Ok(Ended::Stopped),
    };
    // Here, not on the thread that did the work, so that it can't land in
    // the middle of the screen being drawn.
    got.copied = copy_transcript(args, &got.t, &show);
    let options = viewer::Options {
        text_only: args.text_only,
        timestamps: args.timestamps,
        trail: got.trail,
        transcribed_in: got.transcribed_in,
        save_dir: save_dir.map(Path::to_path_buf),
        saved: shown_file(&got.saved),
        unknown_language: unknown_language(&got.t, got.video.language.as_deref()),
        other_language: other_language(&got.t, got.video.language.as_deref()),
        under: got.under.clone(),
        videos: got.listed.take().into_iter().collect(),
        looking: got.looking.take(),
    };
    let copied = got.copied.as_ref().map(|r| r.is_ok());
    let shown = std::thread::scope(|s| {
        let save = || cleanup::deliver(|| keep.save(&got.t, &got.video));
        // It doesn't hold up the transcript being shown, and what's shown
        // doesn't hold it up.
        if std::thread::Builder::new().spawn_scoped(s, save).is_err() {
            save();
        }
        viewer::finished(terminal, &got.t, copied, options, None, has_home)
    });
    match shown {
        Ok(shown) => {
            got.link_copied = shown.link_copied;
            Ok(Ended::Left {
                got: Box::new(got),
                saved: shown.saved,
                left: shown.left,
            })
        }
        Err(e) => terminal_gone(e),
    }
}

/// The warnings and notes the live screen had no room for.
fn notes(live: &Mutex<show::Live>) -> Vec<String> {
    std::mem::take(&mut live.lock().unwrap_or_else(PoisonError::into_inner).notes)
}

/// The lines about copying and saving, for the terminal, and the problem to
/// end with if the transcript couldn't be saved.
fn copied_and_saved(got: Got, saved_in_viewer: Option<PathBuf>) -> (String, Option<anyhow::Error>) {
    let mut lines = String::new();
    match &got.copied {
        _ if got.link_copied => lines.push_str(&format!(
            "{GREEN}{TICK}{RESET} Copied to clipboard: the link to its video\n"
        )),
        Some(Ok(())) => lines.push_str(&format!(
            "{GREEN}{TICK}{RESET} Copied to clipboard: {} words\n",
            text::thousands(got.t.words())
        )),
        Some(Err(e)) => lines.push_str(&format!(
            "{AMBER}!{RESET} Couldn't copy to the clipboard: {e:#}\n"
        )),
        None => {}
    }
    let (files, problem) = saved_lines(got.saved, saved_in_viewer);
    (lines + &files, problem)
}

/// The same, about saving alone: by `--save`, and with `s`.
fn saved_lines(
    file: Option<Result<PathBuf>>,
    saved_in_viewer: Option<PathBuf>,
) -> (String, Option<anyhow::Error>) {
    let mut lines = saved_in_viewer.as_deref().map_or(String::new(), saved_line);
    match file {
        Some(Ok(path)) => lines.push_str(&saved_line(&path)),
        // Saving with s after the automatic save failed puts that right.
        Some(Err(e)) if saved_in_viewer.is_none() => return (lines, Some(e)),
        Some(Err(_)) | None => {}
    }
    (lines, None)
}

fn saved_line(path: &Path) -> String {
    format!("{GREEN}{TICK}{RESET} Saved to {}\n", save::display(path))
}

/// A finished run: the transcript, where it came from, and how copying and
/// saving went.
struct Got {
    t: Transcript,
    /// What goes in the history with it.
    video: Video,
    trail: viewer::Trail,
    under: Option<Under>,
    /// Where it can be watched, which may still be being looked for, and what
    /// its podcast lists. Not kept.
    looking: Option<video::Looking>,
    listed: Option<video::Link>,
    /// How many seconds transcribing on this Mac took, when it did.
    transcribed_in: Option<f64>,
    copied: Option<Result<()>>,
    /// The link to its video was copied after that.
    link_copied: bool,
    saved: Option<Result<PathBuf>>,
}

/// Look the video up, get its words from the first place that has them,
/// then save the transcript (copying comes after). `show` says what's happening, as
/// lines or on the live screen.
fn fetch(args: &Args, job: Job, save_dir: Option<&Path>, show: &Show) -> Result<Got> {
    let Job {
        link,
        only,
        looked,
        podcasts,
    } = job;
    let fresh;
    let looked = match looked {
        Some(looked) => looked,
        None => {
            fresh = look_up(link, show)?;
            &fresh
        }
    };
    let Looked {
        info,
        answer: lookup,
        title,
        url,
        channel,
        site,
        ..
    } = looked;
    // YouTube's safeguards: its json3 captions, and the pause after it
    // refuses them for coming too often.
    let youtube = site.is_youtube();
    let kind = ytdlp::Captions::for_site(site);
    let auto_name = site.automatic_transcript();
    let noun = site.noun();
    let podcast = site.is_podcasts();
    // The Mac's speech model only understands English. Set when yt-dlp says
    // the video is in another language. Podcasts are often wrong about theirs,
    // so that's only warned about.
    let other_lang = info.language.clone().filter(|l| !podcast && !is_english(l));

    // Everything downloaded goes in here and is deleted when we finish, or
    // by the cleanup handler if the run is interrupted.
    let tmp = cleanup::TempFolder::new()?;

    // The downloads below reuse the lookup above rather than each asking
    // the site about the video again: quicker, and fewer requests.
    let lookup_file = tmp.path().join("video.info.json");
    let origin = match std::fs::write(&lookup_file, lookup) {
        Ok(()) => ytdlp::Origin::Lookup(&lookup_file),
        Err(_) => ytdlp::Origin::Link(url),
    };
    let stream = stream_in(lookup, site, tmp.path())?;
    let looking = look_for_video(looked, stream.is_some(), show);
    let origin = stream.as_deref().map_or(origin, ytdlp::Origin::Stream);

    // The language to look for first: as asked, or this computer's own.
    let want = args.lang.clone().unwrap_or_else(locale::system_lang);
    let mut found: Option<(Source, Vec<Timed>)> = None;
    // After YouTube refuses captions for coming too often (HTTP 429), they're
    // left alone for a while and the audio is transcribed here instead. Not
    // for other languages: this Mac's model can't help, so captions are
    // still worth a try. Other sites aren't paused.
    // Options says this computer unless another place was chosen just now.
    let here = args.transcribe
        || only == Some(Place::Here)
        || (only.is_none() && settings::transcribe_here());
    let paused = if here || other_lang.is_some() || !youtube {
        None
    } else {
        cooldown::remaining()
    };
    if let (Some(mins), Some(_)) = (paused, only) {
        return Err(plain(format!(
            "YouTube recently said captions were asked for too often. Try again in {mins} min."
        )));
    }
    let skip_captions = here || paused.is_some() || podcast;
    let mut refused = false;
    // How each place the words can come from went, for the transcript screen.
    let mut trail = viewer::Trail {
        captions: Outcome::Nothing("none"),
        auto: Outcome::NotNeeded,
        mac: Outcome::NotNeeded,
    };
    let mut under = None;
    let mut listed = None;
    // As yt-dlp says, or else a podcast's feed.
    let mut language = info.language.clone();
    if podcast && !here {
        let published = publishers(args, looked, only.is_some(), podcasts, &mut trail, show)?;
        found = published.words;
        under = Some(published.under);
        listed = published.video;
        language = language.or(published.language);
    } else if skip_captions {
        if let Some(mins) = paused {
            show.note(&format!(
                "YouTube recently said captions were asked for too often, so transcribing on {HERE} (captions again in {mins} min)"
            ));
        } else if !podcast {
            show.note(&format!(
                "Skipping {}'s captions and transcript, as asked",
                site.called()
            ));
        }
        let skipped = Outcome::Nothing(if here { "skipped" } else { "paused" });
        tell(&mut trail, show, Which::Captions, skipped, Said::Quiet);
        tell(&mut trail, show, Which::Auto, skipped, Said::Quiet);
    } else if only == Some(Place::Auto) {
        let skipped = Outcome::Nothing("skipped");
        tell(&mut trail, show, Which::Captions, skipped, Said::Quiet);
    } else {
        match ytdlp::pick_caption_lang(info, &want) {
            Some(lang) => {
                let busy = format!("Fetching captions ({lang})");
                let (got, fetched) = fetch_twice(show, Which::Captions, &busy, &auto_name, || {
                    ytdlp::download_captions(origin, &lang, tmp.path(), kind)
                })?;
                match got {
                    Ok(items) if !items.is_empty() => {
                        let said = Said::Done(format!("Using the video's own captions ({lang})"));
                        tell(&mut trail, show, Which::Captions, Outcome::Used, said);
                        found = Some((Source::Captions(lang), items));
                    }
                    Ok(_) => tell(
                        &mut trail,
                        show,
                        Which::Captions,
                        Outcome::Nothing("empty"),
                        Said::Warn("The captions were empty".into()),
                    ),
                    Err(e) if youtube && ytdlp::too_many_requests(&e) => {
                        refused = true;
                        cooldown::start();
                        if only.is_some() {
                            return Err(plain(REFUSED));
                        }
                        let said = Said::Warn(refused_message(other_lang.is_some()));
                        tell(
                            &mut trail,
                            show,
                            Which::Captions,
                            Outcome::Nothing("refused"),
                            said,
                        );
                    }
                    Err(e) if only.is_some() => {
                        return Err(e.context("Couldn't use the captions"));
                    }
                    Err(e) => {
                        let said = Said::Warn(format!("Couldn't use the captions ({e:#})"));
                        let outcome = Outcome::Nothing(failed(fetched));
                        tell(&mut trail, show, Which::Captions, outcome, said);
                    }
                }
            }
            None => tell(
                &mut trail,
                show,
                Which::Captions,
                Outcome::Nothing("none"),
                Said::Note("No usable captions with the video".into()),
            ),
        }
    }

    show.carry_on()?;
    if found.is_none() && only == Some(Place::Captions) {
        return Err(plain("This video has no captions of its own."));
    }
    if found.is_none() && !skip_captions {
        // After a refusal the automatic transcript would be refused too, so
        // only ask for it then if it's the only hope (another language).
        if refused && other_lang.is_none() {
            let outcome = Outcome::Nothing("not tried");
            tell(&mut trail, show, Which::Auto, outcome, Said::Quiet);
        } else {
            auto_transcript(
                info,
                site,
                &want,
                origin,
                tmp.path(),
                other_lang.is_some(),
                (&mut trail, show),
                (&mut found, &mut refused),
                only.is_some(),
            )?;
        }
    }
    if found.is_none() && only == Some(Place::Auto) {
        return Err(plain(format!(
            "This video has no automatic transcript from {}.",
            site.called()
        )));
    }

    show.carry_on()?;
    let mut transcribed_in = None;
    let (source, items) = match found {
        Some(f) => f,
        None => {
            if let Some(lang) = &other_lang {
                let hint = if only.is_some() {
                    String::new()
                } else if args.transcribe {
                    format!("Leave off -t to use {}'s own transcript.", site.called())
                } else if settings::transcribe_here() {
                    format!(
                        "Set \"Get the words from\" to Auto in Options to use {}'s own transcript.",
                        site.called()
                    )
                } else if refused {
                    REFUSED.to_string()
                } else {
                    format!(
                        "{} has no usable transcript for it either.",
                        capitalised(site.called())
                    )
                };
                let answer = format!(
                    "This video is in '{lang}', and the speech model on {HERE} only understands English. {hint}"
                );
                return Err(plain(answer.trim_end()));
            }
            // yt-dlp mostly learns the language from the automatic
            // transcript, so it often doesn't know when there's none.
            if let Some(lang) = &language
                && !is_english(lang)
            {
                show.warn_piped(&format!(
                    "The podcast says it's in '{lang}', and the speech model on {HERE} only understands English, so the transcript won't make sense"
                ));
            } else if language.is_none() {
                show.warn_piped(&format!(
                    "{} doesn't say what language this {noun} is in. The speech model on {HERE} only understands English, so if the {noun} isn't in English the transcript won't make sense",
                    capitalised(site.called())
                ));
            }
            // Every stage, shown before the first one starts.
            let mut stages = Vec::new();
            if transcribe::model_missing() {
                stages.push(Stage::Model);
            }
            stages.extend([Stage::Audio, Stage::Prepare, Stage::Load, Stage::Transcribe]);
            if !args.no_copy {
                stages.push(Stage::Copy);
            }
            show.stages(&stages);
            let (items, took) = transcribe_audio(origin, url, site, tmp.path(), show)?;
            transcribed_in = Some(took);
            trail.mac = Outcome::Used;
            (Source::Parakeet, items)
        }
    };

    // The video's chapters become headings. Their titles come from the
    // internet, so they're cleaned like the video's title.
    let chapters: Vec<text::Chapter> = info
        .chapters
        .iter()
        .flatten()
        .filter_map(|c| {
            let start = c.start_time? as f32;
            let title = text::strip_controls(c.title.as_deref()?)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            (!title.is_empty()).then_some(text::Chapter { start, title })
        })
        .collect();
    let blocks = text::blocks(&items, &chapters);
    if !blocks.iter().any(|b| matches!(b, Block::Para { .. })) {
        return Err(plain(format!("No speech found in that {noun}.")));
    }

    let t = Transcript {
        title: title.clone(),
        channel: channel.clone(),
        url: url.clone(),
        duration: info.duration,
        source,
        blocks,
    };

    // From here it's too late to stop it and say nothing was kept.
    show.made()?;
    // A saved file always has the title and link on top.
    let saved =
        save_dir.map(|dir| save::write(dir, &t.title, &t.clipboard_text(false, args.timestamps)));
    // Copying comes next (see `copy_transcript`); the live screen's last
    // frame shows it under way, which over SSH can take a moment.
    if !args.no_copy {
        show.start(Stage::Copy, "");
    }
    let video = Video {
        id: looked.key.clone(),
        link: looked.link.clone(),
        channel_id: info
            .channel_id
            .as_ref()
            .and_then(|id| id.as_str())
            .map(text::strip_controls),
        language: language.as_deref().map(text::strip_controls),
        had_nothing: [(Place::Captions, trail.captions), (Place::Auto, trail.auto)]
            .into_iter()
            .filter(|(_, how)| matches!(how, Outcome::Nothing("none" | "empty")))
            .map(|(place, _)| place)
            .collect(),
    };
    Ok(Got {
        t,
        video,
        trail,
        under,
        looking,
        listed,
        transcribed_in,
        copied: None,
        link_copied: false,
        saved,
    })
}

/// What came of looking for a podcast's own transcript.
struct Published {
    /// It, if it's to be used.
    words: Option<(Source, Vec<Timed>)>,
    under: Under,
    /// What language the podcast's feed says it's in.
    language: Option<String>,
    /// The video the feed lists for the episode.
    video: Option<video::Link>,
}

/// Start looking for an episode's video, if Apple Podcasts gives a `stream`
/// for it. Only for the screen: nothing's said of it elsewhere. Without a
/// length to compare, nobody could say it's all there.
fn look_for_video(looked: &Looked, stream: bool, show: &Show) -> Option<video::Looking> {
    let length = looked.info.duration.filter(|l| *l > 0.0)?;
    if !stream || !matches!(show, Show::Live(_)) {
        return None;
    }
    let ytdlp::EpisodeSound::Stream(address) = ytdlp::episode_sound(&looked.answer) else {
        return None;
    };
    Some(video::look(address, looked.link.clone(), length))
}

/// Look for a podcast's own transcript of an episode: Apple's public lookup
/// says where the podcast's feed is, and that lists it. Not Apple's own
/// transcript, which nobody is asked for. With `only`, not getting it is what
/// went wrong.
fn publishers(
    args: &Args,
    looked: &Looked,
    only: bool,
    podcasts: &Podcasts,
    trail: &mut viewer::Trail,
    show: &Show,
) -> Result<Published> {
    /// For all of it. Nobody should wait long for what might not be there.
    const TIME: Duration = Duration::from_secs(20);
    let name = looked.site.own_words();
    show.checking(Which::Captions, &format!("Looking for {name}"));
    let stop = || show.carry_on().is_err();
    let ask = web::Ask {
        until: Instant::now() + TIME,
        stop: &stop,
    };
    let (released, sound) = ytdlp::released_and_address(&looked.answer);
    // Some say 0 for one they don't know.
    let length = looked.info.duration.filter(|l| *l > 0.0);
    let wanted = feed::Wanted {
        title: looked.title.clone(),
        released,
        sound,
        length,
    };
    let answer = match links::show_of(&looked.url) {
        Some((id, country)) => {
            let look = publisher::Look {
                show: id,
                country: &country,
                wanted: &wanted,
                lang: args.lang.as_deref(),
                anyway: only,
            };
            publisher::go_through(&look, podcasts, &ask)
        }
        None => publisher::Answer::without(publisher::Why::FeedUnread),
    };
    show.carry_on()?;
    let (words, under, outcome, said) = match answer.words {
        Ok(words) => {
            let runs_to = text::clock(words.runs_to.into());
            let of = length.map_or(String::new(), |l| format!(" of {}", text::clock(l)));
            let language = words.language.unwrap_or_default();
            let runs = format!("Runs to {runs_to}{of}.");
            let using = format!("Using {}", with_language(name, &language));
            // That it's not from where it was meant to be, or may not be the
            // podcast's own, is what matters most.
            let instead = answer.instead.map(publisher::Instead::line);
            let about = match (instead, answer.confirmed) {
                (instead, true) => instead,
                (Some(line), false) => Some(format!("{line} It isn't confirmed.")),
                (None, false) => {
                    Some("From the address you set, which isn't confirmed.".to_string())
                }
            };
            let warns = about.is_some();
            let (under, said) = match about {
                Some(line) => (
                    vec![format!("{line} {runs}"), line.clone()],
                    format!("{using}. {line}"),
                ),
                None => (
                    vec![format!("Published by the podcast. {runs}"), runs],
                    using,
                ),
            };
            let under = Under {
                forms: under,
                warns,
            };
            let said = Said::Done(said);
            let words = (Source::Captions(language), words.items);
            (Some(words), under, Outcome::Used, said)
        }
        Err(why) if only => {
            return Err(plain(format!("Couldn't use {name}. {}", why.line())));
        }
        Err(why) => {
            let (right, line) = (why.right(), why.line());
            let said = format!("Publisher's transcript: {right}. {line}");
            // Most don't have one, which is nothing to notice. Nor is what was
            // asked for.
            let warns = !matches!(why, publisher::Why::NotListed | publisher::Why::TurnedOff);
            let said = if warns {
                Said::Warn(said)
            } else {
                Said::Note(said)
            };
            let forms = vec![line];
            (None, Under { forms, warns }, Outcome::Nothing(right), said)
        }
    };
    show.under(&under);
    tell(trail, show, Which::Captions, outcome, said);
    Ok(Published {
        words,
        under,
        language: answer.language,
        video: answer.video.as_deref().map(video::Link::listed),
    })
}

/// "the video's own captions (en)", or without the language if it's not known.
fn with_language(name: &str, language: &str) -> String {
    match language.trim_end_matches("-orig") {
        "" => name.to_string(),
        language => format!("{name} ({language})"),
    }
}

fn is_english(language: &str) -> bool {
    language == "en" || language.starts_with("en-")
}

/// What the history calls a video, and the link to keep with it (see
/// `VideoKey`): YouTube's id for one of its own, kept with the link as pasted
/// where that's to it; for one on another site, yt-dlp's name for it; and for
/// a file or a page yt-dlp only looked through, its address. `url` is what
/// yt-dlp says its address is.
fn known_as(info: &ytdlp::VideoInfo, url: &str, pasted: &str) -> (VideoKey, String) {
    let extractor = info.extractor_key.as_deref();
    // yt-dlp says which read it; without that, it's told by the links.
    let youtube = extractor.is_none_or(|e| Platform::from_extractor(e) == Some(Platform::YouTube));
    if youtube {
        let found = match (links::video_id(url), links::video_id(pasted)) {
            (Some(id), Some(same)) if id == same => Some((id, pasted)),
            (Some(id), _) => Some((id, url)),
            (None, Some(id)) => Some((id, pasted)),
            (None, None) => None,
        };
        if let Some((key, link)) = found.and_then(|(id, link)| Some((VideoKey::youtube(id)?, link)))
        {
            return (key, link.to_string());
        }
    }
    let named = extractor
        .filter(|e| !e.eq_ignore_ascii_case("generic"))
        .zip(info.id())
        .and_then(|(extractor, id)| match extractor {
            "Youtube" => VideoKey::youtube(&id),
            _ => VideoKey::extracted(extractor, &id),
        });
    match named {
        Some(key) => (key, url.to_string()),
        None => (VideoKey::address(url), url.to_string()),
    }
}

/// Copy the transcript, unless that's turned off. Not on the worker: on the
/// live screen, copying over SSH writes to the terminal, and it mustn't land
/// in the middle of the screen being drawn.
fn copy_transcript(args: &Args, t: &Transcript, show: &Show) -> Option<Result<()>> {
    let copied = (!args.no_copy && settings::copy_when_done())
        .then(|| clipboard::copy(&t.clipboard_text(args.text_only, args.timestamps)));
    show.finish(Stage::Copy, None, "");
    copied
}

/// Try the site's automatic transcript. Sets `found` when it's used, and
/// `refused` when YouTube says it was asked for too often. With `only`, it's
/// what was chosen and nothing else is to be tried: it's taken as it comes, and
/// not getting it is what went wrong.
#[expect(
    clippy::too_many_arguments,
    reason = "the run's state, passed in pieces rather than bundled for one caller"
)]
fn auto_transcript(
    info: &ytdlp::VideoInfo,
    site: &Site,
    want: &str,
    origin: ytdlp::Origin,
    dir: &Path,
    other_lang: bool,
    (trail, show): (&mut viewer::Trail, &Show),
    (found, refused): (&mut Option<(Source, Vec<Timed>)>, &mut bool),
    only: bool,
) -> Result<()> {
    let Some(lang) = ytdlp::pick_auto_caption_lang(info, want, site) else {
        let said = if only {
            Said::Quiet
        } else {
            Said::Note(format!(
                "No automatic transcript either, transcribing on {HERE}"
            ))
        };
        tell(trail, show, Which::Auto, Outcome::Nothing("none"), said);
        return Ok(());
    };
    // Facebook doesn't say what language a video is in, but its automatic
    // transcript does: one in another language than English is as far beyond
    // this Mac's model as a video YouTube says is in one. YouTube's go by
    // what YouTube says, as before.
    let other_lang = other_lang || (!site.is_youtube() && ytdlp::base_lang(&lang) != "en");
    let name = site.automatic_transcript();
    let busy = format!("Fetching {name}");
    let kind = ytdlp::Captions::for_site(site);
    let (got, fetched) = fetch_twice(show, Which::Auto, &busy, &name, || {
        ytdlp::download_auto_captions(origin, &lang, dir, kind)
    })?;
    let (outcome, said) = match got {
        Ok(items) if captions::is_punctuated(&items) => {
            *found = Some((Source::AutoCaptions(lang), items));
            (Outcome::Used, Said::Done(format!("Using {name}")))
        }
        Ok(items) if !items.is_empty() && only => {
            *found = Some((Source::AutoCaptions(lang), items));
            (Outcome::Used, Said::Quiet)
        }
        // Unpunctuated, but still better than the English-only model
        // guessing at another language.
        Ok(items) if !items.is_empty() && other_lang => {
            *found = Some((Source::AutoCaptions(lang), items));
            (
                Outcome::Used,
                Said::Done(format!(
                    "Using {name} (no punctuation, but {HERE}'s model only does English)"
                )),
            )
        }
        Ok(items) if !items.is_empty() => (
            Outcome::Nothing("no punctuation"),
            Said::Warn(format!(
                "{} has no punctuation, transcribing on {HERE} instead",
                capitalised(&name)
            )),
        ),
        Ok(_) if only => (Outcome::Nothing("empty"), Said::Quiet),
        Ok(_) => (
            Outcome::Nothing("empty"),
            Said::Warn(format!(
                "{} was empty, transcribing on {HERE} instead",
                capitalised(&name)
            )),
        ),
        Err(e) if site.is_youtube() && ytdlp::too_many_requests(&e) => {
            *refused = true;
            cooldown::start();
            if only {
                return Err(plain(REFUSED));
            }
            (
                Outcome::Nothing("refused"),
                Said::Warn(refused_message(other_lang)),
            )
        }
        Err(e) if only => {
            return Err(e.context(format!("Couldn't use {name}")));
        }
        Err(e) => (
            Outcome::Nothing(failed(fetched)),
            Said::Warn(format!(
                "Couldn't use {name} ({e:#}), transcribing on {HERE} instead"
            )),
        ),
    };
    tell(trail, show, Which::Auto, outcome, said);
    Ok(())
}

/// How long to wait before asking a site for the same thing again.
const AGAIN_AFTER: Duration = Duration::from_secs(3);

/// Fetch the video's captions or the site's automatic transcript (called
/// `auto_name`) with `fetch`, and read them; also says whether they arrived.
/// A fetch that fails is tried once more a moment later, as a timeout or a
/// refusal often doesn't happen twice. Not after the site said they were
/// asked for too often (HTTP 429), as asking again would only keep the limit
/// going, nor when yt-dlp worked but saved nothing we can read, as it would
/// only say so again. An error only if the work is stopped meanwhile.
fn fetch_twice(
    show: &Show,
    which: Which,
    busy: &str,
    auto_name: &str,
    mut fetch: impl FnMut() -> Result<PathBuf>,
) -> Result<(Result<Vec<Timed>>, bool)> {
    show.checking(which, busy);
    let mut got = fetch();
    if got
        .as_ref()
        .is_err_and(|e| !ytdlp::too_many_requests(e) && !ytdlp::nothing_saved(e))
    {
        let what = match which {
            Which::Auto => auto_name,
            _ => "the captions",
        };
        show.note(&format!("Couldn't fetch {what}, trying once more"));
        show.wait(AGAIN_AFTER)?;
        show.busy(busy);
        got = fetch();
    }
    Ok(match got {
        Ok(file) => (captions::load(&file), true),
        Err(e) => (Err(e), false),
    })
}

/// Note how one of the three places went: for the finished screen, and as
/// it happens.
fn tell(trail: &mut viewer::Trail, show: &Show, which: Which, outcome: Outcome, said: Said) {
    match which {
        Which::Captions => trail.captions = outcome,
        Which::Auto => trail.auto = outcome,
        Which::Mac => trail.mac = outcome,
    }
    show.checked(which, outcome, said);
}

/// After the live screen closes, what stays in the terminal: the title, any
/// warnings or notes, and where the words came from. The lines after it say
/// what was copied and saved.
fn summary(got: &Got, notes: &[String]) -> String {
    let t = &got.t;
    let mut lines = format!("{GREEN}{TICK}{RESET} {}\n", t.title);
    for note in notes {
        lines.push_str(note);
        lines.push('\n');
    }
    let from = match &t.source {
        Source::Captions(l) => format!(
            "Transcription taken from {}",
            with_language(show::site_of(&t.url).own_words(), l)
        ),
        Source::AutoCaptions(l) => format!(
            "Transcription taken from {}",
            with_language(&show::site_of(&t.url).automatic_transcript(), l)
        ),
        Source::Parakeet => made_here(got.transcribed_in, t.duration),
    };
    lines.push_str(&format!("{GREEN}{TICK}{RESET} {from}\n"));
    lines
}

/// That it was transcribed here, and how long that took.
fn made_here(took: Option<f64>, length: Option<f64>) -> String {
    let made = transcribe::locally(transcribe::Tense::Done);
    match (took.map(text::clock), length.map(text::clock)) {
        (Some(took), Some(length)) => format!("{made}: {length} of audio in {took}"),
        (Some(took), None) => format!("{made} in {took}"),
        (None, _) => made.to_string(),
    }
}

/// Whether `--save`'s value is really the video link.
fn looks_like_link(s: &str) -> bool {
    s.contains("://")
        || s.starts_with("youtu")
        || s.starts_with("www.")
        || links::given(s).is_ok_and(|link| link.starts_with("https://"))
}

/// Ask for the link at a prompt. Pasting here avoids the shell mangling
/// links that contain ? or &.
fn ask_for_link() -> Result<String> {
    if !std::io::stdin().is_terminal() {
        return Err(plain("Give me a link to a video or podcast episode"));
    }
    eprint!("Paste the link: ");
    std::io::stderr().flush()?;
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    let link = line.trim().trim_matches(['"', '\'']).trim().to_string();
    if link.is_empty() {
        return Err(plain("No link given."));
    }
    Ok(link)
}

/// What the VIDEO box says when captions couldn't be used: they never
/// arrived, or they arrived but couldn't be read.
fn failed(fetched: bool) -> &'static str {
    if fetched {
        "unreadable"
    } else {
        "couldn't fetch"
    }
}

/// Captions were refused for coming too often, and nothing else will do.
const REFUSED: &str = "YouTube is refusing captions for now because they were asked for too often. Try again in about 30 minutes.";

/// What to say when YouTube refuses captions for coming too often.
fn refused_message(other_lang: bool) -> String {
    if other_lang {
        "YouTube says captions were asked for too often (HTTP 429)".to_string()
    } else {
        format!(
            "YouTube says captions were asked for too often (HTTP 429), so transcribing on {HERE} and leaving captions alone for {} minutes",
            cooldown::PAUSE_SECS / 60
        )
    }
}

/// The address of a podcast episode's stream, in a file in `dir` for yt-dlp,
/// when that's where its sound is by yt-dlp's `answer` to looking it up. One
/// for the show's subscribers is refused.
fn stream_in(answer: &[u8], site: &Site, dir: &Path) -> Result<Option<PathBuf>> {
    if *site != Site::Known(Platform::ApplePodcasts) {
        return Ok(None);
    }
    match ytdlp::episode_sound(answer) {
        ytdlp::EpisodeSound::File => Ok(None),
        ytdlp::EpisodeSound::ForSubscribers => Err(plain(ytdlp::EPISODE_WITHOUT_SOUND)),
        ytdlp::EpisodeSound::Stream(address) => {
            let file = dir.join("stream");
            std::fs::write(&file, address).context("couldn't save where the episode is")?;
            Ok(Some(file))
        }
    }
}

/// No usable captions: download the audio and transcribe it locally.
/// Returns the transcript and how many seconds transcribing took.
fn transcribe_audio(
    origin: ytdlp::Origin,
    url: &str,
    site: &Site,
    dir: &Path,
    show: &Show,
) -> Result<(Vec<Timed>, f64)> {
    transcribe::ffmpeg_there()?;
    let model_dir = transcribe::ensure_model(show)?;
    show.carry_on()?;
    // A site sometimes refuses a download (HTTP 403) and allows the same
    // one a moment later, so try once more before giving up. The retry looks
    // the video up afresh, in case the saved lookup's links were the problem
    // (they expire after some hours, and the first model download is long).
    let audio = match ytdlp::download_audio(origin, dir, show, site) {
        Err(e) if format!("{e:#}").contains("HTTP Error 403") => {
            show.note(&format!(
                "{} refused the download, trying once more",
                capitalised(site.called())
            ));
            show.progress(Stage::Audio, None, "refused, trying again");
            show.wait(Duration::from_secs(3))?;
            // yt-dlp can't be left to look up a stream (see `EpisodeSound`).
            // It starts again in a folder of its own, as pieces of what came
            // before may not fit with those of the new one.
            let again = dir.join("again");
            let stream = match origin {
                ytdlp::Origin::Stream(_) => {
                    std::fs::create_dir(&again)?;
                    let (_, answer) = ytdlp::probe(url)?;
                    show.carry_on()?;
                    stream_in(&answer, site, &again)?
                }
                _ => None,
            };
            match &stream {
                Some(stream) => {
                    ytdlp::download_audio(ytdlp::Origin::Stream(stream), &again, show, site)?
                }
                None => ytdlp::download_audio(ytdlp::Origin::Link(url), dir, show, site)?,
            }
        }
        other => other?,
    };
    show.carry_on()?;

    show.start(Stage::Prepare, "Preparing audio");
    let wav = dir.join("audio-16k.wav");
    let converted = transcribe::to_wav16k(&audio, &wav);
    show.finish(Stage::Prepare, None, "");
    converted?;
    let _ = std::fs::remove_file(&audio);
    let samples = transcribe::read_wav(&wav)?;
    let _ = std::fs::remove_file(&wav);
    show.carry_on()?;

    show.start(Stage::Load, "Loading speech model");
    let model = transcribe::load(&model_dir);
    show.finish(Stage::Load, None, "");
    let mut model = model?;

    show.start(Stage::Transcribe, "Transcribing");
    let started = Instant::now();
    let audio_secs = samples.len() as f64 / 16_000.0;
    let glide = progress::Glide {
        piece: transcribe::SHORTEST_PIECE_SECS / audio_secs.max(1.0),
        guess_rate: GUESS_SPEED / audio_secs.max(1.0),
    };
    // The share done so far, and the seconds in when it was reported.
    let report = Mutex::new((0.0, 0.0));
    let finished = AtomicBool::new(false);
    let segs = std::thread::scope(|s| {
        // `run` only reports after each piece, so this moves the bar along in
        // between, at the speed measured so far.
        // If the system won't start another thread, the bar just jumps a
        // piece at a time, as it used to.
        let gliding = std::thread::Builder::new()
            .spawn_scoped(s, || {
                let mut shown: f64 = 0.0;
                while !finished.load(Ordering::Relaxed) {
                    let (done, at) = *report.lock().unwrap_or_else(PoisonError::into_inner);
                    let (now, left) = glide.at(done, at, started.elapsed().as_secs_f64());
                    shown = shown.max(now);
                    let left = left
                        .map(|l| format!("{} left", text::clock(l)))
                        .unwrap_or_default();
                    show.progress(Stage::Transcribe, Some(shown), &left);
                    std::thread::sleep(Duration::from_millis(100));
                }
            })
            .is_ok();
        let _stop = SetOnDrop(&finished);
        transcribe::run(&mut model, &samples, |frac| {
            *report.lock().unwrap_or_else(PoisonError::into_inner) =
                (frac, started.elapsed().as_secs_f64());
            if !gliding {
                show.progress(Stage::Transcribe, Some(frac), "");
            }
            show.carry_on()
        })
    });
    let segs = match segs {
        Ok(s) => s,
        Err(e) => {
            show.clear();
            return Err(e);
        }
    };
    let took = started.elapsed().as_secs_f64();
    let (heard, spent) = (text::clock(audio_secs), text::clock(took));
    show.finish(
        Stage::Transcribe,
        Some(format!("Transcribed {heard} of audio in {spent}")),
        &format!("{heard} in {spent}"),
    );
    Ok((segs, took))
}

/// Seconds of audio transcribed per second, a cautious guess used only until
/// the first piece is done. An M2 Mac mini manages about 27.
const GUESS_SPEED: f64 = 15.0;

/// Sets the flag when dropped, so the bar's thread stops even if `run` panics.
struct SetOnDrop<'a>(&'a AtomicBool);

impl Drop for SetOnDrop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Whether the transcript screen warns that it may not be English: it was
/// made by listening on this Mac, to a video the site doesn't say the
/// language of. (One it says isn't English isn't listened to.)
fn unknown_language(t: &Transcript, video_language: Option<&str>) -> bool {
    matches!(t.source, Source::Parakeet) && video_language.is_none()
}

/// Or that it isn't, by what a podcast says: its feed can be wrong, so it's
/// transcribed all the same.
fn other_language(t: &Transcript, video_language: Option<&str>) -> Option<String> {
    let language = video_language.filter(|l| !is_english(l))?;
    matches!(t.source, Source::Parakeet).then(|| language.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;

    #[test]
    fn one_made_here_says_so_in_the_terminal() {
        for (took, length, line) in [
            (
                Some(128.0),
                Some(3452.0),
                "Transcribed locally by Parakeet: 57:32 of audio in 2:08",
            ),
            (Some(128.0), None, "Transcribed locally by Parakeet in 2:08"),
            (None, Some(3452.0), "Transcribed locally by Parakeet"),
        ] {
            assert_eq!(made_here(took, length), line);
        }
    }

    #[test]
    fn only_one_made_here_of_a_video_in_an_unknown_language_is_warned_about() {
        let made = |source| Transcript {
            title: "Wetter".into(),
            channel: None,
            url: "https://youtu.be/x".into(),
            duration: None,
            source,
            blocks: Vec::new(),
        };
        for (n, (source, language, warned)) in [
            (Source::Parakeet, None, true),
            (Source::Parakeet, Some("en"), false),
            (Source::Captions("en".into()), None, false),
            (Source::AutoCaptions("de".into()), None, false),
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(unknown_language(&made(source), language), warned, "{n}");
        }
    }

    /// Timestamps in front of nothing, each paragraph, or each sentence, the
    /// sentences' times spread through the paragraph by how far in they are.
    #[test]
    fn timestamps_go_by_paragraph_or_by_sentence() {
        let t = Transcript {
            title: "Bridges".into(),
            channel: None,
            url: String::new(),
            duration: None,
            source: Source::Parakeet,
            blocks: vec![
                Block::Heading("Start".into()),
                Block::Para {
                    start: 60.0,
                    text: "One goes here. Two is next! And 3.5 stays whole".into(),
                },
                Block::Para {
                    start: 120.0,
                    text: "The last one.".into(),
                },
            ],
        };
        assert_eq!(
            t.body_as(0),
            "## Start\n\nOne goes here. Two is next! And 3.5 stays whole\n\nThe last one."
        );
        assert_eq!(
            t.body_as(1),
            "## Start\n\n[1:00] One goes here. Two is next! And 3.5 stays whole\n\n\
             [2:00] The last one."
        );
        let by_sentence = t.body_as(2);
        let lines: Vec<&str> = by_sentence.lines().collect();
        assert_eq!(lines[0], "## Start");
        assert_eq!(lines[2], "[1:00] One goes here.");
        // 15 of the 47 characters in, so a third of the way to 2:00.
        assert_eq!(lines[3], "[1:19] Two is next!");
        // And 28 in.
        assert_eq!(lines[4], "[1:36] And 3.5 stays whole");
        // The last paragraph runs on at about how long its words take.
        assert_eq!(lines[6], "[2:00] The last one.");
        assert_eq!(lines.len(), 7, "{by_sentence}");
    }

    #[test]
    fn sentences_end_only_before_a_new_one() {
        let said: Vec<&str> = sentences("Dr. who? Yes. e.g. this. \"Quoted.\" 2 more")
            .into_iter()
            .map(|(_, s)| s)
            .collect();
        assert_eq!(said, ["Dr. who?", "Yes. e.g. this.", "\"Quoted.\" 2 more"]);
    }

    /// What yt-dlp says of a video: which extractor read it, and its id.
    fn lookup(extractor: Option<&str>, id: Option<&str>) -> ytdlp::VideoInfo {
        let json = serde_json::json!({ "extractor_key": extractor, "id": id });
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn only_youtubes_own_videos_go_by_its_ids() {
        let watch = "https://www.youtube.com/watch?v=abc123XYZ_0";
        for (url, pasted, id, link) in [
            (watch, watch, "abc123XYZ_0", watch),
            // As pasted, where that's a link to it.
            (
                watch,
                "https://youtu.be/abc123XYZ_0?si=x",
                "abc123XYZ_0",
                "https://youtu.be/abc123XYZ_0?si=x",
            ),
            // Just its id, or a link that turns out to be to another.
            (watch, "abc123XYZ_0", "abc123XYZ_0", watch),
            (watch, "https://youtu.be/def456UVW_1", "abc123XYZ_0", watch),
            // yt-dlp didn't say.
            (
                "x",
                "https://youtu.be/abc123XYZ_0",
                "abc123XYZ_0",
                "https://youtu.be/abc123XYZ_0",
            ),
            // From anywhere else, where two can have the same id.
            (
                "https://example.com/a/video.mp4",
                "https://example.com/a/video.mp4?x",
                "https://example.com/a/video.mp4",
                "https://example.com/a/video.mp4",
            ),
        ] {
            let (key, kept) = known_as(&lookup(None, None), url, pasted);
            assert_eq!((key.as_str(), kept.as_str()), (id, link), "{pasted}");
            let said = known_as(&lookup(Some("Youtube"), Some("abc123XYZ_0")), url, pasted);
            if url != "https://example.com/a/video.mp4" {
                assert_eq!((said.0.as_str(), said.1.as_str()), (id, link), "{pasted}");
            }
        }
    }

    /// The same video however it's linked to (a short link, a shared one), as
    /// yt-dlp names it, and the address it gives kept with it.
    #[test]
    fn a_video_on_another_site_goes_by_yt_dlps_name_for_it() {
        let tiktok = "https://www.tiktok.com/@nasa/video/7106594312292453675";
        for pasted in [
            tiktok,
            "https://vm.tiktok.com/ZMabcdefg/",
            "https://www.tiktok.com/@nasa/video/7106594312292453675?is_from_webapp=1",
        ] {
            let (key, kept) = known_as(
                &lookup(Some("TikTok"), Some("7106594312292453675")),
                tiktok,
                pasted,
            );
            assert_eq!(key.as_str(), "tiktok 7106594312292453675", "{pasted}");
            assert_eq!(kept, tiktok);
        }
        // Its id could be a YouTube one's: it's still another video.
        let (key, _) = known_as(
            &lookup(Some("Reddit"), Some("abc123XYZ_0")),
            "https://www.reddit.com/r/space/comments/abc123XYZ_0/",
            "https://redd.it/abc123XYZ_0",
        );
        assert_eq!(key.as_str(), "reddit abc123XYZ_0");
        // A file or a page, by its address, as 0.3 kept it.
        let file = "https://example.com/a/video.mp4";
        let (key, kept) = known_as(&lookup(Some("Generic"), Some("video")), file, file);
        assert_eq!((key.as_str(), kept.as_str()), (file, file));
        // An id given as a number.
        let info: ytdlp::VideoInfo =
            serde_json::from_str(r#"{"extractor_key":"Facebook","id":1234567890123456}"#).unwrap();
        let facebook = "https://www.facebook.com/watch/?v=1234567890123456";
        let (key, _) = known_as(&info, facebook, facebook);
        assert_eq!(key.as_str(), "facebook 1234567890123456");
    }

    #[test]
    fn plain_answers_are_told_apart_from_faults() {
        assert!(
            plain("That link is a playlist.")
                .downcast_ref::<Plain>()
                .is_some()
        );
        let wrapped: Result<()> = Err(plain("No link given.")).context("Starting");
        assert!(wrapped.unwrap_err().downcast_ref::<Plain>().is_some());
        let fault = anyhow::anyhow!("yt-dlp finished but no audio file was saved");
        assert!(fault.downcast_ref::<Plain>().is_none());
    }
}
