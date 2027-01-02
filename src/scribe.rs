//! ElevenLabs' speech to text, which is online and paid: only for someone who
//! has given it their own key, and only once they've said yes to the price.
//!
//! The key is kept in a file of its own that only they can read. It's given to
//! curl on its input, as any program can see what another was started with,
//! and nothing here says it: not an error, not a log, not `Debug`.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result};
use serde::Deserialize;

use crate::paid::{About, Paid};
use crate::show::{Show, Stage};
use crate::spoken::{Spoken, Word as Kept};
use crate::text::{self, Timed};
use crate::{plain, transcribe};

const WHERE: &str = "https://api.elevenlabs.io/v1/speech-to-text";
/// Dollars for an hour of sound, and how much more with words to get right.
const AN_HOUR: f64 = 0.20;
const WITH_WORDS: f64 = 1.20;
/// What it allows: words to get right, letters in each, and speakers.
const MOST_WORDS: usize = 1000;
const LONGEST_WORD: usize = 50;
pub const MOST_SPEAKERS: u8 = 32;
/// The most of an answer that's read: many hours of speech are a tenth of it.
const LONGEST_ANSWER: u64 = 256 * 1024 * 1024;
/// How a History row's model starts when it was made there.
const MADE_BY: &str = "elevenlabs/";

/// Which of the two does the transcribing, when there's nothing published.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Model {
    #[default]
    Parakeet,
    ElevenLabs,
}

impl Model {
    /// The one that's chosen, if it can be used: with no key, that's Parakeet.
    pub fn usable(self) -> Model {
        match self {
            Model::ElevenLabs if has_key() => self,
            _ => Model::Parakeet,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Model::Parakeet => "Parakeet",
            Model::ElevenLabs => "ElevenLabs",
        }
    }
}

/// The languages the arrows go through, and what they're typed as. Any other
/// can be typed by its code.
const LANGUAGES: [(&str, &str); 40] = [
    ("en", "English"),
    ("es", "Spanish"),
    ("fr", "French"),
    ("de", "German"),
    ("it", "Italian"),
    ("pt", "Portuguese"),
    ("nl", "Dutch"),
    ("pl", "Polish"),
    ("cy", "Welsh"),
    ("ga", "Irish"),
    ("sv", "Swedish"),
    ("da", "Danish"),
    ("no", "Norwegian"),
    ("fi", "Finnish"),
    ("is", "Icelandic"),
    ("cs", "Czech"),
    ("sk", "Slovak"),
    ("hu", "Hungarian"),
    ("ro", "Romanian"),
    ("bg", "Bulgarian"),
    ("el", "Greek"),
    ("ru", "Russian"),
    ("uk", "Ukrainian"),
    ("tr", "Turkish"),
    ("ar", "Arabic"),
    ("he", "Hebrew"),
    ("fa", "Persian"),
    ("ur", "Urdu"),
    ("hi", "Hindi"),
    ("bn", "Bengali"),
    ("pa", "Punjabi"),
    ("ta", "Tamil"),
    ("te", "Telugu"),
    ("id", "Indonesian"),
    ("vi", "Vietnamese"),
    ("th", "Thai"),
    ("ko", "Korean"),
    ("ja", "Japanese"),
    ("zh", "Chinese"),
    ("sw", "Swahili"),
];

/// A language's name, from its code.
pub fn language(code: &str) -> String {
    LANGUAGES
        .iter()
        .find(|(c, _)| *c == code)
        .map_or_else(|| code.to_uppercase(), |(_, name)| (*name).to_string())
}

/// A language's code, from its name or its code.
fn code_of(typed: &str) -> Option<String> {
    let typed = typed.trim().to_lowercase();
    if let Some((code, _)) = LANGUAGES
        .iter()
        .find(|(c, n)| *c == typed || n.to_lowercase() == typed)
    {
        return Some((*code).into());
    }
    let is_code = matches!(typed.len(), 2 | 3) && typed.bytes().all(|b| b.is_ascii_lowercase());
    is_code.then_some(typed)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Numbers {
    #[default]
    Automatic,
    Digits,
    Words,
}

/// What to ask it for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scribe {
    /// The older model, rather than the newest.
    pub v2: bool,
    /// Codes. None: it works it out.
    pub language: Option<String>,
    pub others: Vec<String>,
    pub apart: bool,
    pub most: Option<u8>,
    pub names: bool,
    /// Leave out ums and false starts. It leaves out sounds as well then.
    pub tidy: bool,
    pub sounds: bool,
    pub numbers: Numbers,
    /// Names and words to get right.
    pub words: Vec<String>,
}

impl Default for Scribe {
    fn default() -> Scribe {
        Scribe {
            v2: false,
            language: None,
            others: Vec::new(),
            apart: true,
            most: None,
            names: true,
            tidy: true,
            sounds: true,
            numbers: Numbers::Automatic,
            words: Vec::new(),
        }
    }
}

impl Scribe {
    pub fn version(&self) -> &'static str {
        if self.v2 { "Scribe v2" } else { "Scribe v3" }
    }

    fn id(&self) -> &'static str {
        if self.v2 { "scribe_v2" } else { "scribe_v3" }
    }

    /// What History keeps as the model.
    pub fn made_by(&self) -> String {
        format!("{MADE_BY}{}", self.id())
    }

    pub fn next_language(&mut self, forward: bool) {
        let n = LANGUAGES.len() + 1;
        let at = self
            .language
            .as_ref()
            .and_then(|l| LANGUAGES.iter().position(|(c, _)| c == l))
            .map_or(0, |i| i + 1);
        let next = (at + if forward { 1 } else { n - 1 }) % n;
        self.language = next.checked_sub(1).map(|i| LANGUAGES[i].0.to_string());
    }

    pub fn type_language(&mut self, typed: &str) -> std::result::Result<(), &'static str> {
        self.language = match typed.trim() {
            "" => None,
            typed => Some(code_of(typed).ok_or(ODD_LANGUAGE)?),
        };
        Ok(())
    }

    pub fn type_others(&mut self, typed: &str) -> std::result::Result<(), &'static str> {
        let mut others = Vec::new();
        for one in pieces(typed) {
            let code = code_of(one).ok_or(ODD_LANGUAGE)?;
            if !others.contains(&code) {
                others.push(code);
            }
        }
        self.others = others;
        Ok(())
    }

    pub fn type_words(&mut self, typed: &str) -> std::result::Result<(), &'static str> {
        let mut words: Vec<String> = Vec::new();
        for one in pieces(typed) {
            let one = one.split_whitespace().collect::<Vec<_>>().join(" ");
            if one.chars().count() > LONGEST_WORD || one.split(' ').count() > 5 {
                return Err("Each one can be up to five words and 50 letters.");
            }
            if one.contains(['<', '>', '{', '}', '[', ']', '\\']) {
                return Err("ElevenLabs doesn't take < > { } [ ] or \\ in these.");
            }
            if !words.contains(&one) {
                words.push(one);
            }
        }
        if words.len() > MOST_WORDS {
            return Err("ElevenLabs takes up to 1,000 of these.");
        }
        self.words = words;
        Ok(())
    }

    /// "$0.20", for each hour of sound.
    pub fn by_the_hour(&self) -> String {
        let more = if self.words.is_empty() {
            1.0
        } else {
            WITH_WORDS
        };
        format!("${:.2}", AN_HOUR * more)
    }

    /// About what this much sound would cost, in dollars, as it's said.
    pub fn price(&self, seconds: Option<f64>) -> String {
        let more = if self.words.is_empty() {
            1.0
        } else {
            WITH_WORDS
        };
        let hour = AN_HOUR * more;
        match seconds {
            None => format!("${hour:.2} for each hour of it"),
            Some(s) if s / 3600.0 * hour < 0.01 => "under $0.01".into(),
            Some(s) => format!("about ${:.2}", s / 3600.0 * hour),
        }
    }

    /// The fields it's sent, but for the sound itself.
    fn fields(&self) -> Vec<(&'static str, String)> {
        let yes = |b: bool| b.to_string();
        let mut all = vec![
            ("model_id", self.id().to_string()),
            ("timestamps_granularity", "word".into()),
            ("diarize", yes(self.apart)),
            ("no_verbatim", yes(self.tidy)),
            // On if it isn't said.
            ("tag_audio_events", yes(self.sounds && !self.tidy)),
        ];
        all.extend(self.language.iter().map(|l| ("language_code", l.clone())));
        if self.apart {
            all.extend(self.most.map(|n| ("num_speakers", n.to_string())));
            all.push(("infer_speaker_names", yes(self.names)));
        }
        // It refuses these with the older one.
        if !self.v2 {
            let others = self
                .others
                .iter()
                .filter(|o| Some(*o) != self.language.as_ref());
            all.extend(others.map(|o| ("secondary_language_codes", o.clone())));
            match self.numbers {
                Numbers::Automatic => {}
                Numbers::Digits => all.push(("numbers_format", "digits".into())),
                Numbers::Words => all.push(("numbers_format", "words".into())),
            }
        }
        all.extend(self.words.iter().map(|w| ("keyterms", w.clone())));
        all
    }

    /// Their lines in Options' file.
    pub fn lines_to_keep(&self) -> Vec<String> {
        let onoff = |b: bool| if b { "on" } else { "off" };
        vec![
            format!("elevenlabs_model = {}", self.id()),
            format!(
                "elevenlabs_language = {}",
                self.language.as_deref().unwrap_or("auto")
            ),
            format!("elevenlabs_other_languages = {}", self.others.join(", ")),
            format!("elevenlabs_speakers = {}", onoff(self.apart)),
            format!(
                "elevenlabs_most_speakers = {}",
                self.most.map_or("auto".into(), |n| n.to_string())
            ),
            format!("elevenlabs_names = {}", onoff(self.names)),
            format!("elevenlabs_leave_out_ums = {}", onoff(self.tidy)),
            format!("elevenlabs_sounds = {}", onoff(self.sounds)),
            format!(
                "elevenlabs_numbers = {}",
                match self.numbers {
                    Numbers::Automatic => "auto",
                    Numbers::Digits => "digits",
                    Numbers::Words => "words",
                }
            ),
            format!("elevenlabs_words = {}", self.words.join(", ")),
        ]
    }

    /// One of those, read back. Whether it was one. One that makes no sense
    /// changes nothing.
    pub fn read(&mut self, key: &str, value: &str) -> bool {
        let Some(name) = key.strip_prefix("elevenlabs_") else {
            return false;
        };
        let on = value == "on";
        match name {
            "model" => self.v2 = value == "scribe_v2",
            "language" => self.language = code_of(value).filter(|_| value != "auto"),
            "other_languages" => {
                let _ = self.type_others(value);
            }
            "speakers" => self.apart = on,
            "most_speakers" => {
                self.most = value
                    .parse()
                    .ok()
                    .filter(|n| (1..=MOST_SPEAKERS).contains(n));
            }
            "names" => self.names = on,
            "leave_out_ums" => self.tidy = on,
            "sounds" => self.sounds = on,
            "numbers" => {
                self.numbers = match value {
                    "digits" => Numbers::Digits,
                    "words" => Numbers::Words,
                    _ => Numbers::Automatic,
                }
            }
            "words" => {
                let _ = self.type_words(value);
            }
            _ => return false,
        }
        true
    }
}

const ODD_LANGUAGE: &str = "Type a language, like Welsh, or its code, like cy.";

fn pieces(typed: &str) -> impl Iterator<Item = &str> {
    typed.split(',').map(str::trim).filter(|p| !p.is_empty())
}

/// Who made a transcript, if History says it was made there: "ElevenLabs
/// (Scribe v3)".
pub fn who(model: &str) -> Option<String> {
    let version = match model.strip_prefix(MADE_BY)? {
        "scribe_v3" => "Scribe v3".to_string(),
        "scribe_v2" => "Scribe v2".to_string(),
        other => text::strip_controls(other),
    };
    Some(format!("ElevenLabs ({version})"))
}

// ---- The key -----------------------------------------------------------

/// Someone's own key. It can't be printed.
pub struct Key(String);

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Key(…)")
    }
}

impl Key {
    /// As it's pasted. None if it can't be one.
    pub fn read(pasted: &str) -> Option<Key> {
        let key = pasted.trim();
        let plausible = (20..=200).contains(&key.len())
            && key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'));
        plausible.then(|| Key(key.to_string()))
    }
}

fn key_file() -> Result<PathBuf> {
    Ok(transcribe::app_dir()?.join("elevenlabs-key"))
}

pub fn has_key() -> bool {
    key().is_some()
}

pub fn key() -> Option<Key> {
    key_in(&key_file().ok()?)
}

fn key_in(file: &Path) -> Option<Key> {
    Key::read(&std::fs::read_to_string(file).ok()?)
}

pub fn keep_key(key: &Key) -> Result<()> {
    keep_key_in(&key_file()?, key)
}

fn keep_key_in(file: &Path, key: &Key) -> Result<()> {
    let folder = file.parent().context("no folder for the key")?;
    std::fs::create_dir_all(folder)?;
    // A new file only its owner can read (0600), before the key's in it, and
    // moved into place whole.
    let mut new = tempfile::NamedTempFile::new_in(folder)?;
    new.write_all(key.0.as_bytes())?;
    new.persist(file).map_err(|e| e.error)?;
    Ok(())
}

pub fn forget_key() -> Result<()> {
    match std::fs::remove_file(key_file()?) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

// ---- Asking ------------------------------------------------------------

/// It's longer than what the price was said for, so it isn't sent.
#[derive(Clone, Copy, Debug)]
pub struct Longer {
    pub is: f64,
    pub said: f64,
}

impl std::fmt::Display for Longer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (is, said) = (text::clock(self.is), text::clock(self.said));
        write!(
            f,
            "It's {is} long, not the {said} its price was for, so it wasn't sent."
        )
    }
}

impl std::error::Error for Longer {}

/// All it answered with, if that isn't something with words in it that can be
/// read. It was paid for, so it's to be saved (see `saver::keep_answer`), and
/// `paid` is to be settled once it is.
#[derive(Debug)]
pub struct Unread {
    pub all: Vec<u8>,
    pub paid: Option<Paid>,
}

impl std::fmt::Display for Unread {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ElevenLabs' answer couldn't be read.")
    }
}

impl std::error::Error for Unread {}

/// How much longer it can be than was said, as neither is to the second.
const NEAR_ENOUGH: f64 = 1.02;
const SECONDS_OVER: f64 = 5.0;

/// What ElevenLabs made of something.
pub struct Heard {
    /// Its sentences, with who's speaking in front of each turn.
    pub items: Vec<Timed>,
    /// Every word, for the database.
    pub spoken: Spoken,
    /// What it says it is.
    pub language: String,
    /// In seconds.
    pub took: f64,
    /// All it answered with, just as it did.
    pub answer: Vec<u8>,
    /// Whether every word it says there are is in `spoken`.
    pub whole: bool,
    /// To be settled once what was heard is saved. None, for an answer that's
    /// been read before.
    pub paid: Option<Paid>,
}

/// Transcribe `audio`, which is deleted once it's been made ready if it's in
/// `dir`. It's sent once and never tried again by itself, as each time is paid
/// for. `agreed`: how long the price was said for, if it was for so long and not
/// by the hour. `about`: what it's of, for finishing it if Transclip ends first.
pub fn transcribe(
    audio: &Path,
    scribe: &Scribe,
    agreed: Option<f64>,
    about: &About,
    dir: &Path,
    show: &Show,
) -> Result<Heard> {
    let key = key().ok_or_else(|| plain("There's no ElevenLabs key. Add it in Options."))?;
    show.start(Stage::Prepare, "Preparing audio");
    let paid = Paid::new()?;
    if let Err(e) = make_ready(audio, &paid.sound(), agreed, dir, show) {
        paid.settled();
        return Err(e);
    }
    show.start(Stage::Online, "Transcribing with ElevenLabs");
    let started = Instant::now();
    let told = told(&key, scribe, &paid.sound(), &paid.answer());
    let sent = paid.send(about, &told, show);
    show.finish(Stage::Online, None, "");
    let status = sent?;
    let said = read_answer(&paid.answer())?;
    if status != 200 {
        paid.settled();
        return Err(plain(refused(status, &said, Some(&key))));
    }
    let took = started.elapsed().as_secs_f64();
    if said.is_empty() {
        paid.settled();
        return Err(plain("ElevenLabs sent nothing back."));
    }
    match read_heard(said, took) {
        // It says there are words, and there are none that can be used.
        Ok(heard) if heard.spoken.is_empty() && !heard.whole => Err(Unread {
            all: heard.answer,
            paid: Some(paid),
        }
        .into()),
        Ok(heard) => Ok(Heard {
            paid: Some(paid),
            ..heard
        }),
        Err(unread) => Err(Unread {
            paid: Some(paid),
            ..unread
        }
        .into()),
    }
}

/// What's to be sent, in `sound`, if it's no longer than was agreed.
fn make_ready(
    audio: &Path,
    sound: &Path,
    agreed: Option<f64>,
    dir: &Path,
    show: &Show,
) -> Result<()> {
    show.start(Stage::Prepare, "Preparing audio");
    let made = transcribe::to_flac16k(audio, sound);
    show.finish(Stage::Prepare, None, "");
    made?;
    if audio.starts_with(dir) {
        let _ = std::fs::remove_file(audio);
    }
    show.carry_on()?;
    // How long it is by now isn't a guess, as it can be before. If it can't be
    // told, it could be any length, and nobody's agreed to that.
    if let Some(said) = agreed {
        let is = crate::media::probe(sound).ok().and_then(|f| f.length);
        match is {
            Some(is) if is > said * NEAR_ENOUGH + SECONDS_OVER => {
                return Err(Longer { is, said }.into());
            }
            Some(_) => {}
            None => {
                return Err(plain(
                    "Couldn't check how long it is, so it wasn't sent to ElevenLabs. \
                     ffprobe, which comes with ffmpeg, is needed for that.",
                ));
            }
        }
    }
    show.carry_on()
}

/// What's taken from its answer, which is left as it was.
pub fn read_heard(said: Vec<u8>, took: f64) -> std::result::Result<Heard, Unread> {
    let Ok(answer) = serde_json::from_slice::<Answer>(&said) else {
        return Err(Unread {
            all: said,
            paid: None,
        });
    };
    let language = answer.language_code.clone().unwrap_or_default();
    // English by its short code, as everywhere else here.
    let language = match text::strip_controls(&language).as_str() {
        "eng" => "en".to_string(),
        other => other.to_string(),
    };
    let spoken = spoken(&answer);
    // Its words as one piece of text have to come to the same as those that
    // were taken, with or without its sounds.
    let letters = |words: &mut dyn Iterator<Item = &str>| -> String {
        let words: String = words.collect();
        let words = text::strip_controls(&words);
        words.chars().filter(|c| !c.is_whitespace()).collect()
    };
    let whole = answer.text.as_deref().is_none_or(|all| {
        let all = letters(&mut [all].into_iter());
        let sounds = |with: bool| {
            let words = spoken.words.iter().filter(move |w| with || !w.sound);
            letters(&mut words.map(|w| w.text.as_str()))
        };
        all == sounds(true) || all == sounds(false)
    });
    Ok(Heard {
        items: timed(&answer),
        spoken,
        language,
        took,
        answer: said,
        whole,
        paid: None,
    })
}

pub fn read_answer(file: &Path) -> Result<Vec<u8>> {
    use std::io::Read;
    let mut said = Vec::new();
    // None, if it never answered.
    if let Ok(answer) = std::fs::File::open(file) {
        answer.take(LONGEST_ANSWER).read_to_end(&mut said)?;
    }
    Ok(said)
}

/// In quotes, as curl's own settings are written.
fn quoted(words: &str) -> String {
    let mut out = String::from("\"");
    for c in words.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// What curl is told, on its input.
fn told(key: &Key, scribe: &Scribe, sound: &Path, answer: &Path) -> String {
    let mut all = format!(
        "url = \"{WHERE}\"\n\
         proto = \"=https\"\n\
         connect-timeout = 20\n\
         max-time = 7200\n\
         user-agent = \"Transclip/{}\"\n\
         header = {}\n\
         output = {}\n\
         write-out = \"%{{http_code}} %{{size_upload}} %{{exitcode}}\"\n",
        env!("CARGO_PKG_VERSION"),
        quoted(&format!("xi-api-key: {}", key.0)),
        quoted(&answer.to_string_lossy()),
    );
    for (name, value) in scribe.fields() {
        // As it is, whatever it starts with.
        all.push_str(&format!(
            "form-string = {}\n",
            quoted(&format!("{name}={value}"))
        ));
    }
    // Its name there is always the same, and says nothing of what it is.
    let file = quoted(&sound.to_string_lossy());
    all.push_str(&format!(
        "form = {}\n",
        quoted(&format!("file=@{file};filename=audio.flac;type=audio/flac"))
    ));
    all
}

/// Why it said no, in plain words.
pub fn refused(status: u16, said: &[u8], key: Option<&Key>) -> String {
    #[derive(Deserialize)]
    struct No {
        detail: serde_json::Value,
    }
    let detail = serde_json::from_slice::<No>(said).map_or(serde_json::Value::Null, |n| n.detail);
    let word = |name: &str| detail[name].as_str().unwrap_or_default();
    match (status, word("status")) {
        (_, "quota_exceeded") | (402, _) => {
            "There isn't enough credit left in your ElevenLabs account for this.".into()
        }
        (_, "missing_permissions") | (403, _) => {
            "Your ElevenLabs key isn't allowed to transcribe. Give it Speech to Text on their site."
                .into()
        }
        (401, _) => {
            "ElevenLabs didn't accept your key. Check it in Options, under ElevenLabs.".into()
        }
        (413, _) => "That's more audio than ElevenLabs takes at once.".into(),
        (429, _) => "ElevenLabs is busy just now. Try again in a minute.".into(),
        (500.., _) => "ElevenLabs is having trouble just now. Try again later.".into(),
        _ => {
            // One sentence of theirs, which never has the key in it.
            let why = match &detail {
                serde_json::Value::String(why) => why.as_str(),
                _ => word("message"),
            };
            // The key goes before it's cut, or part of one could be left.
            let why = text::strip_controls(why);
            let why = key.map_or(why.clone(), |key| why.replace(&key.0, "…"));
            let why: String = why.chars().take(200).collect();
            let why = crate::links::only_sites(&why);
            match why.trim() {
                "" => format!("ElevenLabs couldn't transcribe that ({status})."),
                why => format!("ElevenLabs couldn't transcribe that: {why}"),
            }
        }
    }
}

fn or_default<'de, D, T>(from: D) -> std::result::Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::deserialize(from)?.unwrap_or_default())
}

#[derive(Deserialize)]
struct Answer {
    language_code: Option<String>,
    /// All its words, as one piece of text.
    text: Option<String>,
    /// Any of these can be missing, or null.
    #[serde(default, deserialize_with = "or_default")]
    words: Vec<Word>,
    #[serde(default, deserialize_with = "or_default")]
    speaker_names: HashMap<String, Option<String>>,
}

#[derive(Deserialize)]
struct Word {
    text: String,
    #[serde(rename = "type", default, deserialize_with = "or_default")]
    kind: String,
    start: Option<f32>,
    end: Option<f32>,
    speaker_id: Option<String>,
}

impl Answer {
    /// Who speaks, in the order they first do.
    fn people(&self) -> Vec<&str> {
        let mut people: Vec<&str> = Vec::new();
        for who in self.words.iter().filter_map(|w| w.speaker_id.as_deref()) {
            if !people.contains(&who) {
                people.push(who);
            }
        }
        people
    }

    /// The name it worked out for one of `people`, or else a number.
    fn name(&self, who: &str, people: &[&str]) -> String {
        let known = self.speaker_names.get(who).and_then(Option::as_deref);
        let known = known.map(|n| {
            let n: String = text::strip_controls(n).chars().take(60).collect();
            n.split_whitespace().collect::<Vec<_>>().join(" ")
        });
        known.filter(|n| !n.is_empty()).unwrap_or_else(|| {
            let at = people.iter().position(|p| *p == who).unwrap_or(0);
            format!("Speaker {}", at + 1)
        })
    }
}

/// What's kept of its answer: every word and sound, when it's said and by whom.
/// Not when each letter is, how sure it was, or the spaces.
fn spoken(answer: &Answer) -> Spoken {
    let people = answer.people();
    let mut at = 0.0_f32;
    let words = answer.words.iter().filter(|w| w.kind != "spacing");
    let words = words.filter_map(|w| {
        let text = text::strip_controls(&w.text).trim().to_string();
        let start = w.start.filter(|s| s.is_finite()).unwrap_or(at).max(0.0);
        let end = w.end.filter(|e| e.is_finite()).unwrap_or(start).max(start);
        at = end;
        (!text.is_empty()).then(|| Kept {
            text,
            start,
            end,
            who: people
                .iter()
                .position(|p| Some(*p) == w.speaker_id.as_deref()),
            sound: w.kind == "audio_event",
        })
    });
    Spoken {
        words: words.collect(),
        people: people.iter().map(|who| answer.name(who, &people)).collect(),
        joins: Vec::new(),
    }
}

/// Its words as sentences, each with its own times. With two or more people,
/// who's speaking goes in front of the first words of each turn: by the name
/// it worked out, or else by number.
fn timed(answer: &Answer) -> Vec<Timed> {
    let people = answer.people();
    let name = |who: &str| answer.name(who, &people);
    let mut all: Vec<Timed> = Vec::new();
    let mut now: Option<Timed> = None;
    let mut last: Option<&str> = None;
    let mut at = 0.0_f32;
    for w in &answer.words {
        let words = text::strip_controls(&w.text);
        if w.kind == "spacing" {
            if let Some(now) = &mut now {
                now.text.push_str(&words);
            }
            continue;
        }
        if words.trim().is_empty() {
            continue;
        }
        let start = w.start.filter(|s| s.is_finite()).unwrap_or(at).max(0.0);
        let end = w.end.filter(|e| e.is_finite()).unwrap_or(start).max(start);
        at = end;
        let who = w.speaker_id.as_deref().filter(|_| people.len() > 1);
        let turn = who.is_some() && who != last;
        if turn {
            all.extend(now.take());
            last = who;
        }
        let one = now.get_or_insert_with(|| Timed {
            start,
            end,
            text: match who.filter(|_| turn) {
                Some(who) => format!("{}: ", name(who)),
                None => String::new(),
            },
            turn,
            words: Vec::new(),
        });
        one.text.push_str(&words);
        one.end = end;
        let done = words.trim_end_matches(['"', '\'', ')', '”', '’']);
        if done.ends_with(['.', '?', '!', '…', '。', '？', '！']) {
            all.extend(now.take());
        }
    }
    all.extend(now);
    for one in &mut all {
        one.text = one.text.trim().to_string();
    }
    all.retain(|t| !t.text.is_empty());
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "sk_0123456789abcdef0123456789";

    fn secret() -> Key {
        Key::read(SECRET).unwrap()
    }

    #[test]
    fn the_key_is_never_printed_and_only_its_owner_can_read_it() {
        assert_eq!(format!("{:?}", secret()), "Key(…)");
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("new/elevenlabs-key");
        keep_key_in(&file, &secret()).unwrap();
        assert_eq!(key_in(&file).unwrap().0, SECRET);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        for odd in [
            "",
            "short",
            "https://example.com/a/long/address",
            "two words in here ok",
        ] {
            assert!(Key::read(odd).is_none(), "{odd}");
        }
        // Even if they were to say it back.
        let said = format!(r#"{{"detail":{{"status":"odd","message":"no {SECRET}"}}}}"#);
        assert!(!refused(400, said.as_bytes(), Some(&secret())).contains(SECRET));
        // Nor part of it, where what they say is cut short.
        for before in 180..200 {
            let said = format!(
                r#"{{"detail":{{"message":"{} {SECRET}"}}}}"#,
                "a".repeat(before)
            );
            assert!(!refused(400, said.as_bytes(), Some(&secret())).contains(&SECRET[..5]));
        }
    }

    #[test]
    fn what_is_asked_for_is_what_was_chosen() {
        let has = |s: &Scribe, name: &str| -> Vec<String> {
            let all = s.fields().into_iter().filter(|(n, _)| *n == name);
            all.map(|(_, v)| v).collect()
        };
        let mut s = Scribe::default();
        assert_eq!(has(&s, "model_id"), ["scribe_v3"]);
        assert_eq!(has(&s, "no_verbatim"), ["true"]);
        assert_eq!(has(&s, "tag_audio_events"), ["false"]);
        assert!(has(&s, "language_code").is_empty());
        s.tidy = false;
        assert_eq!(has(&s, "tag_audio_events"), ["true"]);
        s.type_language("Welsh").unwrap();
        s.type_others("english, cy, Spanish").unwrap();
        s.numbers = Numbers::Words;
        s.most = Some(3);
        assert_eq!(has(&s, "language_code"), ["cy"]);
        assert_eq!(has(&s, "secondary_language_codes"), ["en", "es"]);
        assert_eq!(has(&s, "numbers_format"), ["words"]);
        assert_eq!(has(&s, "num_speakers"), ["3"]);
        // It refuses these with the older one.
        s.v2 = true;
        assert!(has(&s, "secondary_language_codes").is_empty());
        assert!(has(&s, "numbers_format").is_empty());
        s.apart = false;
        assert!(has(&s, "num_speakers").is_empty());
        assert!(has(&s, "infer_speaker_names").is_empty());
    }

    #[test]
    fn choices_are_kept_and_odd_lines_change_nothing() {
        let mut s = Scribe {
            v2: true,
            apart: false,
            most: Some(4),
            numbers: Numbers::Digits,
            ..Scribe::default()
        };
        s.type_language("fr").unwrap();
        s.type_words("Llanelli,  Siân  Jones , Llanelli").unwrap();
        assert_eq!(s.words, ["Llanelli", "Siân Jones"]);
        let mut back = Scribe::default();
        for line in s.lines_to_keep() {
            let (key, value) = line.split_once('=').unwrap();
            assert!(back.read(key.trim(), value.trim()), "{line}");
        }
        assert_eq!(back, s);
        assert!(!back.read("saving", "on") && !back.read("elevenlabs_odd", "on"));
        back.read("elevenlabs_most_speakers", "99");
        assert_eq!(back.most, None);
        assert!(s.type_words("one two three four five six").is_err());
        assert!(s.type_words("a[b]").is_err());
        assert!(s.type_language("no such language").is_err());
        assert_eq!(s.language.as_deref(), Some("fr"));
        // The arrows go all the way round.
        let mut s = Scribe::default();
        s.next_language(false);
        s.next_language(true);
        assert_eq!(s.language, None);
    }

    #[test]
    fn the_price_is_said_before() {
        let mut s = Scribe::default();
        assert_eq!(s.price(Some(842.0)), "about $0.05");
        assert_eq!(s.price(Some(20.0)), "under $0.01");
        assert_eq!(s.price(None), "$0.20 for each hour of it");
        s.type_words("Llanelli").unwrap();
        assert_eq!(s.price(Some(3600.0)), "about $0.24");
    }

    #[test]
    fn nothing_put_in_a_setting_can_add_one() {
        assert_eq!(quoted("a\"b\\c\nurl = x"), r#""a\"b\\c url = x""#);
        let mut s = Scribe::default();
        s.type_words("say \"hello\"").unwrap();
        let sound = Path::new("/tmp/a \"b\"/audio.flac");
        let told = told(&secret(), &s, sound, Path::new("/tmp/answer.json"));
        assert!(
            told.contains(r#"form-string = "keyterms=say \"hello\"""#),
            "{told}"
        );
        assert!(told.contains(r#"form = "file=@\"/tmp/a \\\"b\\\"/audio.flac\";filename"#));
        assert_eq!(told.lines().filter(|l| l.starts_with("url")).count(), 1);
    }

    /// By the real curl, to a server here: what arrives is what was meant.
    #[cfg(unix)]
    #[test]
    fn curl_sends_the_key_the_settings_and_the_sound() {
        use std::io::{BufRead, BufReader, Read};
        if !crate::program::on_path("curl") {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let sound = dir.path().join("an \"odd\" name; x.flac");
        std::fs::write(&sound, "SOUND").unwrap();
        let answer = dir.path().join("answer.json");
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let here = format!("http://{}/", server.local_addr().unwrap());
        let served = std::thread::spawn(move || {
            let (stream, _) = server.accept().unwrap();
            let mut from = BufReader::new(&stream);
            let (mut head, mut length) = (String::new(), 0);
            loop {
                let mut line = String::new();
                from.read_line(&mut line).unwrap();
                if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
                    length = n.trim().parse().unwrap();
                }
                if line.trim().is_empty() {
                    break;
                }
                head.push_str(&line);
            }
            let mut body = vec![0; length];
            from.read_exact(&mut body).unwrap();
            (&stream)
                .write_all(b"HTTP/1.1 401 No\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                .unwrap();
            (head, String::from_utf8(body).unwrap())
        });
        let mut s = Scribe::default();
        s.type_words("@home, say \"hello\"").unwrap();
        let told = told(&secret(), &s, &sound, &answer)
            .replace(WHERE, &here)
            .replace("proto = \"=https\"", "noproxy = \"*\"");
        let paid = Paid::new_in(dir.path()).unwrap();
        let about = crate::paid::tests::about("file 1");
        assert_eq!(paid.send(&about, &told, &Show::lines()).unwrap(), 401);
        assert_eq!(read_answer(&answer).unwrap(), b"{}");
        let (head, body) = served.join().unwrap();
        assert!(head.contains(&format!("xi-api-key: {SECRET}")), "{head}");
        for (name, value) in [
            ("model_id", "scribe_v3"),
            ("diarize", "true"),
            ("keyterms", "@home"),
            ("keyterms", "say \"hello\""),
        ] {
            let part = format!("name=\"{name}\"\r\n\r\n{value}\r\n");
            assert!(body.contains(&part), "{part} in {body}");
        }
        assert!(body.contains("filename=\"audio.flac\"") && body.contains("SOUND"));
        assert!(!body.contains("odd"), "{body}");
    }

    fn answer(json: &str) -> Vec<Timed> {
        timed(&serde_json::from_str(json).unwrap())
    }

    #[test]
    fn each_turn_starts_with_who_is_speaking() {
        let said = answer(
            r#"{"language_code":"en","text":"","words":[
              {"text":"Is","type":"word","start":0.5,"end":0.7,"speaker_id":"speaker_0"},
              {"text":" ","type":"spacing","start":0.7,"end":0.8,"speaker_id":"speaker_0"},
              {"text":"it?","type":"word","start":0.8,"end":1.0,"speaker_id":"speaker_0"},
              {"text":" ","type":"spacing","speaker_id":"speaker_0"},
              {"text":"Yes.","type":"word","start":2.0,"end":2.5,"speaker_id":"speaker_1"},
              {"text":" ","type":"spacing"},
              {"text":"It","type":"word","start":3.0,"end":3.1,"speaker_id":"speaker_1"},
              {"text":" is","type":"word","start":3.1,"end":3.4,"speaker_id":"speaker_1"}],
              "speaker_names":{"speaker_1":"Siân"}}"#,
        );
        let texts: Vec<&str> = said.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(texts, ["Speaker 1: Is it?", "Siân: Yes.", "It is"]);
        assert_eq!(
            said.iter().map(|t| t.turn).collect::<Vec<_>>(),
            [true, true, false]
        );
        assert_eq!((said[1].start, said[1].end), (2.0, 2.5));
    }

    #[test]
    fn one_person_is_not_named_and_nothing_is_made_up() {
        let said = answer(
            r#"{"words":[{"text":"Hello.","type":"word","start":1.0,"end":1.5,"speaker_id":"speaker_0"},
                {"text":"(laughter)","type":"audio_event","speaker_id":"speaker_0"}]}"#,
        );
        assert_eq!(said[0].text, "Hello.");
        assert_eq!((said[1].text.as_str(), said[1].start), ("(laughter)", 1.5));
        assert!(!said[0].turn);
        assert!(answer(r#"{"words":[]}"#).is_empty());
    }

    #[test]
    fn why_it_said_no_is_in_plain_words() {
        let no = |status, said: &str| refused(status, said.as_bytes(), Some(&secret()));
        let detail = |s: &str| format!(r#"{{"detail":{{"status":"{s}","message":"Odd"}}}}"#);
        assert!(no(401, &detail("invalid_api_key")).contains("didn't accept your key"));
        assert!(no(401, &detail("quota_exceeded")).contains("enough credit"));
        assert!(no(401, &detail("missing_permissions")).contains("isn't allowed"));
        assert!(no(429, "").contains("busy"));
        assert!(no(503, "<html>").contains("trouble"));
        assert_eq!(
            no(422, &detail("odd")),
            "ElevenLabs couldn't transcribe that: Odd"
        );
        assert_eq!(
            no(400, "nonsense"),
            "ElevenLabs couldn't transcribe that (400)."
        );
    }

    #[test]
    fn history_says_who_made_it() {
        assert_eq!(
            who(&Scribe::default().made_by()).unwrap(),
            "ElevenLabs (Scribe v3)"
        );
        assert_eq!(who("parakeet-x"), None);
    }

    const TWO: &str = r#"{"language_code":"eng","language_probability":0.98,
        "text":"Is it on? Running. (laughter)","words":[
        {"text":"Is","type":"word","start":0.5,"end":0.7,"speaker_id":"speaker_0","logprob":-0.1,
         "characters":[{"text":"I","start":0.5,"end":0.6},{"text":"s","start":0.6,"end":0.7}]},
        {"text":" ","type":"spacing","speaker_id":"speaker_0"},
        {"text":"it","type":"word","start":0.8,"end":0.9,"speaker_id":"speaker_0"},
        {"text":" ","type":"spacing","speaker_id":"speaker_0"},
        {"text":"on?","type":"word","start":0.9,"end":1.0,"speaker_id":"speaker_0"},
        {"text":" ","type":"spacing","speaker_id":"speaker_1"},
        {"text":"Running.","type":"word","start":2.0,"end":2.5,"speaker_id":"speaker_1"},
        {"text":" ","type":"spacing","speaker_id":"speaker_1"},
        {"text":"(laughter)","type":"audio_event","start":3.0,"end":4.0,"speaker_id":"speaker_1"}],
        "speaker_names":{"speaker_1":"Elinor"}}"#;

    /// Every word, its times and who says it are taken, and the answer itself is
    /// left just as it was.
    #[test]
    fn all_that_is_wanted_is_taken_and_the_answer_is_not_changed() {
        let heard = read_heard(TWO.as_bytes().to_vec(), 3.0).unwrap();
        assert_eq!(heard.answer, TWO.as_bytes());
        assert_eq!(heard.language, "en");
        assert!(heard.whole);
        let spoken = &heard.spoken;
        assert_eq!(spoken.people, ["Speaker 1", "Elinor"]);
        let all: Vec<_> = spoken
            .words
            .iter()
            .map(|w| (w.text.as_str(), w.start, w.end, w.who, w.sound))
            .collect();
        assert_eq!(
            all,
            [
                ("Is", 0.5, 0.7, Some(0), false),
                ("it", 0.8, 0.9, Some(0), false),
                ("on?", 0.9, 1.0, Some(0), false),
                ("Running.", 2.0, 2.5, Some(1), false),
                ("(laughter)", 3.0, 4.0, Some(1), true),
            ]
        );
        // The transcript has the same words in it, in the same order.
        let blocks = text::blocks(&heard.items, &[]);
        let times: Vec<_> = spoken.starts(&blocks).into_iter().flatten().collect();
        assert_eq!(times.iter().flatten().count(), 5, "{blocks:?}");
        // Without how sure it was, or when each letter is.
        assert!(!spoken.written().contains("-0.1"));
        assert!(spoken.written().len() * 4 < TWO.len());
    }

    /// If it says there are words that weren't taken, that's known.
    #[test]
    fn words_that_were_missed_are_noticed() {
        let whole = |json: &str| read_heard(json.as_bytes().to_vec(), 1.0).unwrap().whole;
        assert!(!whole(
            &TWO.replace("Is it on? Running.", "Is it on? No. Running.")
        ));
        // Its sounds may or may not be in that, and it may not be there at all.
        assert!(whole(&TWO.replace("Running. (laughter)\"", "Running.\"")));
        assert!(whole(r#"{"words":[]}"#));
        let Err(Unread { all, .. }) = read_heard(b"not an answer".to_vec(), 1.0) else {
            panic!("it was read");
        };
        assert_eq!(all, b"not an answer");
    }

    /// What isn't there doesn't stop the rest being used.
    #[test]
    fn an_answer_with_gaps_in_it_is_still_read() {
        let heard = |json: &str| read_heard(json.as_bytes().to_vec(), 1.0).unwrap();
        let odd = heard(
            r#"{"text":"Hello.","speaker_names":{"speaker_0":null},
                "words":[{"text":"Hello.","start":0.1,"end":0.4,"speaker_id":"speaker_0"}]}"#,
        );
        assert!(odd.whole);
        assert_eq!(odd.items[0].text, "Hello.");
        let none = heard(r#"{"text":"Hello.","words":null,"speaker_names":null}"#);
        assert!(!none.whole && none.spoken.is_empty());
    }
}
