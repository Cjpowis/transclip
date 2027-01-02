//! Reading video and audio files, taking the sound out of a video, and joining
//! several in one, with ffmpeg. All that's asked of ffmpeg for this is here, so
//! that something else could do it one day.

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use serde::Deserialize;
use serde_json::Value;

use crate::library::Kind;
use crate::{plain, text};

/// Endings of files that are listed as videos, and as audio.
const VIDEOS: [&str; 22] = [
    "mp4", "mov", "m4v", "mkv", "webm", "avi", "wmv", "flv", "mpg", "mpeg", "m2v", "mts", "m2ts",
    "ts", "3gp", "3g2", "ogv", "vob", "asf", "divx", "mxf", "f4v",
];
const AUDIO: [&str; 17] = [
    "m4a", "mp3", "wav", "aac", "flac", "ogg", "oga", "opus", "aif", "aiff", "wma", "amr", "caf",
    "ac3", "mka", "m4b", "alac",
];

/// Whether a file is a video, by its name; None if it's neither.
pub fn is_video(path: &Path) -> Option<bool> {
    let ending = path.extension()?.to_str()?.to_ascii_lowercase();
    let ending = ending.as_str();
    match () {
        () if VIDEOS.contains(&ending) => Some(true),
        () if AUDIO.contains(&ending) => Some(false),
        () => None,
    }
}

/// What a file is, as ffmpeg reads it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    pub length: Option<f64>,
    /// "1080p H.264, 30 frames a second"; None if it has no pictures.
    pub picture: Option<String>,
    /// "AAC stereo, 48 kHz"; None if it has no sound.
    pub sound: Option<String>,
    /// ffmpeg's name for how its sound is kept.
    codec: Option<String>,
    /// As the camera wrote it, "2026-08-12".
    pub filmed: Option<String>,
    /// How long it says it is, if it ends well before that: not all of it's
    /// there. `length` is how much is.
    pub cut_short: Option<f64>,
    /// It starts with some that isn't shown, as a trimmed clip can. That would
    /// be back if it was joined to another as it is.
    hidden: bool,
    /// When its sound starts and ends, if that's known.
    heard: Option<(f64, f64)>,
    /// How it's all kept, to tell whether it can be joined to another as it is:
    /// its pictures, and its sound.
    kept_as: [Option<String>; 2],
    /// Where each of those is in the file.
    places: [Option<u64>; 2],
    shape: Option<Shape>,
    hz: Option<u32>,
    mono: bool,
}

#[cfg(test)]
impl Facts {
    /// For other pages' tests.
    pub fn known(length: f64, picture: Option<&str>, sound: Option<&str>) -> Facts {
        Facts {
            length: Some(length),
            picture: picture.map(Into::into),
            sound: sound.map(Into::into),
            ..Facts::default()
        }
    }
}

/// How its pictures look, for making others like them.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Shape {
    /// As it's shown, the right way up.
    size: (u32, u32),
    rate: Option<f64>,
    light: Light,
    /// Its colours are as standard definition has them.
    sd: bool,
    /// Every other line at a time, as old cameras wrote them.
    lines: bool,
}

/// How bright its pictures can be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Light {
    Plain,
    /// HDR that looks right enough as if it were plain, as an iPhone's does.
    Hlg,
    Pq,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Probed {
    streams: Vec<Value>,
    format: Option<Format>,
    /// The first of what's in it, or the last.
    packets: Option<Vec<Packet>>,
}

#[derive(Deserialize)]
struct Packet {
    stream_index: Option<u64>,
    pts_time: Option<String>,
    duration_time: Option<String>,
    /// "KD_": it isn't to be shown, if there's a D.
    #[serde(default)]
    flags: String,
}

impl Packet {
    fn at(&self) -> Option<f64> {
        self.pts_time.as_deref()?.parse().ok()
    }

    fn end(&self) -> Option<f64> {
        let long = self.duration_time.as_deref().and_then(|d| d.parse().ok());
        Some(self.at()? + long.unwrap_or(0.0))
    }
}

#[derive(Deserialize)]
struct Stream {
    codec_type: Option<String>,
    codec_name: Option<String>,
    height: Option<u32>,
    width: Option<u32>,
    avg_frame_rate: Option<String>,
    channels: Option<u32>,
    sample_rate: Option<String>,
    #[serde(default)]
    disposition: Disposition,
}

#[derive(Default, Deserialize)]
struct Disposition {
    /// A cover, not a video.
    #[serde(default)]
    attached_pic: u8,
}

#[derive(Deserialize)]
struct Format {
    format_name: Option<String>,
    duration: Option<String>,
    #[serde(default)]
    tags: std::collections::HashMap<String, String>,
}

/// A file for ffmpeg: whatever's in its name, never an address or an option.
fn as_file(path: &Path) -> OsString {
    let mut file = OsString::from("file:");
    file.push(path);
    file
}

/// Only files are ever read, whatever a file says to.
const ONLY_FILES: [&str; 2] = ["-protocol_whitelist", "file"];

/// Kinds of file that only say how long they are by how big they are, which can
/// be many times too short.
const GUESSED: [&str; 8] = ["aac", "mp3", "ac3", "eac3", "dts", "truehd", "amr", "loas"];

/// How much later one can end than was seen, in seconds, and be all there.
const ALL_THERE: f64 = 1.0;

/// Look at a file, without playing it.
pub fn probe(path: &Path) -> Result<Facts> {
    let read = ask(
        path,
        &[
            "-show_streams",
            "-show_format",
            // With a mark of how its pictures are to be read.
            "-show_data_hash",
            "sha256",
            // And how it starts.
            "-show_packets",
            "-read_intervals",
            "%+#40",
        ],
    )?;
    let Some(probed) = read else {
        return Err(plain(
            "That file can't be read. It may be damaged, or protected from copying.",
        ));
    };
    let guessed = probed.format.as_ref().is_some_and(|f| {
        let name = f.format_name.as_deref().unwrap_or_default();
        GUESSED.contains(&name)
    });
    let known = probed.format.is_some();
    let mut facts = facts(probed);
    match facts.length {
        // What's said is only right if the end's there.
        Some(says) if !guessed => {
            if ends(path, says)?.is_some_and(|end| end + ALL_THERE < says)
                && let Some(real) = measured(path)?
                && real + ALL_THERE < says
            {
                facts.cut_short = Some(says);
                facts.length = Some(real);
            }
        }
        says if known => facts.length = measured(path)?.or(says),
        _ => {}
    }
    Ok(facts)
}

/// Ask ffprobe about a file. None, if it can't be read.
fn ask(path: &Path, what: &[&str]) -> Result<Option<Probed>> {
    let out = crate::program::command("ffprobe")
        .and_then(|mut c| {
            c.args(["-v", "error"])
                .args(ONLY_FILES)
                .args(["-print_format", "json"])
                .args(what)
                .arg("-i")
                .arg(as_file(path))
                .stdin(Stdio::null())
                .output()
        })
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => anyhow!("ffmpeg isn't on your PATH"),
            _ => e.into(),
        })?;
    crate::cleanup::after_helper(out.status, false);
    let read = serde_json::from_slice::<Probed>(&out.stdout).ok();
    Ok(read.filter(|_| out.status.success()))
}

/// When the last of a file that says it's `says` long ends, by looking near
/// there. None, if that can't be told.
fn ends(path: &Path, says: f64) -> Result<Option<f64>> {
    let from = format!("{:.3}%", (says - 3.0).max(0.0));
    let read = ask(path, &["-show_packets", "-read_intervals", &from])?;
    // With none there, or nothing to be read there at all, it isn't.
    let last = match read {
        Some(Probed { packets, .. }) => match packets {
            Some(packets) => packets.iter().filter_map(Packet::end).reduce(f64::max),
            None => return Ok(None),
        },
        None => None,
    };
    Ok(Some(last.unwrap_or(0.0)))
}

/// How long a file really is, from going all the way through it.
fn measured(path: &Path) -> Result<Option<f64>> {
    let mut c = ffmpeg()?;
    let out = c
        .args(ONLY_FILES)
        .arg("-i")
        .arg(as_file(path))
        .args(["-map", "0:v:0?", "-map", "0:a:0?", "-c", "copy"])
        .args(["-progress", "pipe:1", "-nostats", "-f", "null", "-"])
        .stdin(Stdio::null())
        .output()?;
    crate::cleanup::after_helper(out.status, false);
    let said = String::from_utf8_lossy(&out.stdout);
    let last = said
        .lines()
        .rev()
        .find_map(|l| l.strip_prefix("out_time_us="));
    let last = last.and_then(|t| t.trim().parse::<f64>().ok());
    Ok(last.map(|t| t / 1e6).filter(|t| *t > 0.0))
}

/// What has to be the same of the pictures, and of the sound, of two files for
/// one to be put on the end of the other as they are.
const PICTURES_AS: [&str; 13] = [
    "codec_name",
    "profile",
    "width",
    "height",
    "pix_fmt",
    "sample_aspect_ratio",
    "field_order",
    "color_range",
    "color_space",
    "color_transfer",
    "color_primaries",
    "time_base",
    "extradata_hash",
];
const SOUND_AS: [&str; 7] = [
    "codec_name",
    "profile",
    "sample_rate",
    "sample_fmt",
    "channels",
    "channel_layout",
    "extradata_hash",
];

/// How far round it's to be turned to be shown, in degrees.
fn turned(stream: &Value) -> i64 {
    let by = stream["side_data_list"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|d| d["rotation"].as_f64());
    let tag = || stream["tags"]["rotate"].as_str()?.parse::<f64>().ok();
    by.or_else(tag).unwrap_or(0.0).round() as i64
}

fn shape(raw: &Value, s: &Stream, rate: Option<f64>) -> Option<Shape> {
    let (w, h) = (f64::from(s.width?), f64::from(s.height?));
    // Some old cameras' dots aren't square.
    let wider = raw["sample_aspect_ratio"].as_str().and_then(|r| {
        let (a, b) = r.split_once(':')?;
        let (a, b) = (a.parse::<f64>().ok()?, b.parse::<f64>().ok()?);
        (a > 0.0 && b > 0.0).then_some(a / b)
    });
    let w = (w * wider.unwrap_or(1.0)).round();
    let upright = turned(raw).rem_euclid(180) == 90;
    let (w, h) = if upright { (h, w) } else { (w, h) };
    let light = match raw["color_transfer"].as_str() {
        Some("arib-std-b67") => Light::Hlg,
        Some("smpte2084") => Light::Pq,
        _ => Light::Plain,
    };
    let sd = match raw["color_space"].as_str() {
        Some("smpte170m" | "bt470bg") => true,
        None | Some("unknown") => h.min(w) < 700.0,
        _ => false,
    };
    let lines = matches!(raw["field_order"].as_str(), Some("tt" | "bb" | "tb" | "bt"));
    // What encodes them needs even numbers.
    let even = |n: f64| (n as u32).max(2) / 2 * 2;
    Some(Shape {
        size: (even(w), even(h)),
        rate,
        light,
        sd,
        lines,
    })
}

/// "00:00:10.021000000", as some files say how long a part of them is.
fn clock_time(words: &str) -> Option<f64> {
    words.split(':').try_fold(0.0, |so_far, part| {
        Some(so_far * 60.0 + part.trim().parse::<f64>().ok()?)
    })
}

/// When a part of a file starts and ends.
fn span(raw: &Value) -> Option<(f64, f64)> {
    let number = |name: &str| raw[name].as_str()?.parse::<f64>().ok();
    let long = number("duration").or_else(|| clock_time(raw["tags"]["DURATION"].as_str()?))?;
    let start = number("start_time").unwrap_or(0.0);
    Some((start, start + long))
}

fn facts(probed: Probed) -> Facts {
    let streams: Vec<(Stream, &Value)> = probed
        .streams
        .iter()
        .filter_map(|raw| Some((Stream::deserialize(raw).ok()?, raw)))
        .collect();
    let find = |kind: &str| {
        streams
            .iter()
            .find(|(s, _)| s.codec_type.as_deref() == Some(kind) && s.disposition.attached_pic == 0)
    };
    let of = |kind: &str| find(kind).map(|(s, _)| s);
    let as_kept = |kind: &str, names: &[&str]| {
        find(kind).map(|(_, raw)| {
            let mut all: Vec<String> = names.iter().map(|n| raw[*n].to_string()).collect();
            all.push(turned(raw).to_string());
            all.join(" ")
        })
    };
    let place = |kind: &str| find(kind).and_then(|(_, raw)| raw["index"].as_u64());
    let rate_of = |s: &Stream| {
        let (a, b) = s.avg_frame_rate.as_deref()?.split_once('/')?;
        let rate = a.parse::<f64>().ok()? / b.parse::<f64>().ok()?;
        (rate.is_finite() && rate >= 1.0).then_some(rate)
    };
    // A little of the sound isn't shown in most, for how it's encoded.
    let hidden = probed.packets.iter().flatten().any(|p| {
        let picture = p.stream_index.is_some() && p.stream_index == place("video");
        let before = if picture { -0.001 } else { -0.1 };
        p.flags.contains('D') && p.at().is_some_and(|at| at < before)
    });
    let picture = of("video").map(|s| {
        // The shorter side, which is what "1080p" says of an upright one too.
        let lines = match (s.width, s.height) {
            (Some(w), Some(h)) => w.min(h),
            _ => 0,
        };
        let size = match lines {
            0 => String::new(),
            2160.. => "4K ".into(),
            n => format!("{n}p "),
        };
        let rate = rate_of(s).map(f64::round);
        let rate = rate.map_or(String::new(), |r| format!(", {r} frames a second"));
        format!("{size}{}{rate}", codec_name(s.codec_name.as_deref()))
    });
    let audio = of("audio");
    let sound = audio.map(|s| {
        let channels = match s.channels {
            Some(1) => " mono".to_string(),
            Some(2) => " stereo".into(),
            Some(n) => format!(" {n} channels"),
            None => String::new(),
        };
        let hz = s.sample_rate.as_deref().and_then(|r| r.parse::<f64>().ok());
        let hz = hz.map_or(String::new(), |hz| {
            let khz = (hz / 100.0).round() / 10.0;
            format!(", {khz} kHz")
        });
        format!("{}{channels}{hz}", codec_name(s.codec_name.as_deref()))
    });
    let tag = |name: &str| probed.format.as_ref().and_then(|f| f.tags.get(name));
    let filmed = tag("com.apple.quicktime.creationdate")
        .or_else(|| tag("creation_time"))
        .and_then(|t| t.get(..10))
        // What a file with no clock says.
        .filter(|d| d.is_char_boundary(4) && &d[..4] > "1970")
        .map(text::strip_controls);
    Facts {
        length: probed
            .format
            .as_ref()
            .and_then(|f| f.duration.as_deref()?.parse().ok()),
        picture,
        sound,
        codec: audio.and_then(|s| s.codec_name.clone()),
        filmed,
        cut_short: None,
        hidden,
        heard: find("audio").and_then(|(_, raw)| span(raw)),
        kept_as: [as_kept("video", &PICTURES_AS), as_kept("audio", &SOUND_AS)],
        places: [place("video"), place("audio")],
        shape: find("video").and_then(|(s, raw)| shape(raw, s, rate_of(s))),
        hz: audio.and_then(|s| s.sample_rate.as_deref()?.parse().ok()),
        mono: audio.is_some_and(|s| s.channels == Some(1)),
    }
}

fn codec_name(codec: Option<&str>) -> String {
    match codec.unwrap_or_default() {
        "h264" => "H.264".into(),
        "hevc" => "HEVC".into(),
        "mpeg4" | "msmpeg4v3" => "MPEG-4".into(),
        "vp8" | "vp9" | "av1" | "aac" | "mp3" | "flac" | "alac" | "wmav2" => {
            codec.unwrap_or_default().to_ascii_uppercase()
        }
        "opus" => "Opus".into(),
        "vorbis" => "Vorbis".into(),
        "ac3" | "eac3" => "Dolby".into(),
        "dts" => "DTS".into(),
        pcm if pcm.starts_with("pcm_") => "WAV".into(),
        "" => "Unknown".into(),
        other => text::strip_controls(other),
    }
}

impl Facts {
    /// The ending for its sound as it is, or None if there's none that most
    /// players know, so it has to be made into another.
    fn ending(&self) -> Option<&'static str> {
        Some(match self.codec.as_deref()? {
            "aac" | "alac" => "m4a",
            "mp3" => "mp3",
            "opus" => "opus",
            "vorbis" => "ogg",
            "flac" => "flac",
            "ac3" => "ac3",
            _ => return None,
        })
    }
}

/// How sound's made into AAC: 192 kb/s, or 128 if it's mono. Given about 4 bits
/// for each sample in a channel, ffmpeg 9.1 can go round and round for ever on a
/// simple sound. That starts between 3.3 and 3.7, and these are under 3, as long
/// as there are enough samples. Fewer bits instead made words harder to hear.
fn aac(mono: bool, hz: u32) -> Vec<&'static str> {
    let mut how = vec!["-c:a", "aac", "-b:a", if mono { "128k" } else { "192k" }];
    if hz < 44_100 {
        how.extend(["-ar", "48000"]);
    }
    how
}

/// Take the sound out of a video into `dir`, as it is if it can be, so that
/// nothing is lost. The new file, and whether it's just as it was.
pub fn take_sound(video: &Path, facts: &Facts, dir: &Path) -> Result<(PathBuf, bool)> {
    if facts.sound.is_none() {
        return Err(plain("There's no sound in that video."));
    }
    let as_is = facts.ending();
    let out = dir.join(format!("sound.{}", as_is.unwrap_or("m4a")));
    let mut c = ffmpeg()?;
    c.args(ONLY_FILES).arg("-i").arg(as_file(video));
    c.args(["-map", "0:a:0", "-vn", "-map_metadata", "0"]);
    match as_is {
        Some(_) => c.args(["-c:a", "copy"]),
        None => c.args(aac(facts.mono, facts.hz.unwrap_or(48_000))),
    };
    let secs = facts.length.unwrap_or(0.0);
    finish(c, &out, secs, Needs::WhatItCan, &mut |_| Ok(()))
        .map_err(|e| anyhow!("the sound couldn't be taken out: {e:#}"))?;
    Ok((out, as_is.is_some()))
}

/// Whether these can be joined as they are, so that nothing is lost: all of
/// their pictures and sound, or just the sound.
pub fn alike(files: &[&Facts], kind: Kind) -> bool {
    let same = |f: &dyn Fn(&Facts) -> String| files.windows(2).all(|two| f(two[0]) == f(two[1]));
    // All of it's there, and all of that's shown.
    let whole = files.iter().all(|f| !f.hidden && f.cut_short.is_none());
    whole
        && match kind {
            Kind::Audio => {
                files
                    .iter()
                    .all(|f| f.piece().is_some() && f.heard_throughout())
                    && same(&|f| format!("{:?}", f.kept_as[1]))
            }
            Kind::Video => same(&|f| format!("{:?} {:?}", f.kept_as, f.places)),
        }
}

/// How far from a file's own start and end its sound's can be, in seconds, for
/// it to be taken as the whole of it.
const THROUGHOUT: f64 = 0.15;

impl Facts {
    /// Its sound lasts as long as it does. If that isn't known, how long they
    /// are once they're joined tells.
    fn heard_throughout(&self) -> bool {
        self.heard
            .zip(self.length)
            .is_none_or(|((from, to), long)| {
                from.abs() < THROUGHOUT && (long - to).abs() < THROUGHOUT
            })
    }

    /// The ending for its sound on its own just as it is, as part of a longer
    /// one. None if it can't be.
    fn piece(&self) -> Option<&'static str> {
        self.ending().or_else(|| self.is_wav().then_some("wav"))
    }

    fn is_wav(&self) -> bool {
        self.codec.as_deref().is_some_and(|c| c.starts_with("pcm_"))
    }

    /// Nothing was left out of its sound to make it smaller.
    fn whole_sound(&self) -> bool {
        self.is_wav() || matches!(self.codec.as_deref(), Some("flac" | "alac"))
    }
}

/// One of the files to be joined, and what it is.
pub type Piece<'a> = (&'a Path, &'a Facts);

/// Join files in `dir`, called `name`, in the order they're in: their pictures
/// with their sound, or only their sound. As they are, if they're alike, and
/// otherwise made again in one kind. The new file, and whether it's just as they
/// were. `tell` is told how far it's got, and stops it by going wrong.
pub fn join(
    files: &[Piece],
    kind: Kind,
    name: &str,
    dir: &Path,
    tell: &mut dyn FnMut(f64) -> Result<()>,
) -> Result<(PathBuf, bool)> {
    let facts: Vec<&Facts> = files.iter().map(|(_, f)| *f).collect();
    let mut secs = 0.0;
    for f in &facts {
        secs += f
            .length
            .ok_or_else(|| anyhow!("it isn't known how long one of them is"))?;
    }
    let job = Join {
        files,
        secs,
        name,
        dir,
    };
    // What came out has to be as long as they are together, and the same way
    // up as they are.
    let right = |out: &Path, near: f64, up: bool| {
        let shown = |f: &Facts| f.shape.map(|s| s.size).filter(|_| kind == Kind::Video);
        probe(out).is_ok_and(|made| {
            made.length.is_some_and(|long| (long - secs).abs() < near)
                && (!up || shown(&made) == shown(facts[0]))
        })
    };
    // One that's gone would be left out, without a word.
    let all_there = || match files.iter().find(|(path, _)| !path.is_file()) {
        Some((gone, _)) => Err(plain(format!(
            "{} isn't where it was.",
            crate::saver::name_of(gone)
        ))),
        None => Ok(()),
    };
    all_there()?;
    let many = files.len() as f64;
    if alike(&facts, kind) {
        let joined = match kind {
            Kind::Audio => job.sound_as_it_is(tell),
            Kind::Video => job.as_they_are(tell),
        };
        tell(0.0)?;
        all_there()?;
        // If it isn't, or it couldn't be done, they weren't as alike as they
        // said.
        if let Ok(out) = joined {
            if right(&out, 0.2 + many * 0.03, true) {
                return Ok((out, true));
            }
            let _ = std::fs::remove_file(out);
        }
    }
    let out = match kind {
        Kind::Audio => job.sound_again(tell),
        Kind::Video => job.again(tell),
    }?;
    if !right(&out, 0.5 + many * 0.05, false) {
        let _ = std::fs::remove_file(out);
        return Err(anyhow!(
            "it didn't come out as long as they are together, so it wasn't kept"
        ));
    }
    Ok((out, false))
}

/// An ffmpeg that reads only files, and writes over what it's told to.
fn ffmpeg() -> Result<Command> {
    let mut c = crate::program::command("ffmpeg").map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => anyhow!("ffmpeg isn't on your PATH"),
        _ => e.into(),
    })?;
    c.args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y"]);
    Ok(c)
}

/// What ffmpeg calls one channel.
const MONO: &str = "mono";

/// The most frames a second that are made.
const FASTEST: f64 = 60.0;

/// Files that are being joined.
struct Join<'a> {
    files: &'a [Piece<'a>],
    /// How long they are together.
    secs: f64,
    name: &'a str,
    /// To work in.
    dir: &'a Path,
}

impl Join<'_> {
    /// Have these read one after another.
    fn read_in_order<'p>(
        &self,
        c: &mut Command,
        files: impl Iterator<Item = &'p Path>,
    ) -> Result<()> {
        let mut all = String::new();
        for file in files {
            let file = file.to_str().filter(|f| !f.contains(['\n', '\r']));
            let file = file.ok_or_else(|| anyhow!("its name can't be written down"))?;
            // Nothing in quotes means anything but the quote that ends them.
            all.push_str(&format!("file '{}'\n", file.replace('\'', "'\\''")));
        }
        let list = self.dir.join("order.txt");
        std::fs::write(&list, all)?;
        // They're wherever a person keeps them, so not only beside the list.
        c.args(ONLY_FILES)
            .args(["-f", "concat", "-safe", "0", "-i"])
            .arg(as_file(&list));
        Ok(())
    }

    /// What it's called goes in it, by way of a file: what a program's started
    /// with can be seen by anyone. `n`: how many files it reads before that.
    fn called(&self, c: &mut Command, n: usize) -> Result<()> {
        let mut words = String::from(";FFMETADATA1\ntitle=");
        for letter in self.name.chars() {
            if matches!(letter, '=' | ';' | '#' | '\\' | '\n') {
                words.push('\\');
            }
            words.push(letter);
        }
        words.push('\n');
        let file = self.dir.join("title.txt");
        std::fs::write(&file, words)?;
        c.args(ONLY_FILES)
            .args(["-f", "ffmetadata", "-i"])
            .arg(as_file(&file))
            .args(["-map_metadata", &n.to_string()]);
        Ok(())
    }

    fn as_they_are(&self, tell: &mut dyn FnMut(f64) -> Result<()>) -> Result<PathBuf> {
        let ending = self.files[0].0.extension().and_then(|e| e.to_str());
        let ending = ending.map(str::to_ascii_lowercase);
        let ending = ["mp4", "mov", "m4v", "webm"]
            .into_iter()
            .find(|known| ending.as_deref() == Some(*known))
            .unwrap_or("mkv");
        let out = self.dir.join(format!("joined.{ending}"));
        let mut c = ffmpeg()?;
        self.read_in_order(&mut c, self.files.iter().map(|(path, _)| *path))?;
        self.called(&mut c, 1)?;
        c.args(["-map", "0:v:0", "-map", "0:a:0?", "-c", "copy"]);
        finish(c, &out, self.secs, Needs::All, tell)
    }

    fn sound_as_it_is(&self, tell: &mut dyn FnMut(f64) -> Result<()>) -> Result<PathBuf> {
        let ending = self.files[0].1.piece().unwrap_or("m4a");
        let mut pieces = Vec::new();
        for (n, (path, _)) in self.files.iter().enumerate() {
            tell(0.0)?;
            // Each on its own first, so that all of them have nothing but that.
            let piece = self.dir.join(format!("piece{n}.{ending}"));
            let mut c = ffmpeg()?;
            c.args(ONLY_FILES).arg("-i").arg(as_file(path));
            c.args(["-map", "0:a:0", "-vn", "-c:a", "copy"]);
            finish(c, &piece, 0.0, Needs::All, tell)?;
            pieces.push(piece);
        }
        let out = self.dir.join(format!("joined.{ending}"));
        let mut c = ffmpeg()?;
        self.read_in_order(&mut c, pieces.iter().map(PathBuf::as_path))?;
        self.called(&mut c, 1)?;
        c.args(["-map", "0:a:0", "-c", "copy"]);
        if ending == "wav" {
            // Over 4 GB, it needs the kind that can say so.
            c.args(["-rf64", "auto"]);
        }
        let done = finish(c, &out, self.secs, Needs::All, tell);
        for piece in &pieces {
            let _ = std::fs::remove_file(piece);
        }
        done
    }

    /// What's done to each file's sound for them all to have the same.
    fn sound_like(&self) -> (u32, &'static str) {
        let facts = || self.files.iter().map(|(_, f)| *f);
        let first = facts().find_map(|f| f.hz);
        let same = facts().filter_map(|f| f.hz).all(|hz| Some(hz) == first);
        let hz = first.filter(|_| same).unwrap_or(48_000);
        let mono = facts().all(|f| f.mono || f.sound.is_none());
        (hz, if mono { MONO } else { "stereo" })
    }

    /// Each one's sound for as long as that file is: quiet before it starts and
    /// after it ends, so that what follows is where it would be with pictures.
    fn sound_again(&self, tell: &mut dyn FnMut(f64) -> Result<()>) -> Result<PathBuf> {
        let (hz, layout) = self.sound_like();
        let mut c = ffmpeg()?;
        let mut graph = String::new();
        let mut all = String::new();
        for (n, (path, facts)) in self.files.iter().enumerate() {
            c.args(ONLY_FILES).arg("-i").arg(as_file(path));
            let long = facts.length.unwrap_or(0.0);
            graph.push_str(&format!(
                "[{n}:a:0]aresample={hz}:async=1:first_pts=0,\
                 aformat=sample_fmts=fltp:channel_layouts={layout},\
                 apad,atrim=0:{long:.6}[a{n}];"
            ));
            all.push_str(&format!("[a{n}]"));
        }
        graph.push_str(&format!("{all}concat=n={}:v=0:a=1[a]", self.files.len()));
        self.called(&mut c, self.files.len())?;
        c.args(["-filter_complex", &graph, "-map", "[a]"]);
        // Nothing's lost if nothing had been.
        if self.files.iter().all(|(_, f)| f.whole_sound()) {
            c.args(["-c:a", "alac"]);
        } else {
            c.args(aac(layout == MONO, hz));
        }
        let out = self.dir.join("joined.m4a");
        finish(c, &out, self.secs, Needs::WhatItCan, tell)
    }

    /// Make their pictures again in one kind: as big as the biggest, with the
    /// others' whole pictures in the middle of that. One at a time, as several
    /// big ones open at once take a lot of memory, and then all of them are
    /// alike.
    fn again(&self, tell: &mut dyn FnMut(f64) -> Result<()>) -> Result<PathBuf> {
        let shapes: Vec<Shape> = self.files.iter().filter_map(|(_, f)| f.shape).collect();
        let biggest = shapes
            .iter()
            .map(|s| s.size)
            .reduce(|a, b| if b.0 * b.1 > a.0 * a.1 { b } else { a });
        let (Some(size), true) = (biggest, shapes.len() == self.files.len()) else {
            return Err(anyhow!("their pictures couldn't be read"));
        };
        let rates = shapes.iter().filter_map(|s| s.rate);
        // HDR stays so if they all are, and the same.
        let light = shapes[0].light;
        let look = Look {
            size,
            rate: rates.reduce(f64::max).unwrap_or(30.0).min(FASTEST),
            light,
            hdr: light != Light::Plain && shapes.iter().all(|s| s.light == light),
            // Theirs are made the same only if they aren't.
            mixed: shapes.iter().any(|s| s.sd != shapes[0].sd),
            tagged: shapes
                .iter()
                .any(|s| s.light != Light::Plain || s.sd != shapes[0].sd),
            sound: self
                .files
                .iter()
                .any(|(_, f)| f.sound.is_some())
                .then(|| self.sound_like()),
        };
        let mut pieces = Vec::new();
        let mut before = 0.0;
        for (n, ((path, facts), shape)) in self.files.iter().zip(&shapes).enumerate() {
            let long = facts.length.unwrap_or(0.0);
            // A whole number of frames, but never more than half of one from
            // where it should be, however many there are.
            let frames_by = |secs: f64| (secs * look.rate).round();
            let frames = (frames_by(before + long) - frames_by(before)).max(1.0);
            let exact = frames / look.rate;
            let piece = self.dir.join(format!("piece{n}.mov"));
            let c = look.piece(path, facts, shape, exact)?;
            // The last of the time is for putting them together.
            let mut so_far = |share: f64| tell((before + share * long) / self.secs * 0.97);
            finish(c, &piece, exact, Needs::WhatItCan, &mut so_far)?;
            pieces.push(piece);
            before += long;
        }
        let mut c = ffmpeg()?;
        self.read_in_order(&mut c, pieces.iter().map(PathBuf::as_path))?;
        self.called(&mut c, 1)?;
        c.args(["-map", "0:v:0", "-map", "0:a:0?", "-c:v", "copy"]);
        if let Some((hz, layout)) = look.sound {
            c.args(aac(layout == MONO, hz));
        }
        if look.hdr {
            c.args(["-tag:v", "hvc1"]);
        }
        let mut so_far = |share: f64| tell(0.97 + share * 0.03);
        let out = self.dir.join("joined.mp4");
        let done = finish(c, &out, self.secs, Needs::All, &mut so_far);
        for piece in &pieces {
            let _ = std::fs::remove_file(piece);
        }
        done
    }
}

/// How pictures are made for them all to be the same.
struct Look {
    size: (u32, u32),
    rate: f64,
    light: Light,
    hdr: bool,
    mixed: bool,
    /// Their sound's rate, and mono or stereo, if any have some.
    sound: Option<(u32, &'static str)>,
    /// What its colours are is said, on all of them or none.
    tagged: bool,
}

impl Look {
    /// Make one of them so, `exact` seconds long. Its sound is left as it is
    /// but for that, as it's all encoded at once when they're put together.
    fn piece(&self, path: &Path, facts: &Facts, shape: &Shape, exact: f64) -> Result<Command> {
        let ((w, h), rate, hdr) = (self.size, self.rate, self.hdr);
        let mixed = self.mixed && !hdr;
        let dots = if hdr { "yuv420p10le" } else { "yuv420p" };
        let plain = match shape.light {
            Light::Plain => "",
            _ if hdr => "",
            _ => {
                "colorspace=all=bt709:ispace=bt2020ncl:iprimaries=bt2020:itrc=bt2020-10:irange=tv:format=yuv420p,"
            }
        };
        let lines = if shape.lines {
            "bwdif=mode=send_frame,"
        } else {
            ""
        };
        let colours = match (mixed, shape.sd) {
            (false, _) => "",
            (true, true) => ":in_color_matrix=bt601:out_color_matrix=bt709",
            (true, false) => ":in_color_matrix=bt709:out_color_matrix=bt709",
        };
        // So that what plays it knows what its colours are. It's said of the
        // pictures, as newer ffmpegs take no notice of it said of the file.
        let [primaries, curve, matrix] = match (hdr, self.light) {
            (true, Light::Pq) => ["bt2020", "smpte2084", "bt2020nc"],
            (true, _) => ["bt2020", "arib-std-b67", "bt2020nc"],
            _ => ["bt709"; 3],
        };
        let tags = match self.tagged {
            true => format!(
                ",setparams=color_primaries={primaries}:color_trc={curve}:colorspace={matrix}"
            ),
            false => String::new(),
        };
        // Pictures that start after the sound does start with the first of
        // them, and the last stays if they end before it.
        let mut graph = format!(
            "[0:v:0]{lines}{plain}scale={w}:{h}:force_original_aspect_ratio=decrease:force_divisible_by=2{colours},\
             pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,setsar=1,fps={rate:.6}:start_time=0,\
             tpad=stop_mode=clone:stop=-1,trim=0:{exact:.6},format={dots}{tags}[v]"
        );
        if let Some((hz, layout)) = self.sound {
            let from = match facts.sound {
                Some(_) => format!("[0:a:0]aresample={hz}:async=1:first_pts=0"),
                None => format!("anullsrc=r={hz}:cl={layout}"),
            };
            graph.push_str(&format!(
                ";{from},aformat=sample_fmts=s16:sample_rates={hz}:channel_layouts={layout},\
                 apad,atrim=0:{exact:.6}[a]"
            ));
        }
        let mut c = ffmpeg()?;
        c.args(ONLY_FILES).arg("-i").arg(as_file(path));
        c.args(["-filter_complex", &graph, "-map", "[v]"]);
        if self.sound.is_some() {
            c.args(["-map", "[a]", "-c:a", "pcm_s16le"]);
        }
        c.args(["-map_metadata", "-1"]);
        c.args(match (cfg!(target_os = "macos"), hdr) {
            // The Mac's own chip, which is several times quicker.
            (true, false) => &["-c:v", "h264_videotoolbox", "-allow_sw", "1", "-q:v", "65"][..],
            (true, true) => &[
                "-c:v",
                "hevc_videotoolbox",
                "-allow_sw",
                "1",
                "-q:v",
                "65",
                "-profile:v",
                "main10",
                "-tag:v",
                "hvc1",
            ],
            (false, false) => &["-c:v", "libx264", "-preset", "veryfast", "-crf", "18"],
            (false, true) => &[
                "-c:v", "libx265", "-preset", "veryfast", "-crf", "20", "-tag:v", "hvc1",
            ],
        });
        Ok(c)
    }
}

/// How much of what it's given ffmpeg has to be able to read.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Needs {
    /// All of it. It goes on without a file it can't open, and says that it
    /// went well.
    All,
    /// Some old films have a damaged picture here and there.
    WhatItCan,
}

/// What it says when it's gone on without some of it.
const LEFT_OUT: [&str; 4] = [
    "Impossible to open",
    "Error during demuxing",
    "partial file",
    "Input/output error",
];

/// What it says when what it's reading has gone, such as a drive that's been
/// taken out. It ends as if all's well, with what it had by then.
const GONE: [&str; 2] = ["Input/output error", "Device not configured"];

/// Whether that's why it stopped.
pub fn went_away(said: &str) -> bool {
    GONE.iter().any(|words| said.contains(words))
}

pub const WENT: &str = "that file couldn't be read to its end. If it's on another drive, check that it's still connected";

/// How long ffmpeg can be with nothing more done before it's given up on. It
/// says nothing while it finishes the last pictures, which for big HDR ones
/// takes as long as making 25 more: 5 seconds on four quick cores, but minutes
/// on an old computer. Ending good work loses more than being slow to end bad.
const STUCK: Duration = Duration::from_secs(300);

/// How far ffmpeg has got, by what it says.
struct Far {
    /// The time it's at, in millionths of a second, and how much is written.
    at: [f64; 2],
    /// How long it's been there, as far as Transclip was there to see.
    still: Duration,
    seen: Instant,
}

impl Far {
    fn new() -> Far {
        Far {
            at: [0.0; 2],
            still: Duration::ZERO,
            seen: Instant::now(),
        }
    }

    fn hears(&mut self, line: &str) {
        for (at, name) in self.at.iter_mut().zip(["out_time_us=", "total_size="]) {
            let now = line.strip_prefix(name).and_then(|n| n.trim().parse().ok());
            if let Some(now) = now.filter(|now| *now > *at) {
                *at = now;
                self.still = Duration::ZERO;
                self.seen = Instant::now();
            }
        }
    }

    /// Asked at least twice a second. If it's been longer, Transclip was held
    /// up too (it was paused, or the computer was asleep), which isn't counted.
    fn is_stuck(&mut self, after: Duration) -> bool {
        self.still += self.seen.elapsed().min(Duration::from_secs(1));
        self.seen = Instant::now();
        self.still > after
    }

    fn share(&self, secs: f64) -> f64 {
        match secs > 0.0 {
            true => (self.at[0] / 1e6 / secs).clamp(0.0, 1.0),
            false => 0.0,
        }
    }
}

/// Have ffmpeg write `out`, which is `secs` long. It's ended if it's stopped.
fn finish(
    c: Command,
    out: &Path,
    secs: f64,
    needs: Needs,
    tell: &mut dyn FnMut(f64) -> Result<()>,
) -> Result<PathBuf> {
    finish_unless(STUCK, c, out, secs, needs, tell)
}

/// The same, given up on if it gets nowhere for as long as `stuck`.
fn finish_unless(
    stuck: Duration,
    mut c: Command,
    out: &Path,
    secs: f64,
    needs: Needs,
    tell: &mut dyn FnMut(f64) -> Result<()>,
) -> Result<PathBuf> {
    let mut program = c
        .args(["-progress", "pipe:1", "-nostats"])
        .arg(as_file(out))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    // Read as it comes, or it could be held up by having too much to say.
    let err = program.stderr.take();
    let said = std::thread::spawn(move || {
        let mut said = Vec::new();
        if let Some(err) = err {
            let _ = err.take(64 * 1024).read_to_end(&mut said);
        }
        said
    });
    // Read as it comes too, so that it's known if nothing does.
    let (to, lines) = std::sync::mpsc::channel();
    if let Some(out) = program.stdout.take() {
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines() {
                if to.send(line).is_err() {
                    break;
                }
            }
        });
    }
    let mut stopped = None;
    let mut far = Far::new();
    loop {
        let line = match lines.recv_timeout(Duration::from_millis(500)) {
            Ok(Ok(line)) => Some(line),
            Err(RecvTimeoutError::Timeout) => None,
            // It's done.
            Ok(Err(_)) | Err(RecvTimeoutError::Disconnected) => break,
        };
        if let Some(line) = &line {
            far.hears(line);
        }
        let told = match line.as_deref().map(|l| l.strip_prefix("out_time_us=")) {
            Some(Some(time)) if secs > 0.0 => match time.trim().parse::<f64>() {
                Ok(time) => tell((time / 1e6 / secs).clamp(0.0, 1.0)),
                Err(_) => Ok(()),
            },
            // It says how it's getting on twice a second.
            _ => match far.is_stuck(stuck) {
                true => Err(anyhow!("ffmpeg stopped getting anywhere with it")),
                false if secs > 0.0 && line.is_some() => Ok(()),
                false => tell(far.share(secs)),
            },
        };
        if let Err(e) = told {
            stopped = Some(e);
            let _ = program.kill();
            break;
        }
    }
    let status = program.wait()?;
    let said = said.join().unwrap_or_default();
    if let Some(e) = stopped {
        let _ = std::fs::remove_file(out);
        return Err(e);
    }
    crate::cleanup::after_helper(status, false);
    let said = String::from_utf8_lossy(&said);
    let left_out = needs == Needs::All && LEFT_OUT.iter().any(|words| said.contains(words));
    if !status.success() || left_out || went_away(&said) {
        let _ = std::fs::remove_file(out);
        if went_away(&said) {
            return Err(anyhow!("{WENT}"));
        }
        let why = text::strip_controls(said.trim());
        return Err(anyhow!("ffmpeg couldn't do it: {why}"));
    }
    Ok(out.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(json: &str) -> Facts {
        facts(serde_json::from_str(json).unwrap())
    }

    #[test]
    fn a_file_is_known_by_its_ending() {
        for (name, video) in [
            ("a.mp4", Some(true)),
            ("A.MOV", Some(true)),
            ("clip.final.mts", Some(true)),
            ("memo.m4a", Some(false)),
            ("song.OPUS", Some(false)),
            ("notes.txt", None),
            ("mp4", None),
            (".mp4", None),
        ] {
            assert_eq!(is_video(Path::new(name)), video, "{name}");
        }
    }

    #[test]
    fn what_ffmpeg_says_is_put_in_words() {
        let phone = read(
            r#"{"streams":[
              {"codec_type":"video","codec_name":"hevc","width":2160,"height":3840,
               "avg_frame_rate":"30000/1001"},
              {"codec_type":"audio","codec_name":"aac","channels":2,"sample_rate":"48000"}],
             "format":{"duration":"842.31","tags":{"creation_time":"2026-08-12T13:20:01Z"}}}"#,
        );
        assert_eq!(
            phone.picture.as_deref(),
            Some("4K HEVC, 30 frames a second")
        );
        assert_eq!(phone.sound.as_deref(), Some("AAC stereo, 48 kHz"));
        assert_eq!(phone.filmed.as_deref(), Some("2026-08-12"));
        assert_eq!(phone.length, Some(842.31));
        assert_eq!(phone.ending(), Some("m4a"));
        // A cover isn't a video, and no clock is no date.
        let song = read(
            r#"{"streams":[
              {"codec_type":"audio","codec_name":"mp3","channels":1,"sample_rate":"44100"},
              {"codec_type":"video","codec_name":"mjpeg","disposition":{"attached_pic":1}}],
             "format":{"tags":{"creation_time":"1970-01-01T00:00:00Z"}}}"#,
        );
        assert_eq!((song.picture, song.filmed), (None, None));
        assert_eq!(song.sound.as_deref(), Some("MP3 mono, 44.1 kHz"));
        // Nothing at all is no trouble.
        assert_eq!(read("{}"), Facts::default());
        let odd = read(r#"{"streams":[{"codec_type":"audio","codec_name":"pcm_s16le"}]}"#);
        assert_eq!((odd.ending(), odd.sound.as_deref()), (None, Some("WAV")));
    }

    /// A name that looks like an address or an option is still only a file.
    #[test]
    fn a_name_is_never_anything_but_a_file() {
        for name in ["-i", "http://site/a.mp4", "concat:a|b"] {
            let given = as_file(Path::new(name));
            assert_eq!(given.to_str(), Some(format!("file:{name}").as_str()));
        }
    }

    /// With the real ffmpeg, where there is one.
    #[test]
    fn sound_comes_out_of_a_real_video_as_it_was() {
        if !crate::program::on_path("ffmpeg") || !crate::program::on_path("ffprobe") {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let video = dir.path().join("it's - a: video.mkv");
        let made = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-f", "lavfi", "-i", "color=s=64x64:d=1:r=10"])
            .args([
                "-f", "lavfi", "-i", "sine=d=1", "-c:v", "mpeg4", "-c:a", "aac",
            ])
            .arg(&video)
            .status();
        if !made.is_ok_and(|s| s.success()) {
            return;
        }
        let facts = probe(&video).unwrap();
        assert_eq!(
            facts.picture.as_deref(),
            Some("64p MPEG-4, 10 frames a second")
        );
        let (out, as_it_was) = take_sound(&video, &facts, dir.path()).unwrap();
        assert!(as_it_was && out.ends_with("sound.m4a"));
        let taken = probe(&out).unwrap();
        assert_eq!((taken.sound, taken.picture), (facts.sound, None));
        std::fs::write(&video, "not a video").unwrap();
        assert!(probe(&video).is_err());
    }

    /// A small film with the real ffmpeg, or none if it isn't here.
    fn film(path: &Path, size: &str, rate: u32, sound: Option<(u32, u32)>, secs: u32) -> bool {
        let mut c = std::process::Command::new("ffmpeg");
        c.args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg(format!("testsrc=s={size}:d={secs}:r={rate}"));
        if let Some((hz, channels)) = sound {
            c.args(["-f", "lavfi", "-i"])
                .arg(format!("sine=d={secs}:sample_rate={hz}"))
                .args(["-c:a", "aac", "-ac", &channels.to_string()]);
        }
        c.args([
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(path);
        c.status().is_ok_and(|s| s.success())
    }

    fn joined(files: &[&Path], kind: Kind, dir: &Path) -> (Facts, bool, PathBuf) {
        let facts: Vec<Facts> = files.iter().map(|f| probe(f).unwrap()).collect();
        let pieces: Vec<Piece> = files.iter().copied().zip(&facts).collect();
        let mut furthest = 0.0_f64;
        let mut tell = |share: f64| {
            furthest = furthest.max(share);
            Ok(())
        };
        let (out, as_they_were) = join(&pieces, kind, "It's = one", dir, &mut tell).unwrap();
        assert!(furthest <= 1.0);
        (probe(&out).unwrap(), as_they_were, out)
    }

    fn about(facts: &Facts, secs: f64) {
        let length = facts.length.unwrap();
        assert!((length - secs).abs() < 0.6, "{length} for {secs}");
    }

    #[test]
    fn files_that_are_alike_are_joined_as_they_are_and_others_made_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        // What's in a name is only a name.
        let (one, two) = (path("it's 'one' - a.mp4"), path("two; $(b) %d.mp4"));
        let (small, silent) = (path("small.mp4"), path("silent.mp4"));
        if !crate::program::on_path("ffprobe")
            || !film(&one, "160x120", 30, Some((48_000, 2)), 2)
            || !film(&two, "160x120", 30, Some((48_000, 2)), 3)
            || !film(&small, "64x96", 25, Some((44_100, 1)), 2)
            || !film(&silent, "160x120", 30, None, 1)
        {
            return;
        }
        let work = |name: &str| {
            let work = path(name);
            std::fs::create_dir(&work).unwrap();
            work
        };
        let (made, as_is, out) = joined(&[&one, &two, &one], Kind::Video, &work("a"));
        assert!(as_is && out.ends_with("joined.mp4"));
        about(&made, 7.0);
        assert_eq!(made.shape.unwrap().size, (160, 120));
        assert_eq!(made.sound.as_deref(), Some("AAC stereo, 48 kHz"));
        // One that's smaller goes in the middle of the biggest, and one with no
        // sound is quiet for as long as it lasts.
        let (made, as_is, _) = joined(&[&small, &one, &silent, &two], Kind::Video, &work("b"));
        assert!(!as_is);
        about(&made, 8.0);
        assert_eq!(made.shape.unwrap().size, (160, 120));
        assert_eq!(made.shape.unwrap().rate, Some(30.0));
        assert!(made.sound.is_some());
        // None with any sound is no trouble either.
        let (made, as_is, _) = joined(&[&silent, &silent], Kind::Video, &work("c"));
        assert!(as_is && made.sound.is_none());
        about(&made, 2.0);
        // Only the sound.
        let (made, as_is, out) = joined(&[&one, &two], Kind::Audio, &work("d"));
        assert!(as_is && out.ends_with("joined.m4a") && made.picture.is_none());
        about(&made, 5.0);
        let (made, as_is, _) = joined(&[&one, &small], Kind::Audio, &work("e"));
        assert!(!as_is && made.picture.is_none());
        about(&made, 4.0);
        // Theirs are as they were.
        about(&probe(&one).unwrap(), 2.0);
    }

    /// Run the real ffmpeg, or say that it isn't here. If it is, it has to work.
    fn ffmpeg_does(args: &str, dir: &Path) -> bool {
        if !crate::program::on_path("ffprobe") || !crate::program::on_path("ffmpeg") {
            return false;
        }
        let done = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-y"])
            .args(args.split_whitespace())
            .current_dir(dir)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&done.stderr);
        assert!(done.status.success(), "{args}: {said}");
        true
    }

    /// When it's white, and when it can be heard: a start for each.
    fn seen_and_heard(file: &Path) -> (Vec<f64>, Vec<f64>) {
        let out = std::process::Command::new("ffmpeg")
            .args(["-hide_banner", "-nostats", "-i"])
            .arg(file)
            .args(["-vf", "blackdetect=d=0.03:pix_th=0.3:pic_th=0.9"])
            .args([
                "-af",
                "aresample=async=1:first_pts=0,silencedetect=n=-30dB:d=0.1",
            ])
            .args(["-f", "null", "-"])
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        let after = |name: &str| {
            let times = said.match_indices(name).filter_map(|(at, _)| {
                let rest = said[at + name.len()..].trim_start();
                rest.split_whitespace().next()?.parse::<f64>().ok()
            });
            times.collect::<Vec<f64>>()
        };
        (after("black_end:"), after("silence_end:"))
    }

    /// White and a beep together at 2 seconds, in 5.
    const FLASH: &str = "-f lavfi -i color=black:s=320x240:r=30:d=5,drawbox=c=white:t=fill:enable='between(t\\,2\\,2.3)' \
        -f lavfi -i sine=f=900:d=5:r=48000,volume=0:enable='not(between(t\\,2\\,2.3))' \
        -c:v libx264 -g 30 -pix_fmt yuv420p -c:a aac";

    fn near(all: &[f64], want: &[f64]) {
        let mut found = all.iter();
        for w in want {
            assert!(found.any(|t| (t - w).abs() < 0.08), "{want:?} in {all:?}");
        }
    }

    /// What was trimmed off is still in the file, hidden. It stays hidden.
    #[test]
    fn what_was_trimmed_off_does_not_come_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        if !ffmpeg_does(&format!("{FLASH} whole.mp4"), dir.path())
            || !ffmpeg_does("-ss 1.7 -i whole.mp4 -c copy trimmed.mp4", dir.path())
        {
            return;
        }
        let trimmed = path("trimmed.mp4");
        let facts = probe(&trimmed).unwrap();
        assert!(facts.hidden && !probe(&path("whole.mp4")).unwrap().hidden);
        for kind in [Kind::Video, Kind::Audio] {
            // However little of it there is, which its length wouldn't show.
            assert!(!alike(&[&facts, &facts], kind));
            let work = path(kind.word());
            std::fs::create_dir(&work).unwrap();
            let (made, as_is, out) = joined(&[&trimmed, &trimmed], kind, &work);
            assert!(!as_is);
            about(&made, facts.length.unwrap() * 2.0);
            if kind == Kind::Video {
                let (seen, heard) = seen_and_heard(&out);
                let second = facts.length.unwrap() + 0.3;
                near(&seen, &[0.3, second]);
                near(&heard, &[0.3, second]);
            }
        }
    }

    /// With the sound late, early or over before the pictures are, both are
    /// still where they were.
    #[test]
    fn sound_and_pictures_stay_together_wherever_each_starts() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        let late = "-i whole.mp4 -itsoffset 1.5 -i whole.mp4";
        if !ffmpeg_does(&format!("{FLASH} whole.mp4"), dir.path())
            || !ffmpeg_does(
                &format!("{late} -map 1:v -map 0:a -c copy pictures.mkv"),
                dir.path(),
            )
            || !ffmpeg_does(
                &format!("{late} -map 0:v -map 1:a -c copy sound.mkv"),
                dir.path(),
            )
            || !ffmpeg_does(
                "-i whole.mp4 -filter_complex [0:a]atrim=0:3[a] -map 0:v -map [a] -c:v copy -c:a aac short.mp4",
                dir.path(),
            )
        {
            return;
        }
        let films = ["pictures.mkv", "sound.mkv", "short.mp4", "whole.mp4"].map(path);
        let lengths: Vec<f64> = films
            .iter()
            .map(|f| probe(f).unwrap().length.unwrap())
            .collect();
        let work = path("work");
        std::fs::create_dir(&work).unwrap();
        let all: Vec<&Path> = films.iter().map(PathBuf::as_path).collect();
        let (made, _, out) = joined(&all, Kind::Video, &work);
        about(&made, lengths.iter().sum());
        let (seen, heard) = seen_and_heard(&out);
        let starts = [0, 1, 2, 3].map(|n| lengths[..n].iter().sum::<f64>());
        near(
            &seen,
            &[
                starts[0] + 3.5,
                starts[1] + 2.0,
                starts[2] + 2.0,
                starts[3] + 2.0,
            ],
        );
        near(
            &heard,
            &[
                starts[0] + 2.0,
                starts[1] + 3.5,
                starts[2] + 2.0,
                starts[3] + 2.0,
            ],
        );
        // Without the pictures, each is still as long as its film, so that
        // what's said is at the same times.
        let work = path("sound");
        std::fs::create_dir(&work).unwrap();
        let (made, as_is, out) = joined(&[&films[2], &films[3]], Kind::Audio, &work);
        assert!(!as_is);
        about(&made, lengths[2] + lengths[3]);
        near(&seen_and_heard(&out).1, &[2.0, lengths[2] + 2.0]);
    }

    /// Raw sound says how long it is by its size alone, from how it starts.
    #[test]
    fn a_length_that_is_only_a_guess_is_measured() {
        let dir = tempfile::tempdir().unwrap();
        let loud_then_quiet = "-f lavfi -i anoisesrc=d=20:r=44100 -f lavfi -i anullsrc=r=44100:cl=mono \
            -filter_complex [1]atrim=0:280[q];[0][q]concat=n=2:v=0:a=1 -c:a aac -b:a 160k talk.aac";
        if !ffmpeg_does(loud_then_quiet, dir.path()) {
            return;
        }
        let talk = dir.path().join("talk.aac");
        let guess = ask(&talk, &["-show_format"]).unwrap().unwrap();
        let guess: f64 = guess.format.unwrap().duration.unwrap().parse().unwrap();
        assert!(
            guess < 200.0,
            "it's no test if ffprobe has it right: {guess}"
        );
        let length = probe(&talk).unwrap().length.unwrap();
        assert!((length - 300.0).abs() < 1.0, "{length}");
    }

    /// One that's only partly there is as long as what there is of it.
    #[test]
    fn a_file_that_is_cut_short_says_so() {
        let dir = tempfile::tempdir().unwrap();
        if !ffmpeg_does(
            &format!("{FLASH} -movflags +faststart whole.mp4"),
            dir.path(),
        ) || !ffmpeg_does(
            "-stream_loop 3 -i whole.mp4 -c copy -movflags +faststart long.mp4",
            dir.path(),
        ) {
            return;
        }
        let whole = std::fs::read(dir.path().join("long.mp4")).unwrap();
        let short = dir.path().join("short.mp4");
        std::fs::write(&short, &whole[..whole.len() * 45 / 100]).unwrap();
        let facts = probe(&short).unwrap();
        assert!((facts.cut_short.unwrap() - 20.0).abs() < 0.5, "{facts:?}");
        assert!(facts.length.unwrap() < 14.0, "{facts:?}");
        assert!(!alike(&[&facts, &facts], Kind::Video));
        let long = probe(&dir.path().join("long.mp4")).unwrap();
        assert!(long.cut_short.is_none() && alike(&[&long, &long], Kind::Video));
    }

    /// Joined without one that's gone, it would look as if it was all there.
    #[test]
    fn nothing_is_joined_without_all_of_them() {
        let dir = tempfile::tempdir().unwrap();
        let films = ["a.mp4", "b.mp4", "c.mp4"].map(|n| dir.path().join(n));
        for film_ in &films {
            if !crate::program::on_path("ffprobe")
                || !film(film_, "160x120", 30, Some((48_000, 2)), 1)
            {
                return;
            }
        }
        let facts = films.each_ref().map(|f| probe(f).unwrap());
        let gone = dir.path().join("elsewhere.mp4");
        for missing in &films {
            std::fs::rename(missing, &gone).unwrap();
            for kind in [Kind::Video, Kind::Audio] {
                let work = tempfile::tempdir().unwrap();
                let pieces: Vec<Piece> = films.iter().map(PathBuf::as_path).zip(&facts).collect();
                let done = join(&pieces, kind, "All", work.path(), &mut |_| Ok(()));
                assert!(done.is_err(), "{missing:?} {kind:?}");
                let left = std::fs::read_dir(work.path()).unwrap().flatten();
                let left: Vec<_> = left.map(|f| f.file_name()).collect();
                assert!(
                    !left
                        .iter()
                        .any(|f| f.to_string_lossy().starts_with("joined"))
                );
            }
            std::fs::rename(&gone, missing).unwrap();
        }
    }

    /// It says something twice a second even when it's getting nowhere.
    #[test]
    fn one_that_gets_nowhere_is_given_up_on() {
        let mut far = Far::new();
        let soon = Duration::from_millis(30);
        for line in ["total_size=48", "out_time_us=N/A", "progress=continue"] {
            far.hears(line);
        }
        std::thread::sleep(soon * 2);
        far.hears("total_size=48");
        assert!(far.is_stuck(soon) && !far.is_stuck(STUCK));
        far.hears("out_time_us=2500000");
        assert!(!far.is_stuck(soon));
        assert_eq!(
            (far.share(10.0), far.share(2.0), far.share(0.0)),
            (0.25, 1.0, 0.0)
        );
    }

    /// As an iPhone's are. They stay HDR if they all are, and are made ordinary
    /// if they aren't, and it says which.
    #[test]
    fn hdr_stays_so_if_all_of_them_are() {
        let dir = tempfile::tempdir().unwrap();
        let hdr = "format=yuv420p10le,setparams=color_primaries=bt2020:color_trc=arib-std-b67:colorspace=bt2020nc";
        let encoder = match cfg!(target_os = "macos") {
            true => "hevc_videotoolbox -profile:v main10",
            false => "libx265 -preset ultrafast -x265-params log-level=none",
        };
        let clip = |size: &str| {
            format!("-f lavfi -i testsrc2=s={size}:r=30:d=1,{hdr} -c:v {encoder} -tag:v hvc1")
        };
        if !ffmpeg_does(&format!("{} wide.mov", clip("320x240")), dir.path())
            || !ffmpeg_does(&format!("{} tall.mov", clip("240x320")), dir.path())
            || !ffmpeg_does(
                "-f lavfi -i testsrc2=s=320x240:r=30:d=1 -pix_fmt yuv420p plain.mp4",
                dir.path(),
            )
        {
            return;
        }
        let [wide, tall, plain] = ["wide.mov", "tall.mov", "plain.mp4"].map(|n| dir.path().join(n));
        assert_eq!(probe(&wide).unwrap().shape.unwrap().light, Light::Hlg);
        for (name, films, light, codec) in [
            ("both", [&wide, &tall], Light::Hlg, "HEVC"),
            ("mixed", [&wide, &plain], Light::Plain, "H.264"),
        ] {
            let work = dir.path().join(name);
            std::fs::create_dir(&work).unwrap();
            let films = films.map(PathBuf::as_path);
            let (made, as_is, _) = joined(&films, Kind::Video, &work);
            assert!(!as_is);
            about(&made, 2.0);
            assert_eq!(made.shape.unwrap().light, light, "{name}");
            assert!(made.picture.unwrap().contains(codec), "{name}");
        }
    }

    #[test]
    fn sound_is_never_given_as_much_as_can_go_on_for_ever() {
        for hz in [
            8_000, 16_000, 22_050, 24_000, 32_000, 44_100, 48_000, 96_000,
        ] {
            for (mono, channels) in [(true, 1.0), (false, 2.0)] {
                let how = aac(mono, hz);
                let rate: f64 = how[3].trim_end_matches('k').parse().unwrap();
                let hz = if how.contains(&"-ar") { 48_000 } else { hz };
                assert!(
                    rate * 1000.0 / f64::from(hz) / channels < 3.0,
                    "{hz} {mono}"
                );
            }
        }
    }

    /// A short beep in a quiet recording: ffmpeg 9.1 never finished these when
    /// they were given a set rate, whatever theirs was.
    #[test]
    fn a_simple_sound_is_always_finished() {
        if !crate::program::on_path("ffmpeg") {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        for hz in [8_000, 16_000, 22_050, 24_000, 32_000, 44_100, 48_000] {
            for (mono, layout) in [(true, "c0=c0"), (false, "c0=c0|c1=0.001*c0")] {
                let kind = if mono { MONO } else { "stereo" };
                let beep = format!(
                    "sine=f=900:d=3,volume=0:enable='not(between(t,1,1.2))',pan={kind}|{layout},aresample={hz}"
                );
                let mut c = ffmpeg().unwrap();
                c.args(["-f", "lavfi", "-i", &beep]).args(aac(mono, hz));
                let out = dir.path().join("beep.m4a");
                let limit = Duration::from_secs(20);
                let done = finish_unless(limit, c, &out, 3.0, Needs::All, &mut |_| Ok(()));
                assert!(done.is_ok(), "{hz} {kind}: {done:?}");
            }
        }
    }

    /// Runs `script` as if it was ffmpeg, given up on after `stuck`.
    #[cfg(unix)]
    fn runs(script: &str, stuck: Duration) -> (Result<PathBuf>, Duration) {
        let dir = tempfile::tempdir().unwrap();
        let mut c = Command::new("sh");
        c.args(["-c", script]);
        let began = Instant::now();
        let out = dir.path().join("out.mp4");
        let done = finish_unless(stuck, c, &out, 10.0, Needs::All, &mut |_| Ok(()));
        (done, began.elapsed())
    }

    /// It says where it is twice a second though it's getting nowhere, and
    /// takes no notice of being asked to stop, as ffmpeg 9.1 did.
    #[cfg(unix)]
    #[test]
    fn one_that_stalls_is_ended_whatever_it_says() {
        let second = Duration::from_secs(1);
        for stalled in [
            "trap '' TERM; while :; do echo out_time_us=N/A; echo total_size=48; sleep 0.1; done",
            "echo out_time_us=5000000; exec sleep 30",
            "exec sleep 30",
        ] {
            let (done, took) = runs(stalled, second);
            let why = done.unwrap_err().to_string();
            assert!(why.contains("stopped getting anywhere"), "{why}");
            assert!(took >= second && took < second * 10, "{took:?}");
        }
    }

    /// However slow it is all told, and whichever of the two moves.
    #[cfg(unix)]
    #[test]
    fn slow_work_is_never_ended() {
        let limit = Duration::from_millis(1500);
        for moves in ["out_time_us", "total_size"] {
            let slow = format!(
                "for n in 1 2 3 4 5 6 7 8; do sleep 0.5; echo {moves}=$n; echo progress=continue; done"
            );
            let (done, took) = runs(&slow, limit);
            assert!(done.is_ok(), "{moves}: {done:?}");
            assert!(took > limit * 2);
        }
    }

    /// Time when Transclip itself was held up, as when it's paused or the
    /// computer's asleep, isn't time that ffmpeg got nowhere in.
    #[test]
    fn a_pause_is_not_a_stall() {
        let mut far = Far::new();
        far.hears("out_time_us=1");
        far.seen -= Duration::from_secs(3600);
        assert!(!far.is_stuck(STUCK));
        assert!(!far.is_stuck(STUCK));
    }

    /// However many there are, each is where it should be.
    #[test]
    fn many_made_again_do_not_drift() {
        let dir = tempfile::tempdir().unwrap();
        // Not a whole number of frames long, at either rate.
        let clip =
            "-f lavfi -i testsrc=s=64x48:r=30:d=0.75 -f lavfi -i sine=d=0.77:r=44100 -c:a aac";
        if !ffmpeg_does(&format!("{clip} a.mp4"), dir.path())
            || !ffmpeg_does(&format!("{clip} -s 48x64 -r 24 b.mp4"), dir.path())
        {
            return;
        }
        let [a, b] = ["a.mp4", "b.mp4"].map(|n| dir.path().join(n));
        let all: Vec<&Path> = (0..16)
            .map(|n| if n % 2 == 0 { &*a } else { &*b })
            .collect();
        let long: f64 = all.iter().map(|f| probe(f).unwrap().length.unwrap()).sum();
        let work = dir.path().join("work");
        std::fs::create_dir(&work).unwrap();
        let (made, as_is, _) = joined(&all, Kind::Video, &work);
        assert!(!as_is);
        let length = made.length.unwrap();
        assert!((length - long).abs() < 0.1, "{length} for {long}");
    }

    /// Nothing's lost by joining what had lost nothing.
    #[test]
    fn sound_that_was_whole_stays_whole() {
        let dir = tempfile::tempdir().unwrap();
        let make = |name: &str, hz: u32| {
            let path = dir.path().join(name);
            let made = std::process::Command::new("ffmpeg")
                .args(["-v", "error", "-f", "lavfi", "-i"])
                .arg(format!("sine=d=1:sample_rate={hz}"))
                .arg(&path)
                .status();
            made.is_ok_and(|s| s.success()).then_some(path)
        };
        let (Some(a), Some(b), Some(c)) = (
            make("a.wav", 48_000),
            make("b.wav", 48_000),
            make("c.flac", 44_100),
        ) else {
            return;
        };
        let work = |name: &str| {
            let work = dir.path().join(name);
            std::fs::create_dir(&work).unwrap();
            work
        };
        let (made, as_is, out) = joined(&[&a, &b], Kind::Audio, &work("1"));
        assert!(as_is && out.ends_with("joined.wav"));
        about(&made, 2.0);
        let (made, as_is, _) = joined(&[&a, &c], Kind::Audio, &work("2"));
        assert!(!as_is);
        assert_eq!(made.sound.as_deref(), Some("ALAC mono, 48 kHz"));
        about(&made, 2.0);
    }

    #[test]
    fn joining_stops_when_it_is_told_to() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a.mp4"), dir.path().join("b.mp4"));
        if !crate::program::on_path("ffprobe")
            || !film(&a, "640x480", 30, None, 20)
            || !film(&b, "320x240", 25, None, 20)
        {
            return;
        }
        let facts = [probe(&a).unwrap(), probe(&b).unwrap()];
        let pieces = [(a.as_path(), &facts[0]), (b.as_path(), &facts[1])];
        let work = dir.path().join("work");
        std::fs::create_dir(&work).unwrap();
        let mut tell = |_: f64| Err(anyhow!("stopped"));
        let e = join(&pieces, Kind::Video, "Both", &work, &mut tell).unwrap_err();
        assert_eq!(e.to_string(), "stopped");
        let left = std::fs::read_dir(&work).unwrap().flatten();
        assert!(
            !left
                .into_iter()
                .any(|f| f.path().extension().is_some_and(|e| e == "mp4"))
        );
    }

    /// Turned on its side, not square, or bright: as it's shown.
    #[test]
    fn the_shape_of_its_pictures_is_as_they_are_shown() {
        let shape = |more: &str| {
            let json = format!(
                r#"{{"streams":[{{"codec_type":"video","codec_name":"hevc","width":1920,
                "height":1080,"avg_frame_rate":"60000/1001"{more}}}]}}"#
            );
            read(&json).shape.unwrap()
        };
        assert_eq!(shape("").size, (1920, 1080));
        assert_eq!(shape("").rate.map(f64::round), Some(60.0));
        let upright = r#","side_data_list":[{"side_data_type":"Display Matrix","rotation":-90}]"#;
        assert_eq!(shape(upright).size, (1080, 1920));
        assert_eq!(shape(r#","tags":{"rotate":"270"}"#).size, (1080, 1920));
        assert_eq!(shape(r#","sample_aspect_ratio":"4:3""#).size, (2560, 1080));
        assert_eq!(
            shape(r#","color_transfer":"arib-std-b67""#).light,
            Light::Hlg
        );
        // One on its side isn't like one that isn't.
        let two = |more: &str| {
            read(&format!(
                r#"{{"streams":[{{"index":0,"codec_type":"video","width":1920,"height":1080{more}}}]}}"#
            ))
        };
        assert!(alike(&[&two(""), &two("")], Kind::Video));
        assert!(!alike(&[&two(""), &two(upright)], Kind::Video));
    }

    /// It says so, and ends as if all's well.
    #[cfg(unix)]
    #[test]
    fn what_could_not_be_read_to_its_end_is_not_kept() {
        let dir = tempfile::tempdir().unwrap();
        for needs in [Needs::All, Needs::WhatItCan] {
            for why in GONE {
                let out = dir.path().join("out.m4a");
                let mut c = Command::new("sh");
                let half = format!("echo half > '{}'; echo 'x: {why}' >&2", out.display());
                c.args(["-c", &half]);
                let done = finish(c, &out, 0.0, needs, &mut |_| Ok(()));
                assert!(done.unwrap_err().to_string().contains("still connected"));
                assert!(!out.exists());
            }
        }
    }
}
