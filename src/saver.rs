//! Keeping the audio or the video of a link, or the audio of a person's own
//! video: getting it, putting it in Transclip's folder, and in the library.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow};
use serde::Deserialize;

use crate::cleanup::{TempFolder, WORK};
use crate::dates::When;
use crate::history::VideoKey;
use crate::library::{Cleared, FROM_FILES, Item, JOINED, Kind, Library, Media, Part};
use crate::platform::{Platform, Site};
use crate::saving::{Papers as Which, Saving};
use crate::show::Show;
use crate::spoken::Spoken;
use crate::{media, plain, save, text, ytdlp};

/// A video that's been looked up, for keeping more of it than its words.
#[derive(Clone)]
pub struct Source {
    /// What yt-dlp said of it.
    pub answer: Vec<u8>,
    pub url: String,
    pub key: VideoKey,
    pub title: String,
    pub channel: Option<String>,
    pub link: String,
    pub site: Site,
}

/// More of what's said of a video, to go with it.
#[derive(Default, Deserialize)]
#[serde(default)]
struct More {
    upload_date: Option<String>,
    description: Option<String>,
    duration: Option<f64>,
}

/// The longest description that's kept, in letters.
const LONGEST: usize = 20_000;

/// Get it and keep it.
pub fn from_link(
    source: &Source,
    kind: Kind,
    saving: &Saving,
    library: &Library,
    show: &Show,
) -> Result<Item> {
    let all = ready(saving, library)?;
    // Beside where it's going, so that it's never moved from disk to disk.
    let work = working_folder(&all)?;
    let dir = work.path();
    let lookup = dir.join("lookup.json");
    std::fs::write(&lookup, &source.answer).context("couldn't save the lookup")?;
    let video = kind == Kind::Video;
    let stream = match ytdlp::episode_sound(&source.answer) {
        ytdlp::EpisodeSound::Stream(address)
            if source.site == Site::Known(Platform::ApplePodcasts) =>
        {
            let file = dir.join("stream");
            std::fs::write(&file, address)?;
            Some(file)
        }
        _ => None,
    };
    let get = |origin| ytdlp::download_kept(origin, video, saving.lines, dir, show, &source.site);
    let got = match &stream {
        Some(stream) => get(ytdlp::Origin::Stream(stream)),
        None => match get(ytdlp::Origin::Lookup(&lookup)) {
            // What was looked up can be too old to use by now.
            Err(e) if format!("{e:#}").contains("HTTP Error 403") => {
                show.carry_on()?;
                get(ytdlp::Origin::Link(&source.url))
            }
            other => other,
        },
    }?;
    show.carry_on()?;
    let mut facts = media::probe(&got)?;
    let mut file = got;
    if !video && facts.picture.is_some() {
        (file, _) = media::take_sound(&file, &facts, dir)?;
        facts = media::probe(&file)?;
    }
    show.carry_on()?;
    let more: More = serde_json::from_slice(&source.answer).unwrap_or_default();
    let folder = for_links(&all, kind, &source.site, source.channel.as_deref())?;
    let path = settle(&file, &folder, &source.title)?;
    let media = Media {
        kind,
        video_id: source.key.as_str().to_string(),
        title: source.title.clone(),
        whose: source.channel.clone(),
        link: Some(source.link.clone()),
        published: more.upload_date.as_deref().and_then(day),
        bytes: bytes(&path),
        path,
        kept: true,
        imported_from: None,
        length: facts.length.or(more.duration),
        picture: facts.picture.filter(|_| video),
        sound: facts.sound,
        filmed: None,
        description: more
            .description
            .map(|d| text::strip_controls(&d).chars().take(LONGEST).collect()),
    };
    put_in(library, &media)
}

/// How it's said whose the audio of a person's own video is.
const YOURS: &str = "Your video, ";

/// Whether it's the audio of a video of theirs, rather than an audio file.
pub fn taken(audio: &Item) -> bool {
    let whose = audio.media.whose.as_deref();
    whose.is_some_and(|w| w.starts_with(YOURS))
}

/// Take the sound out of a person's own video and keep it.
pub fn from_own(
    video: &Path,
    key: &VideoKey,
    title: &str,
    saving: &Saving,
    library: &Library,
) -> Result<Item> {
    let facts = media::probe(video)?;
    let work = working_folder(&ready(saving, library)?)?;
    let (file, _) = media::take_sound(video, &facts, work.path())?;
    no_wider(&file, &[video]);
    let taken = media::probe(&file)?;
    let folder = home_of(key, title, is_joined(key, library), saving, library)?;
    let path = settle(&file, &folder, title)?;
    let media = Media {
        kind: Kind::Audio,
        video_id: key.as_str().to_string(),
        title: title.to_string(),
        whose: Some(format!("{YOURS}{}", name_of(video))),
        link: None,
        published: None,
        bytes: bytes(&path),
        path,
        kept: true,
        imported_from: Some(save::display(video)),
        length: facts.length,
        picture: None,
        sound: taken.sound,
        filmed: facts.filmed,
        description: None,
    };
    put_in(library, &media)
}

/// Take the sound out of a video that's kept, and keep it as well.
pub fn from_kept(video: &Item, saving: &Saving, library: &Library) -> Result<Item> {
    let m = &video.media;
    if m.link.is_none() {
        let key = VideoKey::kept_as(&m.video_id);
        return from_own(&m.path, &key, &m.title, saving, library);
    }
    let facts = media::probe(&m.path)?;
    let all = ready(saving, library)?;
    let work = working_folder(&all)?;
    let (file, _) = media::take_sound(&m.path, &facts, work.path())?;
    let taken = media::probe(&file)?;
    let site = video.site().unwrap_or(Site::Other(String::new()));
    let folder = for_links(&all, Kind::Audio, &site, m.whose.as_deref())?;
    let path = settle(&file, &folder, &m.title)?;
    put_in(
        library,
        &Media {
            kind: Kind::Audio,
            bytes: bytes(&path),
            path,
            kept: true,
            picture: None,
            sound: taken.sound,
            ..m.clone()
        },
    )
}

/// A mark of what's in a file, that's the same wherever it's moved to: from how
/// big it is, its first and last parts, and a little from all the way through,
/// as all of a film takes a while. Two people's microphones can be the same size,
/// and quiet at both ends.
pub fn key_of(file: &Path) -> Result<VideoKey> {
    use std::io::{Read, Seek, SeekFrom};
    const PART: u64 = 1 << 20;
    const LITTLE: u64 = 1 << 14;
    const PLACES: u64 = 256;
    let mut from = std::fs::File::open(file).context("couldn't read that file")?;
    let whole = from.metadata()?.len();
    let mut parts = whole.to_le_bytes().to_vec();
    let mut read = |at: u64, long: u64| -> Result<()> {
        from.seek(SeekFrom::Start(at))?;
        from.by_ref().take(long).read_to_end(&mut parts)?;
        Ok(())
    };
    if whole <= PART * 2 + LITTLE * PLACES {
        read(0, whole)?;
    } else {
        read(0, PART)?;
        for n in 0..PLACES {
            read(PART + (whole - PART * 2) / PLACES * n, LITTLE)?;
        }
        read(whole - PART, PART)?;
    }
    let mark = crate::transcribe::sha256_of(&parts);
    Ok(VideoKey::file(&mark[..24]))
}

/// Copy a person's own file that's on another drive into Transclip's folder, and
/// list that, as the one there couldn't be opened once the drive's taken out.
/// `tell` is told how far it's got, and stops it by going wrong.
pub fn copy_in(
    file: &Piece,
    saving: &Saving,
    library: &Library,
    tell: &mut dyn FnMut(f64) -> Result<()>,
) -> Result<Item> {
    let work = working_folder(&ready(saving, library)?)?;
    let name = Path::new("copy").with_extension(file.path.extension().unwrap_or_default());
    let there = work.path().join(name);
    copy(file.path, &there, tell).context("couldn't copy it")?;
    no_wider(&there, &[file.path]);
    let folder = home_of(file.key, file.title, false, saving, library)?;
    let path = settle(&there, &folder, file.title)?;
    let media = Media {
        kept: true,
        imported_from: Some(save::display(file.path)),
        ..own(&path, file.key, file.title.to_string(), file.facts)
    };
    put_in(library, &media)
}

/// Copy a file a part at a time, so that it can be stopped.
fn copy(from: &Path, to: &Path, tell: &mut dyn FnMut(f64) -> Result<()>) -> Result<()> {
    use std::io::{Read, Write};
    let (mut from, mut to) = (std::fs::File::open(from)?, std::fs::File::create(to)?);
    let there = from.metadata()?;
    let mut part = vec![0; 4 << 20];
    let mut done = 0;
    loop {
        let n = from.read(&mut part)?;
        if n == 0 {
            break;
        }
        to.write_all(&part[..n])?;
        done += n as u64;
        tell(done as f64 / there.len().max(1) as f64)?;
    }
    if done != there.len() {
        return Err(anyhow!("not all of it was there"));
    }
    if let Ok(when) = there.modified() {
        let _ = to.set_modified(when);
    }
    to.sync_all()?;
    Ok(())
}

/// Nobody else can open what's made of a person's files who couldn't open them.
fn no_wider(made: &Path, than: &[&Path]) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).ok().map(|m| m.permissions().mode());
        let theirs = than.iter().filter_map(|p| mode(p));
        let least = theirs.fold(0o666, |least, mode| least & mode) | 0o600;
        if let Some(now) = mode(made) {
            let least = std::fs::Permissions::from_mode(now & least);
            let _ = std::fs::set_permissions(made, least);
        }
    }
    #[cfg(not(unix))]
    let _ = (made, than);
}

fn kind_of(facts: &media::Facts) -> Kind {
    match facts.picture {
        Some(_) => Kind::Video,
        None => Kind::Audio,
    }
}

/// A person's own file, where it is.
fn own(path: &Path, key: &VideoKey, title: String, facts: &media::Facts) -> Media {
    Media {
        kind: kind_of(facts),
        video_id: key.as_str().to_string(),
        title,
        whose: None,
        link: None,
        published: None,
        bytes: bytes(path),
        path: path.to_path_buf(),
        kept: false,
        imported_from: None,
        length: facts.length,
        picture: facts.picture.clone(),
        sound: facts.sound.clone(),
        filmed: facts.filmed.clone(),
        description: None,
    }
}

/// List a file of theirs that something's been made from, unless it is
/// already. If it's been moved since it was, it's where it is now. If it was in
/// the list of recent files when that was `cleared`, it's back in it.
pub fn made_from(
    file: &Path,
    key: &VideoKey,
    facts: &media::Facts,
    library: &Library,
    cleared: Option<&Cleared>,
) -> Result<()> {
    let kind = kind_of(facts);
    let trouble = |e| anyhow!("Couldn't write in the list: {e}");
    let kept = library.by_path(file).map_err(trouble)?;
    if kept.is_some_and(|i| i.media.kept) {
        return Ok(());
    }
    let had = library.of_video(key.as_str()).map_err(trouble)?;
    let had = || had.iter().filter(|i| i.media.kind == kind);
    if let Some(item) = had().find(|i| i.there()) {
        return match cleared {
            Some(cleared) => library.used_again(item.id, cleared).map_err(trouble),
            None => Ok(()),
        };
    }
    for moved in had().filter(|i| !i.media.kept) {
        library.delete(moved.id).map_err(trouble)?;
    }
    put_in(library, &own(file, key, title_of(file), facts)).map(|_| ())
}

/// One of the files to be joined.
pub struct Piece<'a> {
    pub path: &'a Path,
    pub key: &'a VideoKey,
    pub title: &'a str,
    pub facts: &'a media::Facts,
    /// How big it was when it was chosen.
    pub bytes: u64,
}

impl Piece<'_> {
    /// It's still there, as it was: joined without it, or half of it, what came
    /// out would look as if it was all there.
    fn as_it_was(&self) -> Result<()> {
        match std::fs::metadata(self.path) {
            Ok(m) if m.is_file() && m.len() == self.bytes => Ok(()),
            Ok(m) if m.is_file() => Err(plain(format!(
                "{} has changed since it was chosen. Choose it again.",
                self.title
            ))),
            _ => Err(plain(format!("{} isn't where it was.", self.title))),
        }
    }

    pub fn part(&self) -> Part {
        Part {
            key: self.key.as_str().to_string(),
            title: self.title.to_string(),
            length: self.facts.length,
            video: self.facts.picture.is_some(),
        }
    }
}

/// "Made from 3 files".
pub fn from_so_many(files: usize) -> String {
    format!("Made from {files} files")
}

/// Join files in one, called `name`, and keep it. `tell` is told how far it's
/// got, and stops it by going wrong.
pub fn joined(
    files: &[Piece],
    kind: Kind,
    name: &str,
    saving: &Saving,
    library: &Library,
    tell: &mut dyn FnMut(f64) -> Result<()>,
) -> Result<Item> {
    files.iter().try_for_each(Piece::as_it_was)?;
    let work = working_folder(&ready(saving, library)?)?;
    let pieces: Vec<media::Piece> = files.iter().map(|f| (f.path, f.facts)).collect();
    let (file, _) = media::join(&pieces, kind, name, work.path(), tell)?;
    files.iter().try_for_each(Piece::as_it_was)?;
    tell(1.0)?;
    let theirs: Vec<&Path> = files.iter().map(|f| f.path).collect();
    no_wider(&file, &theirs);
    let facts = media::probe(&file)?;
    let keys: Vec<VideoKey> = files.iter().map(|f| f.key.clone()).collect();
    let key = VideoKey::joined(&keys);
    let folder = home_of(&key, name, true, saving, library)?;
    let path = settle(&file, &folder, name)?;
    let media = Media {
        kind,
        whose: Some(from_so_many(files.len())),
        kept: true,
        ..own(&path, &key, name.to_string(), &facts)
    };
    let item = put_in(library, &media)?;
    let parts: Vec<Part> = files.iter().map(Piece::part).collect();
    // Without this its own page can't say what it's from, but it's kept.
    let _ = library.join(key.as_str(), &parts);
    Ok(item)
}

/// How often it's tried, when another program has the list.
const TRIES: usize = 8;

fn put_in(library: &Library, media: &Media) -> Result<Item> {
    let mut tried = 0;
    loop {
        let done = library.add(media).and_then(|id| library.one(id));
        let why = match done {
            Ok(Some(item)) => return Ok(item),
            Ok(None) => "it isn't there".to_string(),
            Err(e) => e.to_string(),
        };
        tried += 1;
        if tried < TRIES {
            std::thread::sleep(std::time::Duration::from_millis(250));
            continue;
        }
        // It may have taken an hour to make, so it's left where it is.
        let place = save::display(&media.path);
        return Err(match media.kept {
            true => anyhow!("It's at {place}, but couldn't be put in the list: {why}"),
            false => anyhow!("Couldn't put it in the list: {why}"),
        });
    }
}

/// Transclip's folder, made if it's missing.
fn ready(saving: &Saving, library: &Library) -> Result<PathBuf> {
    let all = saving
        .folder()
        .ok_or_else(|| plain("Transclip can't find your home folder."))?;
    library
        .keeps_in(&all)
        .map_err(|e| anyhow!("Couldn't write in the list: {e}"))?;
    made(&all)?;
    Ok(all)
}

fn made(folder: &Path) -> Result<()> {
    make_private(folder)
        .with_context(|| format!("couldn't make the folder {}", save::display(folder)))
}

/// Where what's kept from a link goes: its kind, its site, and for a podcast its
/// show.
fn for_links(all: &Path, kind: Kind, site: &Site, whose: Option<&str>) -> Result<PathBuf> {
    let mut folder = all.join(match kind {
        Kind::Audio => "Audio",
        Kind::Video => "Videos",
    });
    if site.is_podcasts() {
        folder.push("Podcasts");
        folder.extend(whose.map(save::file_name));
    } else {
        folder.push(match site.name() {
            "" => "Other sites".to_string(),
            name => save::file_name(name),
        });
    }
    made(&folder)?;
    Ok(folder)
}

/// The folder that all that's made of something of theirs goes in, made if it
/// hasn't been: "Joined/Beach day (30 Dec 2026, 14.05)". What's made of it later
/// goes in the same one.
pub fn home_of(
    key: &VideoKey,
    name: &str,
    joined: bool,
    saving: &Saving,
    library: &Library,
) -> Result<PathBuf> {
    let trouble = |e| anyhow!("Couldn't write in the list: {e}");
    let had = library.home(key.as_str(), name).map_err(trouble)?;
    if let Some(had) = had.filter(|h| h.is_dir()) {
        return Ok(had);
    }
    let place = ready(saving, library)?.join(if joined { JOINED } else { FROM_FILES });
    made(&place)?;
    let called = format!("{} ({})", save::file_name(name), When::now().for_a_name());
    for n in 1..1000 {
        let folder = match n {
            1 => place.join(&called),
            n => place.join(format!("{called} {n}")),
        };
        match make_one(&folder) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => {
                let place = save::display(&place);
                return Err(e).with_context(|| format!("couldn't make a folder in {place}"));
            }
            Ok(()) => {
                library
                    .set_home(key.as_str(), name, &folder)
                    .map_err(trouble)?;
                return Ok(folder);
            }
        }
    }
    let place = save::display(&place);
    Err(anyhow!("couldn't find a free name in {place}"))
}

/// Whether it's what several files have been joined in.
pub fn is_joined(key: &VideoKey, library: &Library) -> bool {
    library
        .made_from(key.as_str())
        .is_ok_and(|parts| !parts.is_empty())
}

/// What's written down of something that's been listened to.
pub struct Papers<'a> {
    /// What listened to it.
    pub by: &'a str,
    /// The transcript, with its name on top.
    pub text: String,
    pub spoken: &'a Spoken,
    /// All that was answered, and what of, if it's not of all of it.
    pub answer: Option<(&'a [u8], Option<&'a str>)>,
    /// Whether all of that is in the others.
    pub whole: bool,
}

impl Papers<'_> {
    /// Save them in `folder`, those that Options says. What's saved is there even
    /// if the rest can't be: where the text is, what there is to say, and whether
    /// every word that was paid for is somewhere.
    pub fn save(&self, folder: &Path, which: &Which) -> (Option<PathBuf>, Vec<String>, bool) {
        let by = self.by;
        let mut said = Vec::new();
        let mut put = |name: &str, ending: &str, all: &[u8]| {
            // Not once the run is being stopped (see `cleanup::deliver`).
            let done = crate::cleanup::deliver(|| put_beside(folder, name, ending, all));
            done.map_err(|e| said.push(format!("Couldn't save its {name}: {e:#}.")))
                .ok()
        };
        // First, as it's all there is that was paid for.
        let answer = self.answer.filter(|_| which.original || !self.whole);
        let mut kept = false;
        if let Some((all, of)) = answer {
            let of = of.map_or(String::new(), |of| format!(", {}", save::file_name(of)));
            kept = put(&format!("Transcript ({by}){of}"), "json", all).is_some();
        }
        let mut text = None;
        if which.text && !self.text.is_empty() {
            let all = format!("{}\n", self.text);
            text = put(&format!("Transcript ({by})"), "txt", all.as_bytes());
        }
        let subtitles = self.spoken.subtitles().filter(|_| which.subtitles);
        if let Some(all) = subtitles {
            put(&format!("Subtitles ({by})"), "srt", all.as_bytes());
        }
        if !self.whole && kept {
            said.push(format!(
                "Some of {by}' words aren't in the transcript. All of them are in the full original, which is saved with it."
            ));
        } else if !self.whole {
            said.push(format!("Some of {by}' words aren't in the transcript."));
        }
        (text, said, self.whole || kept)
    }
}

/// What a paid answer is of.
pub struct Of<'a> {
    pub key: &'a VideoKey,
    pub title: &'a str,
    pub site: &'a Site,
    /// Its channel or show, for a link.
    pub whose: Option<&'a str>,
}

impl Of<'_> {
    /// Save all that ElevenLabs answered with, whatever Options says, as there's
    /// something in it that's nowhere else: with what's made of a file of
    /// theirs, or where the audio of a link goes.
    pub fn keep_answer(&self, all: &[u8]) -> Result<PathBuf> {
        let library = Library::here().map_err(|e| anyhow!("Couldn't open the list: {e}"))?;
        self.keep_in(all, &crate::settings::Settings::kept().saving, &library)
    }

    /// Save its words as text in the same place, and all of the answer if it's
    /// said to be, or if it has words that aren't in the text (it isn't
    /// `whole`). Where the text is.
    pub fn keep_words(&self, text: &str, all: &[u8], whole: bool) -> Result<PathBuf> {
        let library = Library::here().map_err(|e| anyhow!("Couldn't open the list: {e}"))?;
        let saving = crate::settings::Settings::kept().saving;
        let (folder, name) = self.place(&saving, &library)?;
        let text = format!("{text}\n");
        crate::cleanup::deliver(|| {
            if saving.papers.original || !whole {
                put_beside(&folder, &name, "json", all)?;
            }
            put_beside(&folder, &name, "txt", text.as_bytes())
        })
    }

    fn keep_in(&self, all: &[u8], saving: &Saving, library: &Library) -> Result<PathBuf> {
        let (folder, name) = self.place(saving, library)?;
        crate::cleanup::deliver(|| put_beside(&folder, &name, "json", all))
    }

    /// Where what was answered goes, and what it's called there.
    fn place(&self, saving: &Saving, library: &Library) -> Result<(PathBuf, String)> {
        let name = "Transcript (ElevenLabs)";
        if *self.site == Site::Own {
            let joined = is_joined(self.key, library);
            let home = home_of(self.key, self.title, joined, saving, library)?;
            return Ok((home, name.to_string()));
        }
        let all = ready(saving, library)?;
        let folder = for_links(&all, Kind::Audio, self.site, self.whose)?;
        Ok((folder, format!("{}, {name}", save::file_name(self.title))))
    }

    /// What to say when some of its words aren't in the transcript, with all of
    /// them saved. And whether they could be.
    pub fn some_missing(&self, all: &[u8]) -> (String, bool) {
        let missing = "Some of ElevenLabs' words aren't in the transcript.";
        match self.keep_answer(all) {
            Ok(file) => {
                let file = save::display(&file);
                (format!("{missing} All of them are in {file}."), true)
            }
            Err(e) => (
                format!("{missing} All of them couldn't be saved: {e:#}."),
                false,
            ),
        }
    }

    /// If it's an answer that couldn't be read, save that, and say where it is.
    pub fn unread(&self, e: anyhow::Error) -> anyhow::Error {
        let Some(crate::scribe::Unread { all, paid }) = e.downcast_ref() else {
            return e;
        };
        let unread = "ElevenLabs answered in a way that Transclip can't read.";
        plain(match self.keep_answer(all) {
            Ok(file) => {
                if let Some(paid) = paid {
                    paid.settled();
                }
                format!(
                    "{unread} What you paid for isn't lost: all of it is in {}.",
                    save::display(&file)
                )
            }
            Err(e) => format!("{unread} It couldn't be saved either: {e:#}."),
        })
    }
}

/// Make one that isn't there, that only this person can open.
fn make_one(folder: &Path) -> std::io::Result<()> {
    let make = std::fs::DirBuilder::new();
    #[cfg(unix)]
    let make = {
        let mut make = make;
        std::os::unix::fs::DirBuilderExt::mode(&mut make, 0o700);
        make
    };
    make.create(folder)
}

/// Save what's written of something in its folder, called `name`, or that with a
/// number if it's taken. Never over another.
pub fn put_beside(folder: &Path, name: &str, ending: &str, all: &[u8]) -> Result<PathBuf> {
    use std::io::Write;
    let mut file = tempfile::Builder::new()
        .prefix(WORK)
        .tempfile_in(folder)
        .with_context(|| format!("couldn't save in {}", save::display(folder)))?;
    file.write_all(all)?;
    file.as_file().sync_all()?;
    let (_, work) = file.keep().map_err(|e| e.error)?;
    let named = work.with_extension(ending);
    let done = std::fs::rename(&work, &named)
        .map_err(anyhow::Error::from)
        .and_then(|()| settle(&named, folder, name));
    if done.is_err() {
        let _ = std::fs::remove_file(&work);
        let _ = std::fs::remove_file(&named);
    }
    done
}

/// Call something that's been joined something else, with its folder and the
/// files in that which Transclip named after it. If any of it can't be, it's all
/// as it was.
pub fn rename(key: &VideoKey, was: &str, now: &str, library: &Library) -> Result<()> {
    let trouble = |e| anyhow!("Couldn't write in the list: {e}");
    let (old, new) = (save::file_name(was), save::file_name(now));
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut go = |from: &Path, to: &Path| -> Result<()> {
        // A Mac's disk takes "beach day" for "Beach day", which is there: it's
        // the same one, called otherwise.
        let same = from.canonicalize().ok().zip(to.canonicalize().ok());
        if to.exists() && !same.is_some_and(|(a, b)| a == b) {
            return Err(plain(format!("There's a {} there already.", name_of(to))));
        }
        std::fs::rename(from, to)
            .with_context(|| format!("couldn't rename {}", save::display(from)))?;
        moved.push((from.to_path_buf(), to.to_path_buf()));
        Ok(())
    };
    let mut all = || -> Result<()> {
        // Those in the bin as well, as they're in the same folder. The same files
        // can be joined under another name too, and that one isn't changed.
        let items = library.all_of_video(key.as_str()).map_err(trouble)?;
        let ours = |i: &Item| i.media.kept && i.media.title == was;
        let items: Vec<_> = items.into_iter().filter(ours).collect();
        let home = library.home(key.as_str(), was).map_err(trouble)?;
        for path in items.iter().map(|i| &i.media.path).chain(&home) {
            if library.is_out(path).map_err(trouble)? {
                return Err(plain("The drive it's on isn't here just now."));
            }
        }
        let home = home.filter(|h| h.is_dir());
        let there = match &home {
            Some(home) => {
                // As it was but for its name: when it's from stays.
                let called = name_of(home);
                let rest = called.strip_prefix(&old).unwrap_or_default();
                let there = home.with_file_name(format!("{new}{rest}"));
                go(home, &there)?;
                Some(there)
            }
            None => None,
        };
        let mut files = Vec::new();
        for item in items {
            let mut path = item.media.path.clone();
            if let (Some(home), Some(there)) = (&home, &there)
                && let Ok(inside) = path.strip_prefix(home)
            {
                path = there.join(inside);
            }
            let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned());
            let rest = stem.as_deref().and_then(|s| s.strip_prefix(&old));
            // Just that, or that with a number, as another was there.
            let rest = rest.filter(|r| r.is_empty() || r.starts_with(" ("));
            if let Some(rest) = rest.filter(|_| path.is_file()) {
                let ending = path.extension().unwrap_or_default().to_string_lossy();
                let to = path.with_file_name(format!("{new}{rest}.{ending}"));
                go(&path, &to)?;
                path = to;
            }
            files.push((item.id, path));
        }
        library
            .rename(key.as_str(), (was, now), &files, there.as_deref())
            .map_err(trouble)
    };
    let done = all();
    if done.is_err() {
        for (from, to) in moved.iter().rev() {
            let _ = std::fs::rename(to, from);
        }
    }
    done
}

/// Make a folder, and any it's in that aren't there, that only this person can
/// open. One that's there already is left as it is.
pub fn make_private(folder: &Path) -> std::io::Result<()> {
    let mut make = std::fs::DirBuilder::new();
    make.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut make, 0o700);
    make.create(folder)
}

/// How long one that was left behind is kept: another Transclip may be using it,
/// on a Mac that's been asleep.
const LEFT_BEHIND: std::time::Duration = std::time::Duration::from_secs(7 * 86_400);

/// A folder to work in, inside `folder`, that's gone afterwards. If the power
/// went, or it was made to stop, one's still there with a whole film in it
/// maybe, so any that are old go now.
fn working_folder(folder: &Path) -> Result<TempFolder> {
    clear_old_work(folder, LEFT_BEHIND);
    TempFolder::in_folder(folder)
        .with_context(|| format!("couldn't save in {}", save::display(folder)))
}

/// Only folders of Transclip's own, by the name it gives them.
fn clear_old_work(folder: &Path, older: std::time::Duration) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let ours = entry.file_name().to_string_lossy().starts_with(WORK);
        // Not what a link is to.
        let is_folder = entry.file_type().is_ok_and(|t| t.is_dir());
        let changed = entry.metadata().and_then(|m| m.modified());
        let old = changed.is_ok_and(|c| c.elapsed().is_ok_and(|age| age > older));
        if ours && is_folder && old {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Move a file onto one that was made to hold its place. That can be on another
/// disk, if Options says another folder since.
fn put_over(file: &Path, place: &Path) -> std::io::Result<()> {
    match std::fs::rename(file, place) {
        Err(e) if e.kind() == std::io::ErrorKind::CrossesDevices => copy_over(file, place),
        done => done,
    }
}

/// The same, by a copy beside it, so that it's never there half done.
fn copy_over(file: &Path, place: &Path) -> std::io::Result<()> {
    let folder = place.parent().unwrap_or(Path::new("."));
    let mut copy = tempfile::Builder::new().prefix(WORK).tempfile_in(folder)?;
    let mut from = std::fs::File::open(file)?;
    std::io::copy(&mut from, &mut copy)?;
    copy.as_file()
        .set_permissions(from.metadata()?.permissions())?;
    copy.as_file().sync_all()?;
    copy.persist(place).map_err(|e| e.error)?;
    let _ = std::fs::remove_file(file);
    Ok(())
}

/// Move a finished file to `folder` under its title, or the next free name.
/// Never over another.
fn settle(file: &Path, folder: &Path, title: &str) -> Result<PathBuf> {
    let base = save::file_name(title);
    let ending = file.extension().and_then(|e| e.to_str()).unwrap_or("bin");
    for n in 1..1000 {
        let name = match n {
            1 => format!("{base}.{ending}"),
            n => format!("{base} ({n}).{ending}"),
        };
        let path = folder.join(name);
        // Taken first, so that two at once can't have the same.
        let taken = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path);
        match taken {
            Ok(_) => {
                return match put_over(file, &path) {
                    Ok(()) => Ok(path),
                    Err(e) => {
                        let _ = std::fs::remove_file(&path);
                        Err(e).context("couldn't put it in its folder")
                    }
                };
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => {
                let folder = save::display(folder);
                return Err(e).with_context(|| format!("couldn't save in {folder}"));
            }
        }
    }
    Err(anyhow!(
        "couldn't find a free name in {}",
        save::display(folder)
    ))
}

fn bytes(path: &Path) -> u64 {
    std::fs::metadata(path).map_or(0, |m| m.len())
}

pub fn title_of(file: &Path) -> String {
    text::strip_controls(&file.file_stem().unwrap_or_default().to_string_lossy())
}

pub fn name_of(file: &Path) -> String {
    text::strip_controls(&file.file_name().unwrap_or_default().to_string_lossy())
}

/// "20261227" as "27 Dec 2026".
fn day(yt_dlps: &str) -> Option<String> {
    let whole = yt_dlps.len() == 8 && yt_dlps.bytes().all(|b| b.is_ascii_digit());
    let (y, m, d) = whole.then(|| (&yt_dlps[..4], &yt_dlps[4..6], &yt_dlps[6..]))?;
    crate::dates::Day::typed(&format!("{y}-{m}-{d}")).map(|d| d.full())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_finished_file_never_goes_over_another() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("audio");
        std::fs::create_dir(&folder).unwrap();
        for (n, name) in ["A - B.opus", "A - B (2).opus", "A - B (3).opus"]
            .into_iter()
            .enumerate()
        {
            let file = dir.path().join("kept.opus");
            std::fs::write(&file, n.to_string()).unwrap();
            let path = settle(&file, &folder, "A / B").unwrap();
            assert_eq!(path, folder.join(name));
            assert_eq!(std::fs::read_to_string(path).unwrap(), n.to_string());
            assert!(!file.exists());
        }
    }

    /// Two microphones at once: as big as each other, and quiet at both ends.
    #[test]
    fn two_recordings_are_never_taken_for_one() {
        let dir = tempfile::tempdir().unwrap();
        let track = |name: &str, says: u8| {
            let mut sound = vec![0; 12_000_000];
            sound[5_000_000..5_200_000].fill(says);
            let path = dir.path().join(name);
            std::fs::write(&path, &sound).unwrap();
            key_of(&path).unwrap()
        };
        assert_ne!(track("Host.wav", 1), track("Guest.wav", 2));
        assert_eq!(track("Host.wav", 1), track("Host, copied.wav", 1));
    }

    /// It can be stopped part way, and what's there isn't left half copied.
    #[test]
    fn copying_one_in_can_be_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("film.mp4"), dir.path().join("copy.mp4"));
        std::fs::write(&from, vec![7; 20_000_000]).unwrap();
        let mut shares = Vec::new();
        copy(&from, &to, &mut |share| {
            shares.push(share);
            Ok(())
        })
        .unwrap();
        assert!(shares.len() > 3 && shares.is_sorted() && shares.last() == Some(&1.0));
        assert_eq!(std::fs::read(&to).unwrap(), std::fs::read(&from).unwrap());
        let when = |p: &Path| std::fs::metadata(p).unwrap().modified().unwrap();
        assert_eq!(when(&to), when(&from));
        let mut parts = 0;
        let stopped = copy(&from, &to, &mut |_| {
            parts += 1;
            Err(anyhow!("stopped"))
        });
        assert!(stopped.is_err() && parts == 1);
        assert_eq!(std::fs::metadata(&from).unwrap().len(), 20_000_000);
    }

    /// Only they could open the film, so only they can open what's made of it.
    #[cfg(unix)]
    #[test]
    fn what_is_made_is_no_more_open_than_what_it_is_from() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let file = |name: &str, mode: u32| {
            let path = dir.path().join(name);
            std::fs::write(&path, "x").unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
            path
        };
        let (open, private) = (file("open", 0o644), file("private", 0o400));
        let made = file("made", 0o644);
        no_wider(&made, &[&open, &open]);
        assert_eq!(mode(&made), 0o644);
        no_wider(&made, &[&open, &private]);
        // They can still change or delete it themselves.
        assert_eq!(mode(&made), 0o600);
        let folder = dir.path().join("Transclip/audio");
        make_private(&folder).unwrap();
        assert_eq!(
            (mode(&folder), mode(folder.parent().unwrap())),
            (0o700, 0o700)
        );
        make_private(dir.path()).unwrap();
    }

    #[test]
    fn a_file_that_has_gone_or_changed_is_not_joined() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Beach day.mp4");
        std::fs::write(&path, "a film").unwrap();
        let (key, facts) = (VideoKey::file("a"), media::Facts::default());
        let piece = Piece {
            path: &path,
            key: &key,
            title: "Beach day",
            facts: &facts,
            bytes: 6,
        };
        piece.as_it_was().unwrap();
        std::fs::write(&path, "a longer film").unwrap();
        let why = piece.as_it_was().unwrap_err().to_string();
        assert!(why.contains("has changed"), "{why}");
        std::fs::remove_file(&path).unwrap();
        let why = piece.as_it_was().unwrap_err().to_string();
        assert_eq!(why, "Beach day isn't where it was.");
    }

    #[test]
    fn a_file_is_known_wherever_it_is_and_whatever_its_name() {
        let dir = tempfile::tempdir().unwrap();
        let put = |name: &str, words: &[u8]| {
            let path = dir.path().join(name);
            std::fs::write(&path, words).unwrap();
            key_of(&path).unwrap()
        };
        let long: Vec<u8> = (0..3_000_000u32).map(|n| (n % 251) as u8).collect();
        let key = put("a.mp4", &long);
        assert_eq!(put("b.mov", &long), key);
        assert_eq!(key.site("/a.mp4"), Site::Own);
        for at in [0, 1_500_000, 2_999_999] {
            let mut other = long.clone();
            other[at] ^= 1;
            assert_ne!(put("c.mp4", &other), key, "{at}");
        }
        assert_ne!(put("d.mp4", &long[1..]), key);
        assert_ne!(put("e.mp4", b""), put("f.mp4", b"x"));
    }

    #[test]
    fn only_old_work_of_its_own_is_cleared_away() {
        let dir = tempfile::tempdir().unwrap();
        let film = dir.path().join("Beach day.mp4");
        std::fs::write(&film, "a film").unwrap();
        for folder in [".transclip-left", "transclip-mine", "Films"] {
            std::fs::create_dir(dir.path().join(folder)).unwrap();
            std::fs::write(dir.path().join(folder).join("joined.mp4"), "x").unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.path().join("Films"), dir.path().join(".transclip-link"))
            .unwrap();
        let there = |name: &str| dir.path().join(name).exists();
        // One that's in use now stays.
        clear_old_work(dir.path(), LEFT_BEHIND);
        assert!(there(".transclip-left"));
        std::thread::sleep(std::time::Duration::from_millis(20));
        clear_old_work(dir.path(), std::time::Duration::from_millis(1));
        assert!(!there(".transclip-left"));
        for stays in [
            "Beach day.mp4",
            "transclip-mine/joined.mp4",
            "Films/joined.mp4",
        ] {
            assert!(there(stays), "{stays}");
        }
    }

    /// By itself, once, and where it is now if it's been moved.
    #[test]
    fn a_file_something_is_made_from_is_listed() {
        let dir = tempfile::tempdir().unwrap();
        let library = Library::open(&dir.path().join("library.db")).unwrap();
        let film = dir.path().join("Beach day.mp4");
        std::fs::write(&film, "a film").unwrap();
        let key = key_of(&film).unwrap();
        let facts = media::Facts::known(60.0, Some("1080p H.264"), Some("AAC stereo"));
        let list = |path: &Path| {
            made_from(path, &key, &facts, &library, None).unwrap();
            let all = library.list(Kind::Video).unwrap();
            assert_eq!(all.len(), 1);
            all[0].clone()
        };
        let first = list(&film);
        assert!(!first.media.kept && first.own());
        assert_eq!(list(&film), first);
        let moved = dir.path().join("Sunday.mp4");
        std::fs::rename(&film, &moved).unwrap();
        let now = list(&moved);
        assert_eq!(
            (now.media.path, now.media.title.as_str()),
            (moved.clone(), "Sunday")
        );
        assert_eq!(std::fs::read(&moved).unwrap(), b"a film");
    }

    #[test]
    fn a_day_is_read_as_yt_dlp_writes_it() {
        assert_eq!(day("20261227").as_deref(), Some("27 Dec 2026"));
        for no in ["", "2026", "20261327", "2026122é", "NA"] {
            assert_eq!(day(no), None);
        }
    }

    /// A library, and settings that keep files in a folder beside it.
    fn kept_in() -> (tempfile::TempDir, Library, Saving) {
        let dir = tempfile::tempdir().unwrap();
        let library = Library::open(&dir.path().join("library.db")).unwrap();
        let saving = Saving {
            folder: Some(dir.path().join("Transclip")),
            ..Saving::default()
        };
        (dir, library, saving)
    }

    fn names(folder: &Path) -> Vec<String> {
        let all = std::fs::read_dir(folder).into_iter().flatten().flatten();
        let mut all: Vec<String> = all
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        all.sort();
        all
    }

    #[test]
    fn links_go_by_what_they_are_and_where_they_are_from() {
        let dir = tempfile::tempdir().unwrap();
        let place = |kind, site: Site, whose: Option<&str>| {
            let folder = for_links(dir.path(), kind, &site, whose).unwrap();
            assert!(folder.is_dir());
            let inside = folder.strip_prefix(dir.path()).unwrap();
            inside.display().to_string().replace('\\', "/")
        };
        let known = Site::Known;
        for (kind, site, whose, there) in [
            (
                Kind::Video,
                known(Platform::YouTube),
                Some("Me"),
                "Videos/YouTube",
            ),
            (
                Kind::Audio,
                known(Platform::Facebook),
                None,
                "Audio/Facebook",
            ),
            (
                Kind::Audio,
                known(Platform::ApplePodcasts),
                Some("News / Now"),
                "Audio/Podcasts/News - Now",
            ),
            (
                Kind::Audio,
                known(Platform::ApplePodcasts),
                None,
                "Audio/Podcasts",
            ),
            (
                Kind::Audio,
                Site::Other(String::new()),
                None,
                "Audio/Other sites",
            ),
        ] {
            assert_eq!(place(kind, site, whose), there);
        }
    }

    /// Made only when it's asked for, once, and never one that's there.
    #[test]
    fn each_thing_of_theirs_has_a_folder_of_its_own() {
        let (dir, library, saving) = kept_in();
        let all = dir.path().join("Transclip");
        let (a, b) = (VideoKey::file("a"), VideoKey::file("b"));
        let home = |key: &VideoKey, name: &str, joined| {
            home_of(key, name, joined, &saving, &library).unwrap()
        };
        let first = home(&a, "Beach day", true);
        assert_eq!(names(&all), ["Joined"]);
        let called = name_of(&first);
        assert!(
            called.starts_with("Beach day (") && called.ends_with(')'),
            "{called}"
        );
        assert!(called.contains(", ") && !called.contains(':'), "{called}");
        // The same one, for what's made of it later.
        assert_eq!(home(&a, "Beach day", true), first);
        // Another that's called the same, in the same minute or not.
        let second = home(&b, "Beach day", true);
        assert!(second != first && second.is_dir());
        // One that's been deleted is made again.
        std::fs::remove_dir(&first).unwrap();
        assert!(home(&a, "Beach day", true).is_dir());
        let own = home(&a, "Walk / home", false);
        assert!(name_of(&own).starts_with("Walk - home ("));
        assert_eq!(names(&all), ["From my files", "Joined"]);
    }

    fn papers<'a>(spoken: &'a Spoken, answer: &'a [u8], whole: bool) -> Papers<'a> {
        Papers {
            by: "ElevenLabs",
            text: "Beach day\n\nIs it on?".into(),
            spoken,
            answer: Some((answer, None)),
            whole,
        }
    }

    fn said() -> Spoken {
        Spoken {
            words: vec![crate::spoken::Word {
                text: "Hello.".into(),
                start: 0.5,
                end: 1.0,
                who: None,
                sound: false,
            }],
            ..Spoken::default()
        }
    }

    #[test]
    fn what_is_written_is_saved_beside_it_and_never_over_another() {
        let dir = tempfile::tempdir().unwrap();
        let (spoken, answer) = (said(), br#"{"words":[], "odd": "\u00e9"}"#);
        let which = Saving::default().papers;
        let all = papers(&spoken, answer, true);
        let (text, wrong, _) = all.save(dir.path(), &which);
        assert!(wrong.is_empty(), "{wrong:?}");
        let three = [
            "Subtitles (ElevenLabs).srt",
            "Transcript (ElevenLabs).json",
            "Transcript (ElevenLabs).txt",
        ];
        assert_eq!(names(dir.path()), three);
        let read = |name: &str| std::fs::read(dir.path().join(name)).unwrap();
        // Byte for byte, as it's the original.
        assert_eq!(read("Transcript (ElevenLabs).json"), answer);
        assert_eq!(
            std::fs::read(text.unwrap()).unwrap(),
            b"Beach day\n\nIs it on?\n"
        );
        assert!(read("Subtitles (ElevenLabs).srt").starts_with(b"1\n00:00:00,500"));
        // Again, with those there left as they were.
        std::fs::write(dir.path().join(three[2]), "changed by hand").unwrap();
        all.save(dir.path(), &which);
        assert_eq!(names(dir.path()).len(), 6);
        assert_eq!(read(three[2]), b"changed by hand");
        // Part of what was paid for says which part.
        let part = Papers {
            text: String::new(),
            spoken: &Spoken::default(),
            answer: Some((answer, Some("Day 1/2"))),
            ..papers(&spoken, answer, true)
        };
        let two = tempfile::tempdir().unwrap();
        assert_eq!(part.save(two.path(), &which).0, None);
        assert_eq!(names(two.path()), ["Transcript (ElevenLabs), Day 1-2.json"]);
    }

    /// Only those that are ticked: but what was paid for is always there if some
    /// of it is nowhere else.
    #[test]
    fn only_what_is_ticked_is_saved_unless_something_would_be_lost() {
        let (spoken, answer) = (said(), b"{}");
        let none = Which {
            text: false,
            subtitles: false,
            original: false,
        };
        let saved = |whole, which: &Which| {
            let dir = tempfile::tempdir().unwrap();
            let (_, wrong, _) = papers(&spoken, answer, whole).save(dir.path(), which);
            (names(dir.path()), wrong)
        };
        assert_eq!(saved(true, &none), (vec![], vec![]));
        let only = Which {
            subtitles: true,
            ..none
        };
        assert_eq!(saved(true, &only).0, ["Subtitles (ElevenLabs).srt"]);
        let (there, wrong) = saved(false, &none);
        assert_eq!(there, ["Transcript (ElevenLabs).json"]);
        assert!(wrong[0].contains("full original"), "{wrong:?}");
        // One that can't be saved doesn't stop the rest being tried, and it's
        // said.
        let gone = std::env::temp_dir().join("transclip-not-there");
        let (text, wrong, _) = papers(&spoken, answer, true).save(&gone, &Saving::default().papers);
        assert_eq!((text, wrong.len()), (None, 3));
        // Nor is it said to be saved when it isn't.
        let (_, wrong, kept) =
            papers(&spoken, answer, false).save(&gone, &Saving::default().papers);
        assert!(!kept);
        assert!(
            wrong.iter().all(|w| !w.contains("is saved with it")),
            "{wrong:?}"
        );
    }

    /// Something joined, with a video, audio and text in its folder.
    fn joined_one(library: &Library, saving: &Saving) -> (VideoKey, PathBuf) {
        let key = VideoKey::joined(&[VideoKey::file("a"), VideoKey::file("b")]);
        let home = home_of(&key, "Beach day", true, saving, library).unwrap();
        for (kind, file) in [
            (Kind::Video, "Beach day.mp4"),
            (Kind::Audio, "Beach day.m4a"),
        ] {
            let path = home.join(file);
            std::fs::write(&path, file).unwrap();
            let media = Media {
                video_id: key.as_str().into(),
                path,
                ..Media::known(kind, "Beach day", 60.0)
            };
            library.add(&media).unwrap();
        }
        std::fs::write(home.join("Transcript (Parakeet).txt"), "words").unwrap();
        (key, home)
    }

    #[test]
    fn a_new_name_goes_on_its_folder_its_files_and_in_the_list() {
        let (_dir, library, saving) = kept_in();
        let (key, home) = joined_one(&library, &saving);
        rename(&key, "Beach day", "Summer / 2026", &library).unwrap();
        let now = library
            .home(key.as_str(), "Summer / 2026")
            .unwrap()
            .unwrap();
        assert!(!home.exists() && now.is_dir());
        // When it was made is as it was.
        let when = name_of(&home).replacen("Beach day", "", 1);
        assert_eq!(name_of(&now), format!("Summer - 2026{when}"));
        assert_eq!(
            names(&now),
            [
                "Summer - 2026.m4a",
                "Summer - 2026.mp4",
                "Transcript (Parakeet).txt"
            ]
        );
        let items = library.of_video(key.as_str()).unwrap();
        assert_eq!(items.len(), 2);
        for item in items {
            assert!(item.there(), "{:?}", item.media.path);
            assert_eq!(item.media.title, "Summer / 2026");
        }
        // What's made of it next goes in there too.
        let next = home_of(&key, "Summer / 2026", true, &saving, &library).unwrap();
        assert_eq!(next, now);
    }

    /// If any of it can't be, it's all as it was.
    #[test]
    fn a_new_name_that_is_taken_changes_nothing() {
        let (_dir, library, saving) = kept_in();
        let (key, home) = joined_one(&library, &saving);
        // Something of theirs is called that, in the same folder.
        std::fs::write(home.join("Sunday.m4a"), "mine").unwrap();
        let before = names(&home);
        let why = rename(&key, "Beach day", "Sunday", &library).unwrap_err();
        assert!(
            why.to_string()
                .contains("There's a Sunday.m4a there already.")
        );
        assert_eq!(names(&home), before);
        assert_eq!(std::fs::read(home.join("Sunday.m4a")).unwrap(), b"mine");
        for item in library.of_video(key.as_str()).unwrap() {
            assert!(item.there() && item.media.title == "Beach day");
        }
        let there = library.home(key.as_str(), "Beach day").unwrap();
        assert_eq!(there, Some(home));
    }

    /// What's in the bin is in the same folder, so it can still be put back, or
    /// deleted for good.
    #[test]
    fn a_new_name_goes_on_what_is_in_the_bin_too() {
        for back in [true, false] {
            let (_dir, library, saving) = kept_in();
            let (key, _) = joined_one(&library, &saving);
            let all = library.of_video(key.as_str()).unwrap();
            let audio = all.iter().find(|i| i.media.kind == Kind::Audio).unwrap().id;
            library.delete(audio).unwrap();
            rename(&key, "Beach day", "Summer", &library).unwrap();
            let item = library.one(audio).unwrap().unwrap();
            assert!(item.there() && item.media.path.ends_with("Summer.m4a"));
            if back {
                library.restore(audio).unwrap();
                assert_eq!(library.of_video(key.as_str()).unwrap().len(), 2);
            } else {
                library.wipe(audio).unwrap();
                assert!(!item.media.path.exists());
            }
        }
    }

    #[test]
    fn the_same_files_joined_under_another_name_keep_it() {
        let (_dir, library, saving) = kept_in();
        let (key, _) = joined_one(&library, &saving);
        let other = home_of(&key, "Beach", true, &saving, &library).unwrap();
        let file = other.join("Beach.mp4");
        std::fs::write(&file, "another").unwrap();
        let media = Media {
            video_id: key.as_str().into(),
            path: file.clone(),
            ..Media::known(Kind::Video, "Beach", 60.0)
        };
        library.add(&media).unwrap();
        rename(&key, "Beach", "Summer", &library).unwrap();
        let mut now: Vec<_> = library.of_video(key.as_str()).unwrap();
        now.sort_by_key(|i| i.id);
        let titles: Vec<_> = now.iter().map(|i| i.media.title.as_str()).collect();
        assert_eq!(titles, ["Beach day", "Beach day", "Summer"]);
        assert!(now.iter().all(Item::there));
        assert!(!file.exists());
        // And the other way, from the longer one.
        rename(&key, "Beach day", "Autumn", &library).unwrap();
        let now = library.of_video(key.as_str()).unwrap();
        assert!(now.iter().all(Item::there));
        assert_eq!(now.iter().filter(|i| i.media.title == "Summer").count(), 1);
    }

    /// Nothing could be renamed on it, so nothing's said to be.
    #[test]
    fn a_name_is_not_changed_while_its_drive_is_out() {
        let dir = tempfile::tempdir().unwrap();
        let library = Library::open(&dir.path().join("library.db")).unwrap();
        let drive = dir.path().join("drive");
        std::fs::create_dir(&drive).unwrap();
        let saving = Saving {
            folder: Some(drive.join("Transclip")),
            ..Saving::default()
        };
        let (key, home) = joined_one(&library, &saving);
        std::fs::rename(&drive, dir.path().join("out")).unwrap();
        let why = rename(&key, "Beach day", "Summer", &library).unwrap_err();
        assert!(why.to_string().contains("isn't here just now"), "{why}");
        let there = library.home(key.as_str(), "Beach day").unwrap();
        assert_eq!(there, Some(home));
        for item in library.of_video(key.as_str()).unwrap() {
            assert_eq!(item.media.title, "Beach day");
        }
    }

    /// As when Options says a folder on another disk since its own was made.
    #[test]
    fn a_file_is_moved_whole_from_one_disk_to_another() {
        let dir = tempfile::tempdir().unwrap();
        let (file, place) = (dir.path().join("a.mp4"), dir.path().join("b.mp4"));
        std::fs::write(&file, "a film").unwrap();
        std::fs::write(&place, "").unwrap();
        copy_over(&file, &place).unwrap();
        assert_eq!(std::fs::read(&place).unwrap(), b"a film");
        assert_eq!(names(dir.path()), ["b.mp4"]);
        // If it can't be, it's still where it was, and nothing's left behind.
        std::fs::write(&file, "another").unwrap();
        assert!(copy_over(&file, &dir.path().join("none/b.mp4")).is_err());
        assert_eq!(names(dir.path()), ["a.mp4", "b.mp4"]);
        #[cfg(target_os = "linux")]
        if let Ok(other) = tempfile::tempdir_in("/dev/shm") {
            let made = settle(&file, other.path(), "Beach day").unwrap();
            assert_eq!(std::fs::read(made).unwrap(), b"another");
            assert!(!file.exists());
        }
    }
}
