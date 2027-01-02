//! Keeping audio and videos, and a person's own files, in a real run with
//! stand-ins for yt-dlp and ffmpeg.
#![cfg(unix)]

mod common;

use std::path::{Path, PathBuf};
use std::time::Duration;

use common::QUICK;
use common::run::{ENTER, ESC, Run};
use rusqlite::Connection;

const DEL: &str = "\x1b[3~";
const TAB: &str = "\t";
const UP: &str = "\x1b[A";
const DOWN: &str = "\x1b[B";
const RIGHT: &str = "\x1b[C";
const LEFT: &str = "\x1b[D";
/// How long a price is on the screen before it can be agreed to, and more.
const AGREE: Duration = Duration::from_millis(900);

/// In front of the usual stand-in: what's asked to be kept is.
const KEEPS: &str = r#"#!/bin/sh
case " $* " in
*/audio.*)
  while [ $# -gt 0 ]; do
    if [ "$1" = -o ]; then out=$2; fi
    shift
  done
  echo sound > "$(dirname "$out")/audio.m4a"
  exit ;;
*/kept.*)
  echo "$*" >> "$HOME/kept-asked"
  while [ $# -gt 0 ]; do
    if [ "$1" = -o ]; then out=$2; fi
    shift
  done
  if [ -e "$HOME/slow-download" ]; then echo > "$HOME/downloading"; exec sleep 60; fi
  if [ -e "$HOME/no-download" ]; then echo "ERROR: it broke" >&2; exit 1; fi
  case "$(cat "$HOME/kept-asked")" in
  *"bv*"*) echo video > "$(dirname "$out")/kept.mp4" ;;
  *) echo sound > "$(dirname "$out")/kept.opus" ;;
  esac
  exit ;;
esac
if [ -e "$HOME/has-pictures" ]; then
  "$(dirname "$0")/yt-dlp-usual" "$@" | sed 's/"duration":60,/"duration":60,"formats":[{"vcodec":"avc1","acodec":"mp4a","height":720,"filesize":6000000},{"vcodec":"none","acodec":"mp4a","filesize":2000000}],/'
  exit
fi
exec "$(dirname "$0")/yt-dlp-usual" "$@"
"#;

/// A video has pictures and sound; anything else only sound. Each film says in
/// it what it's called, so one that's joined from several is as long as they
/// all are.
const FFPROBE: &str = r#"#!/bin/sh
for file; do :; done
file=${file#file:}
sound='{"codec_type":"audio","codec_name":"aac","channels":2,"sample_rate":"48000"}'
long=$(( $(grep -o '\.mp4' "$file" | wc -l) * 842 + $(grep -o '\.m4a' "$file" | wc -l) * 680 ))
case $file in
*to-send.flac)
  if [ -e "$HOME/no-telling" ]; then exit 1; fi
  long=1; if [ -e "$HOME/really-long" ]; then long=1220; fi
  echo "{\"streams\":[$sound],\"format\":{\"duration\":\"$long\"}}" ;;
*.mp4|*.mov)
  if [ "$long" = 0 ]; then long=842; fi
  echo "{\"streams\":[{\"codec_type\":\"video\",\"codec_name\":\"h264\",\"width\":1920,\"height\":1080},$sound],\"format\":{\"duration\":\"$long\"}}" ;;
*)
  if [ "$long" = 0 ]; then long=680; fi
  echo "{\"streams\":[$sound],\"format\":{\"duration\":\"$long\"}}" ;;
esac
"#;

/// Puts what it's given one after another, and nothing more.
const FFMPEG: &str = r#"#!/bin/sh
echo "$*" >> "$HOME/ffmpeg-asked"
for last; do :; done
last=${last#file:}
if [ "$last" = - ]; then exit; fi
new=$(mktemp)
while [ $# -gt 0 ]; do
  if [ "$1" = -i ]; then
    from=${2#file:}
    case $from in
    */title.txt) ;;
    */order.txt)
      sed "s/^file '//; s/'\$//" "$from" | while read -r one; do cat "$one"; done >> "$new" ;;
    *) cat "$from" >> "$new" ;;
    esac
  fi
  shift
done
mv "$new" "$last"
"#;

/// Stands in for ElevenLabs: notes what it was started with and what it was
/// told, and answers as it's asked to.
const CURL: &str = r#"#!/bin/sh
echo "$*" >> "$HOME/curl-args"
cat > "$HOME/curl-told"
if [ -e "$HOME/slow-second" ] && [ "$(wc -l < "$HOME/curl-args")" -gt 1 ]; then
  echo > "$HOME/sending"
  exec sleep 60
fi
out=$(sed -n 's/^output = "\(.*\)"$/\1/p' "$HOME/curl-told")
if [ -e "$HOME/no-credit" ]; then
  echo '{"detail":{"status":"quota_exceeded","message":"No"}}' > "$out"
  printf 401
  exit
fi
if [ -e "$HOME/answer" ]; then
  cat "$HOME/answer" > "$out"
  printf 200
  exit
fi
cat > "$out" <<'END'
{"language_code":"eng","words":[
{"text":"Is","type":"word","start":0.5,"end":0.7,"speaker_id":"speaker_0"},
{"text":" ","type":"spacing","speaker_id":"speaker_0"},
{"text":"it","type":"word","start":0.8,"end":0.9,"speaker_id":"speaker_0"},
{"text":" ","type":"spacing","speaker_id":"speaker_0"},
{"text":"on?","type":"word","start":0.9,"end":1.0,"speaker_id":"speaker_0"},
{"text":" ","type":"spacing","speaker_id":"speaker_1"},
{"text":"Running.","type":"word","start":2.0,"end":2.5,"speaker_id":"speaker_1"}],
"speaker_names":{"speaker_1":"Elinor"}}
END
printf 200
"#;

const KEY: &str = "sk_madeup0123456789abcdefghij";

fn read(run: &Run, name: &str) -> String {
    std::fs::read_to_string(run.home.path().join(name)).unwrap_or_default()
}

fn run(options: &str) -> Run {
    run_keeping(options, "1")
}

/// `history`: the answer to whether to keep one.
fn run_keeping(options: &str, history: &str) -> Run {
    let mut run = Run::new();
    let bin = run.bin.path();
    std::fs::rename(bin.join("yt-dlp"), bin.join("yt-dlp-usual")).unwrap();
    common::stand_in(bin, "yt-dlp", KEEPS);
    common::stand_in(bin, "ffprobe", FFPROBE);
    common::stand_in(bin, "ffmpeg", FFMPEG);
    common::stand_in(bin, "curl", CURL);
    let app = app(&run);
    std::fs::create_dir_all(&app).unwrap();
    let folder = run.home.path().join("Transclip");
    let options = format!("save_folder = {}\n{options}", folder.display());
    if options.contains("elevenlabs") {
        std::fs::write(app.join("elevenlabs-key"), KEY).unwrap();
    }
    std::fs::write(app.join("options"), options).unwrap();
    run.begin(&[], &[]);
    run.welcome(history);
    run
}

fn app(run: &Run) -> PathBuf {
    run.home.path().join(match cfg!(target_os = "macos") {
        true => "Library/Application Support/transclip",
        false => "transclip",
    })
}

impl Run {
    /// Wait for this not to be on the screen.
    fn shows_no(&mut self, words: &str) {
        self.until(&format!("no {words}"), |_, now| !now.contains(words));
    }
}

/// What's in Transclip's folder, by its place there, without when each folder
/// was made.
fn files(run: &Run) -> Vec<String> {
    fn within(folder: &Path, all: &mut Vec<PathBuf>) {
        for f in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            match f.path() {
                p if p.is_dir() => within(&p, all),
                p => all.push(p),
            }
        }
    }
    let folder = run.home.path().join("Transclip");
    let mut all = Vec::new();
    within(&folder, &mut all);
    let mut all: Vec<String> = all
        .iter()
        .map(|p| p.strip_prefix(&folder).unwrap().display().to_string())
        .map(|p| match (p.find(" ("), p.find(")/")) {
            // When it was made, as " (30 Dec 2026, 14.05)".
            (Some(from), Some(to)) => {
                let when = &p[from + 2..to];
                assert!(when.contains(", ") && when.contains('.'), "{p}");
                format!("{}{}", &p[..from], &p[to + 1..])
            }
            _ => p,
        })
        .collect();
    all.sort();
    all
}

fn listed(run: &Run) -> i64 {
    Connection::open(app(run).join("library.db"))
        .unwrap()
        .query_row(
            "SELECT count(*) FROM media WHERE deleted_at IS NULL",
            [],
            |r| r.get(0),
        )
        .unwrap()
}

#[test]
fn the_audio_is_kept_when_it_is_said_to_be() {
    // Bigger than it's to be without asking.
    let mut run = run("get = both\nsave_link_videos = ask\nsave_ask_above = 1 MB\n");
    std::fs::write(run.home.path().join("has-pictures"), "").unwrap();
    run.go(QUICK);
    run.shows("Hello there.");
    run.shows("Keep the audio (2 MB) or the video (6 MB) too?");
    // Nothing's kept by being asked, or by a letter in a paste.
    run.send("and\r");
    run.wait(Duration::from_millis(300));
    assert!(files(&run).is_empty());
    run.send("a");
    run.shows("Audio kept, ");
    run.shows("Hello there.");
    run.shows("Keep the video (6 MB) too?");
    assert_eq!(files(&run), ["Audio/YouTube/A quick video.opus"]);
    run.send(ESC);
    run.home_again();
    // It's in Audio, with its transcript.
    run.send("a");
    run.shows("From links");
    run.shows("A quick video");
    run.send(ENTER);
    run.shows("+ Transcribe it again (Parakeet)");
    run.shows("Its own captions");
    run.send(ESC);
    run.shows("From links");
    // Deleted, it goes in the bin with its file left alone, and back.
    run.send(DEL);
    run.shows("In the bin until ");
    assert_eq!((listed(&run), files(&run).len()), (0, 1));
    run.send(ESC);
    run.home_again();
    run.send("b");
    // Not "Audio", which the front page says too: a Return sent before the bin's
    // open is taken with the b, as something pasted.
    run.shows("goes for good after");
    run.send(ENTER);
    run.shows("Back in Audio, as it was.");
    assert_eq!(listed(&run), 1);
    run.send(ESC);
    run.home_again();
    // For good, and its file goes too.
    run.send("a");
    run.shows("From links");
    run.send(DEL);
    run.shows("In the bin until ");
    run.send(ESC);
    run.home_again();
    run.send("b");
    run.shows("goes for good after");
    run.send(DEL);
    run.shows("Gone for good.");
    assert!(files(&run).is_empty());
    run.send("\x03");
    run.ends();
}

#[test]
fn never_asks_nothing_and_always_does_it_by_itself() {
    let mut run = run("get = both\n");
    run.go(QUICK);
    run.shows("Audio kept, ");
    run.shows("Hello there.");
    run.shows_no("Keep the");
    assert_eq!(files(&run), ["Audio/YouTube/A quick video.opus"]);
    run.send(ESC);
    run.home_again();
    // With only its transcript wanted, nothing's kept or asked.
    run.send(LEFT);
    run.send(LEFT);
    run.go("https://youtu.be/twohellos__");
    run.shows("Hello again.");
    run.shows_no("Keep the");
    assert_eq!(files(&run).len(), 1);
    run.send(ESC);
    run.home_again();
    // The words of one that's here already, and its audio, which isn't.
    run.send(LEFT);
    run.go("https://youtu.be/twohellos__");
    run.shows("You already have this one:");
    run.send(ENTER);
    run.shows("From your history: ");
    assert_eq!(files(&run).len(), 2);
    run.send("\x03");
    run.ends();
}

/// The words are shown, and what went wrong with the rest said.
#[test]
fn a_transcript_is_never_lost_to_a_download_that_fails() {
    let mut run = run("get = both\n");
    std::fs::write(run.home.path().join("no-download"), "").unwrap();
    run.go(QUICK);
    run.shows("Hello there.");
    run.shows("Couldn't keep the audio");
    assert!(files(&run).is_empty());
    run.send("\x03");
    run.ends();
}

#[test]
fn only_the_audio_of_a_link() {
    let mut run = run("");
    run.send(RIGHT);
    run.shows("● Audio only");
    run.go(QUICK);
    run.shows("Audio kept, ");
    run.shows("+ Transcribe it (Parakeet)");
    assert_eq!(files(&run), ["Audio/YouTube/A quick video.opus"]);
    run.send(ESC);
    run.home_again();
    // The same again is only shown.
    run.go(QUICK);
    run.shows("You have this one already.");
    assert_eq!(files(&run).len(), 1);
    run.send("\x03");
    run.ends();
}

/// Pasted where it is, a file's audio is kept and the file isn't changed.
#[test]
fn a_file_of_your_own() {
    let mut run = run("make_from_each = audio\n");
    let film = run.home.path().join("Beach day.mp4");
    std::fs::write(&film, "a film").unwrap();
    run.paste(film.to_str().unwrap());
    run.send(ENTER);
    run.shows("From your video  14:02");
    run.shows("What do you want?");
    run.shows("Its sound, as a file");
    run.shows("Saved in Transclip › From my files.");
    run.send(ENTER);
    run.shows("─ Made ─");
    run.shows("All of it is kept. Its files are in ~/Transclip/");
    assert_eq!(files(&run), ["From my files/Beach day/Beach day.m4a"]);
    // The film is listed as well, by itself.
    assert_eq!(listed(&run), 2);
    // Its own page has all there is of it.
    run.send(ENTER);
    run.shows("Your video");
    run.shows("Beach day.m4a");
    run.shows("+ Transcribe it (Parakeet)");
    run.send(ESC);
    run.shows("─ Made ─");
    run.send(ESC);
    run.home_again();
    run.send("v");
    run.shows("Beach day");
    run.send(DEL);
    run.shows("Your own file hasn't been touched.");
    // The audio was wanted last time, so it's ticked now, and it's there.
    run.send("a");
    run.shows("─ Choose files");
    run.paste(film.to_str().unwrap());
    run.shows("From your video  14:02");
    run.send(ENTER);
    run.shows("─ Made ─");
    assert_eq!(listed(&run), 2);
    assert_eq!(std::fs::read(&film).unwrap(), b"a film");
    assert_eq!(files(&run), ["From my files/Beach day/Beach day.m4a"]);
    run.send("\x03");
    run.ends();
}

/// Three to choose from, in a folder of their own, with something else.
fn three(run: &Run) -> PathBuf {
    let films = run.home.path().join("Films");
    std::fs::create_dir(&films).unwrap();
    for name in [
        "Beach day 1.mp4",
        "Beach day 2.mp4",
        "Walk home.m4a",
        "notes.txt",
    ] {
        std::fs::write(films.join(name), name).unwrap();
    }
    films
}

/// All of them, from the front screen to what there is to make.
fn choose_all(run: &mut Run, films: &Path) {
    run.send(TAB);
    run.shows("Choose files, or drop them here");
    choose_again(run, films);
}

/// The same, from the front page's My files.
fn choose_again(run: &mut Run, films: &Path) {
    run.send(ENTER);
    run.shows("─ Choose files");
    run.paste(films.to_str().unwrap());
    run.shows("Beach day 1.mp4");
    run.send("a");
    run.shows("chosen, ");
    run.send(ENTER);
}

/// The two videos, joined: the second first if it's to be.
fn join_both(run: &mut Run, films: &Path, second_first: bool) {
    std::fs::remove_file(films.join("Walk home.m4a")).unwrap();
    choose_all(run, films);
    run.shows("Your 2 videos");
    run.shows("Pick at least two to join.");
    let (first, then) = match second_first {
        true => (DOWN, UP),
        false => (UP, DOWN),
    };
    run.send(first);
    run.send(" ");
    run.shows("is first. Pick at least one more.");
    run.send(then);
    run.send(" ");
    run.shows(match second_first {
        true => "Beach day 2, then Beach day 1",
        false => "Beach day 1, then Beach day 2",
    });
    run.send(ENTER);
    run.shows("From the joined video  28:04");
}

fn count(run: &Run, table: &str) -> i64 {
    Connection::open(app(run).join("transclip.db"))
        .unwrap()
        .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

/// Several at once, for one price: a video, its sound and its words, in a folder
/// of their own under the name that's typed, with the full original.
#[test]
fn videos_are_joined_in_the_order_they_are_numbered() {
    let mut run = run("transcribe_with = elevenlabs\nmake_joined_video = transcript audio video\n");
    let films = three(&run);
    join_both(&mut run, &films, true);
    run.shows("Both as one video");
    run.shows("The words of both");
    run.shows("Saved in Transclip › Joined › Beach day.");
    run.send("n");
    for _ in 0.."Beach day".len() {
        run.send("\x7f");
    }
    run.send("Summer");
    run.send(ENTER);
    run.shows("Joined › Summer.");
    run.send(ENTER);
    run.shows("2 files");
    run.shows("about $0.09");
    assert_eq!(read(&run, "curl-args"), "", "sent before it was agreed");
    run.wait(AGREE);
    run.send(ENTER);
    run.shows("All of it is kept.");
    assert_eq!(sent(&run), 2);
    let made = [
        "Joined/Summer/Subtitles (ElevenLabs).srt",
        "Joined/Summer/Summer.m4a",
        "Joined/Summer/Summer.mp4",
        "Joined/Summer/Transcript (ElevenLabs), Beach day 1.json",
        "Joined/Summer/Transcript (ElevenLabs), Beach day 2.json",
        "Joined/Summer/Transcript (ElevenLabs).txt",
    ];
    assert_eq!(files(&run), made);
    let of = |name: &str| std::fs::read(home_of(&run, "Joined").join(name)).unwrap();
    // One after the other, in that order, and the answers as they came.
    assert_eq!(of("Summer.mp4"), b"Beach day 2.mp4Beach day 1.mp4");
    let answer = CURL.split("<<'END'\n").nth(1).unwrap();
    let answer = answer.split("END\n").next().unwrap();
    assert_eq!(
        of("Transcript (ElevenLabs), Beach day 1.json"),
        answer.as_bytes()
    );
    let text = String::from_utf8(of("Transcript (ElevenLabs).txt")).unwrap();
    let at = |words: &str| {
        text.find(words)
            .unwrap_or_else(|| panic!("{words}: {text}"))
    };
    assert!(at("Summer") < at("Beach day 2") && at("Beach day 2") < at("Beach day 1"));
    // The second's words are as much later as the first is long.
    let subtitles = String::from_utf8(of("Subtitles (ElevenLabs).srt")).unwrap();
    assert!(subtitles.contains("00:14:02,500 --> "), "{subtitles}");
    // Theirs, and the two that were joined.
    assert_eq!((count(&run, "transcripts"), listed(&run)), (3, 4));
    run.send(ENTER);
    run.shows("Made from 2 files");
    run.shows("Beach day 1");
    run.send(ESC);
    run.shows("─ Made ─");
    run.send(ESC);
    run.shows("Choose files, or drop them here");
    for name in ["Beach day 1.mp4", "Beach day 2.mp4"] {
        assert_eq!(std::fs::read_to_string(films.join(name)).unwrap(), name);
    }
    run.send("\x03");
    run.ends();
}

/// The one folder in `Joined`, or in `From my files`.
fn home_of(run: &Run, place: &str) -> PathBuf {
    let all = std::fs::read_dir(run.home.path().join("Transclip").join(place)).unwrap();
    let all: Vec<PathBuf> = all.map(|f| f.unwrap().path()).collect();
    assert_eq!(all.len(), 1, "{all:?}");
    all[0].clone()
}

/// A mix can't be joined, so there's one page, and each has its own folder. What's
/// there already isn't paid for or made again.
#[test]
fn a_mix_is_kept_separate_and_never_paid_for_twice() {
    let mut run = run("transcribe_with = elevenlabs\nmake_from_each = transcript audio\n");
    let films = three(&run);
    choose_all(&mut run, &films);
    run.shows("From each file  kept separate");
    run.shows("3 transcripts, one for each");
    run.send(ENTER);
    agree(&mut run, "about $0.13");
    run.shows("All of it is kept.");
    run.shows("Their files are in ~/Transclip/From my files.");
    let made = files(&run);
    for name in ["Beach day 1", "Beach day 2", "Walk home"] {
        for file in [
            "Subtitles (ElevenLabs).srt",
            "Transcript (ElevenLabs).json",
            "Transcript (ElevenLabs).txt",
        ] {
            let file = format!("From my files/{name}/{file}");
            assert!(made.contains(&file), "{file} in {made:?}");
        }
    }
    // Their videos' sound, and not a copy of what's sound already.
    let sound = made.iter().filter(|f| f.ends_with(".m4a")).count();
    assert_eq!((made.len(), sound), (11, 2), "{made:?}");
    assert_eq!((sent(&run), count(&run, "transcripts")), (3, 3));
    run.send(ESC);
    run.shows("Choose files, or drop them here");
    choose_again(&mut run, &films);
    run.shows("You have all 3 already");
    run.send(ENTER);
    run.shows("─ Made ─");
    assert_eq!((sent(&run), files(&run)), (3, made));
    run.send("\x03");
    run.ends();
}

/// Its files, its folder and its transcript, and it's found by it.
#[test]
fn what_is_joined_can_be_called_something_else() {
    let mut run = run("transcribe_with = elevenlabs\n");
    let films = three(&run);
    join_both(&mut run, &films, false);
    run.send(ENTER);
    agree(&mut run, "about $0.09");
    run.shows("All of it is kept.");
    let was = home_of(&run, "Joined");
    run.send("i");
    run.shows("Made from 2 files");
    run.send("r");
    for _ in 0.."Beach day".len() {
        run.send("\x7f");
    }
    run.send("Summer / 2026");
    run.send(ENTER);
    run.shows("Renamed.");
    run.shows("Summer / 2026");
    let now = home_of(&run, "Joined");
    assert!(!was.exists() && now.join("Summer - 2026.mp4").exists());
    let when = |p: &Path| {
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        name[name.rfind('(').unwrap()..].to_string()
    };
    assert_eq!(when(&was), when(&now));
    run.send(ESC);
    run.shows("─ Made ─");
    run.send(ESC);
    run.shows("Choose files, or drop them here");
    run.send("h");
    run.shows("3 transcripts");
    run.shows("Summer / 2026");
    run.send("/");
    run.send("summer");
    run.shows("1 transcript mentions");
    run.send("\x03");
    run.ends();
}

#[test]
fn stopping_keeps_what_is_ready() {
    let mut run = run("transcribe_with = elevenlabs\n");
    std::fs::write(run.home.path().join("slow-second"), "").unwrap();
    let films = three(&run);
    choose_all(&mut run, &films);
    run.shows("From each file");
    run.send(ENTER);
    agree(&mut run, "about $0.13");
    run.shows("carries on even if you stop.");
    run.until("the second", |run, _| {
        run.home.path().join("sending").exists()
    });
    run.send(ESC);
    run.shows("Stopped. What was ready is kept.");
    run.shows("Beach day 1");
    run.shows_no("Beach day 2");
    assert_eq!((count(&run, "transcripts"), listed(&run)), (1, 1));
    // With what was paid for beside it.
    assert_eq!(files(&run).len(), 3);
    run.send("\x03");
    run.ends();
}

fn sent(run: &Run) -> usize {
    read(run, "curl-args").lines().count()
}

/// Agree to a price that's on the screen.
fn agree(run: &mut Run, price: &str) {
    run.shows(price);
    run.wait(AGREE);
    run.send(ENTER);
}

/// All in one was stopped after the first, which is kept and isn't paid for
/// again.
#[test]
fn going_on_after_stopping_pays_only_for_the_rest() {
    let mut run = run("transcribe_with = elevenlabs\nmake_joined_video = transcript\n");
    let slow = run.home.path().join("slow-second");
    std::fs::write(&slow, "").unwrap();
    let films = three(&run);
    join_both(&mut run, &films, false);
    run.send(ENTER);
    agree(&mut run, "about $0.09");
    run.until("the second", |run, _| {
        run.home.path().join("sending").exists()
    });
    run.send(ESC);
    run.shows("Stopped. The words of 1 are kept, and won't be made again.");
    std::fs::remove_file(&slow).unwrap();
    run.send(ENTER);
    agree(&mut run, "14:02, about $0.05");
    run.shows("All of it is kept.");
    run.shows("14 words");
    // One, the one that was stopped, and that one again.
    assert_eq!((sent(&run), count(&run, "transcripts")), (3, 3));
    // What came of both is there, though the first was from before.
    let made = files(&run);
    for file in [
        "Joined/Beach day/Transcript (ElevenLabs), Beach day 2.json",
        "Joined/Beach day/Subtitles (ElevenLabs).srt",
        "Joined/Beach day/Transcript (ElevenLabs).txt",
    ] {
        assert!(made.iter().any(|f| f == file), "{file} in {made:?}");
    }
    let first = "Transcript (ElevenLabs), Beach day 1.json";
    assert!(made.iter().any(|f| f.ends_with(first)), "{made:?}");
    run.send("\x03");
    run.ends();
}

/// It can only be told for certain once its sound's been got ready.
#[test]
fn one_that_is_longer_than_its_price_was_for_is_not_sent() {
    let mut run = run("transcribe_with = elevenlabs\n");
    std::fs::write(run.home.path().join("really-long"), "").unwrap();
    let film = run.home.path().join("Beach day.mp4");
    std::fs::write(&film, "a film").unwrap();
    run.paste(film.to_str().unwrap());
    run.send(ENTER);
    run.shows("What do you want?");
    run.send(ENTER);
    agree(&mut run, "14:02, about $0.05");
    run.shows("It's 20:20 long, not the 14:02 its price was for");
    assert_eq!(sent(&run), 0);
    // It's known now, so the price is right.
    run.send(ENTER);
    agree(&mut run, "20:20, about $0.07");
    run.shows("Elinor: Running.");
    assert_eq!(sent(&run), 1);
    run.send("\x03");
    run.ends();
}

/// What was agreed was for so long. If how long it is can't be told, it could
/// be any length, and so any price.
#[test]
fn one_that_cannot_be_measured_is_not_sent() {
    let mut run = run("transcribe_with = elevenlabs\n");
    std::fs::write(run.home.path().join("no-telling"), "").unwrap();
    let film = run.home.path().join("Beach day.mp4");
    std::fs::write(&film, "a film").unwrap();
    run.paste(film.to_str().unwrap());
    run.send(ENTER);
    run.shows("What do you want?");
    run.send(ENTER);
    agree(&mut run, "14:02, about $0.05");
    run.shows("so it wasn't sent to ElevenLabs.");
    run.send(ESC);
    run.home_again();
    run.go("https://youtu.be/nocaptions_");
    agree(&mut run, "under $0.01");
    run.shows("so it wasn't sent to ElevenLabs.");
    assert_eq!(sent(&run), 0);
    // It can be again, so it is.
    std::fs::remove_file(run.home.path().join("no-telling")).unwrap();
    run.go("https://youtu.be/nocaptions_");
    agree(&mut run, "under $0.01");
    run.shows("Elinor: Running.");
    assert_eq!(sent(&run), 1);
    run.send("\x03");
    run.ends();
}

/// They were paid for, so they're there to copy, and one key doesn't lose them.
#[test]
fn with_history_off_words_are_not_lost_by_one_key() {
    // Without the text file, which would keep them.
    let mut run = run_keeping(
        "transcribe_with = elevenlabs\nmake_joined_video = transcript\nsave_text = off\n",
        "2",
    );
    let films = three(&run);
    // The second is refused.
    std::fs::write(run.home.path().join("slow-second"), "").unwrap();
    join_both(&mut run, &films, false);
    run.send(ENTER);
    agree(&mut run, "about $0.09");
    run.shows("History is off, so the words are only here");
    run.until("the second", |run, _| {
        run.home.path().join("sending").exists()
    });
    // Twice at once, as when it doesn't seem to have worked.
    run.send(ESC);
    run.wait(Duration::from_millis(150));
    run.send(ESC);
    run.shows("─ Made ─");
    run.shows("Beach day 1");
    run.shows("History is off, so the words are only here until you go back.");
    run.wait(AGREE);
    run.send(ESC);
    run.shows("so these words go when you leave.");
    run.send(ENTER);
    run.shows("Elinor: Running.");
    run.send(ESC);
    run.shows("─ Made ─");
    run.wait(AGREE);
    run.send(ESC);
    run.shows("so these words go when you leave.");
    run.wait(AGREE);
    run.send(ESC);
    run.shows("Choose files, or drop them here");
    run.send("\x03");
    run.ends();
}

/// Two videos, on to what's wanted from each.
fn keep_separate(run: &mut Run) {
    run.shows("Your 2 videos");
    run.down_to("○  Keep them separate");
    run.send(" ");
    run.shows("●  Keep them separate");
    run.send(ENTER);
    run.shows("From each video  kept separate");
}

/// Another program has History for a while. What's made waits for it, and isn't
/// paid for again.
#[test]
fn words_that_cannot_be_saved_yet_are_saved_when_they_can_be() {
    let mut run = run("transcribe_with = elevenlabs\n");
    let film = |name: &str| {
        let film = run.home.path().join(name);
        std::fs::write(&film, name).unwrap();
        film.to_str().unwrap().to_string()
    };
    let films = format!(
        "'{}' '{}'",
        film("Beach day 1.mp4"),
        film("Beach day 2.mp4")
    );
    run.paste(&films);
    run.send(ENTER);
    keep_separate(&mut run);
    let other = Connection::open(app(&run).join("transclip.db")).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    run.send(ENTER);
    agree(&mut run, "about $0.09");
    run.shows("Not all the words are in History yet.");
    assert_eq!(sent(&run), 2);
    other.execute_batch("COMMIT").unwrap();
    // By itself, without a key.
    run.shows("All of it is kept.");
    assert_eq!(count(&run, "transcripts"), 2);
    run.send("\x03");
    run.ends();
}

/// The same film under two names is one film.
#[test]
fn the_same_film_twice_is_sent_once() {
    let mut run = run("transcribe_with = elevenlabs\nmake_joined_video = transcript video\n");
    let film = |name: &str| {
        let film = run.home.path().join(name);
        std::fs::write(&film, "the same.mp4").unwrap();
        film.to_str().unwrap().to_string()
    };
    let films = format!("'{}' '{}'", film("Beach day.mp4"), film("Copy of it.mp4"));
    run.paste(&films);
    run.send(ENTER);
    run.shows("Your 2 videos");
    run.send("a");
    run.shows("Beach day, then Copy of it");
    run.send(ENTER);
    run.shows("From the joined video");
    run.send(ENTER);
    agree(&mut run, "14:02, about $0.05");
    run.shows("All of it is kept.");
    // Said twice in the one of both, as it's there twice.
    run.shows("14 words");
    assert_eq!((sent(&run), count(&run, "transcripts")), (1, 2));
    run.send("\x03");
    run.ends();
}

/// What Transclip kept from a link is still that when its file is chosen.
#[test]
fn a_file_kept_from_a_link_keeps_its_link() {
    let mut run = run("get = audio\ntranscribe_with = elevenlabs\n");
    run.go(QUICK);
    run.shows("Audio kept, ");
    run.send(ESC);
    run.home_again();
    let kept = run
        .home
        .path()
        .join("Transclip/Audio/YouTube/A quick video.opus");
    run.paste(kept.to_str().unwrap());
    run.send(ENTER);
    run.shows("What do you want?");
    run.send(ENTER);
    agree(&mut run, "about $0.04");
    run.shows("Elinor: Running.");
    // It's the link's, and not a file of theirs.
    assert_eq!((listed(&run), files(&run).len()), (1, 1));
    run.send("i");
    run.shows("YouTube");
    run.shows("ElevenLabs");
    run.send("\x03");
    run.ends();
}

/// The first there's ever been, added from the page it's then on.
#[test]
fn the_first_file_is_there_at_once() {
    let mut run = run("make_from_each = audio\n");
    let film = run.home.path().join("Beach day.mp4");
    std::fs::write(&film, "a film").unwrap();
    run.send("v");
    run.shows("Nothing yet.");
    run.send("a");
    run.shows("─ Choose files");
    run.paste(film.to_str().unwrap());
    run.shows("What do you want?");
    run.send(ENTER);
    run.shows("─ Made ─");
    run.wait(AGREE);
    run.send(ESC);
    run.shows("Type / to search 1 video");
    run.shows("Beach day");
    run.send("\x03");
    run.ends();
}

/// Only the list is cleared, and it stays so until it's put back. What was in it
/// is still there, on its own page and in Videos.
#[test]
fn my_files_is_cleared_and_put_back() {
    let mut run = run("make_from_each = audio\n");
    let film = run.home.path().join("Beach day.mp4");
    std::fs::write(&film, "a film").unwrap();
    run.send(TAB);
    run.shows("Choose files, or drop them here");
    let add = |run: &mut Run, file: &Path| {
        run.paste(file.to_str().unwrap());
        run.send(ENTER);
        run.shows("What do you want?");
        run.send(ENTER);
        run.shows("─ Made ─");
        run.wait(AGREE);
        run.send(ESC);
        run.shows("Choose files, or drop them here");
    };
    add(&mut run, &film);
    run.shows("─ Recent files ─");
    run.shows("C  Clear");
    run.shows("Beach day");
    run.send("c");
    run.shows("Cleared. No files were deleted. U puts the list back.");
    run.shows_no("Recent files");
    run.send("u");
    run.shows("The list is back.");
    run.shows("Beach day");
    run.send("c");
    run.shows("Cleared. ");
    run.send(ESC);
    run.ends();
    // The next time too, until there's something new.
    run.begin(&[], &[]);
    run.home_again();
    run.send(TAB);
    run.shows("Choose files, or drop them here");
    run.shows_no("Recent files");
    run.send("u");
    run.shows("The list is back.");
    run.shows("Beach day");
    run.send("c");
    run.shows("Cleared. ");
    run.shows_no("Recent files");
    run.send("v");
    run.shows("Type / to search 1 video");
    run.shows("Beach day");
    run.send(ESC);
    run.shows("Choose files, or drop them here");
    let walk = run.home.path().join("Walk home.mp4");
    std::fs::write(&walk, "another film").unwrap();
    add(&mut run, &walk);
    run.shows("─ Recent files ─");
    run.shows("Walk home");
    run.shows_no("Beach day");
    // One that was cleared is back once it's used again.
    add(&mut run, &film);
    run.shows("Beach day");
    run.shows("Walk home");
    assert!(film.exists() && walk.exists());
    run.send("\x03");
    run.ends();
}

/// From a transcript to all there is of its video, and back again.
#[test]
fn info_goes_to_its_own_page_and_back() {
    let mut run = run("");
    run.go(QUICK);
    run.shows("Hello there.");
    run.send("i");
    run.shows("Its own captions");
    run.shows("+ Get its audio");
    // Opened from there, i goes back there.
    run.send(ENTER);
    run.shows("From your history");
    run.send("i");
    run.shows("+ Get its audio");
    run.send(DOWN);
    run.send(DOWN);
    run.send(ENTER);
    run.shows("Audio kept, ");
    assert_eq!(files(&run), ["Audio/YouTube/A quick video.opus"]);
    run.send(ESC);
    run.shows("Hello there.");
    run.send(ESC);
    run.home_again();
    // The same from History. With nothing left there, it's back at the front.
    run.send("h");
    run.shows("1 transcript");
    run.send("i");
    run.shows("A quick video.opus");
    run.send(DEL);
    run.shows("In the bin until ");
    run.shows_no("Its own captions");
    run.shows("+ Transcribe it (Parakeet)");
    run.send(ESC);
    run.shows("No transcripts yet.");
    // Tab goes across the library, and round to where it began.
    run.send(TAB);
    run.shows("Type / to search 1 recording");
    run.shows("A quick video");
    run.send(TAB);
    run.shows("Nothing yet.");
    run.send(TAB);
    run.shows("goes for good after");
    run.send(TAB);
    run.shows("No transcripts yet.");
    run.send(ESC);
    run.home_again();
    run.send("\x03");
    run.ends();
}

/// The map goes anywhere, and is there again on the way back.
#[test]
fn the_map_goes_anywhere_and_back() {
    let mut run = run("");
    run.send("?");
    run.shows("On this page");
    run.send("?");
    run.shows("┄┄┄┄┄┄");
    run.shows("Paste a link, for its words, its audio or both.");
    run.send(RIGHT);
    run.shows("Videos and recordings on ");
    run.send(DOWN);
    run.shows("One, or as many as you like.");
    run.send(ENTER);
    run.shows("─ Choose files");
    run.send(ESC);
    run.shows("One, or as many as you like.");
    run.send(DOWN);
    run.send(DOWN);
    run.shows("Videos you've kept or joined");
    run.send(ENTER);
    run.shows("Nothing yet.");
    run.send(ESC);
    run.shows("┄┄┄┄┄┄");
    run.send(ESC);
    run.home_again();
    // It opens from the library too, where it was.
    run.send("b");
    run.shows("Nothing in the bin.");
    run.send("?");
    run.shows("On the bin");
    run.send("?");
    run.shows("What you've deleted, to put back.");
    run.send(ESC);
    run.home_again();
    run.send("\x03");
    run.ends();
}

/// What's been kept can be joined, and the words of what's joined are put
/// together from those of its files.
#[test]
fn what_is_kept_can_be_joined_and_its_words_put_together() {
    let mut run = run("transcribe_with = elevenlabs\nmake_joined_video = video\n");
    let films = three(&run);
    choose_all(&mut run, &films);
    run.shows("From each file");
    run.send(ENTER);
    agree(&mut run, "about $0.13");
    run.shows("All of it is kept.");
    run.send(ESC);
    run.shows("Choose files, or drop them here");
    // Theirs are listed by themselves, and chosen from there.
    run.send("v");
    run.shows("Beach day 1");
    run.shows("Beach day 2");
    run.send(" ");
    run.send(DOWN);
    run.send(" ");
    run.shows("Use these 2");
    run.send(ENTER);
    // The newest is first here.
    run.shows("Your 2 videos");
    run.send(" ");
    run.shows("Beach day 2 is first.");
    run.send(DOWN);
    run.send(" ");
    run.shows("Beach day 2, then Beach day 1");
    run.send(ENTER);
    run.shows("From the joined video");
    run.send(ENTER);
    run.shows("All of it is kept.");
    let joined = |f: &&String| f.starts_with("Joined/");
    assert_eq!(files(&run).iter().filter(joined).count(), 1);
    assert_eq!(count(&run, "transcripts"), 3);
    run.send("i");
    run.shows("Made from 2 files");
    run.shows("+ Put its files' words together");
    run.send(ENTER);
    run.shows("Put together.");
    run.shows("From its 2 files");
    assert_eq!(count(&run, "transcripts"), 4);
    // Each file it's from is a press away, and says what it's part of.
    run.send("\x1b[F");
    run.send(ENTER);
    run.shows("Joined into");
    run.send(ESC);
    run.shows("Made from 2 files");
    // None of this was paid for again.
    assert_eq!(sent(&run), 3);
    run.send("\x03");
    run.ends();
}

/// Nothing more is paid for, but what's free is still made.
#[test]
fn one_that_is_refused_sends_no_more() {
    let mut run = run("transcribe_with = elevenlabs\n");
    std::fs::write(run.home.path().join("no-credit"), "").unwrap();
    let films = three(&run);
    join_both(&mut run, &films, false);
    run.send(ENTER);
    agree(&mut run, "about $0.09");
    run.shows("The rest is kept.");
    run.shows("enough credit left");
    assert_eq!(sent(&run), 1);
    assert_eq!(files(&run), ["Joined/Beach day/Beach day.mp4"]);
    assert_eq!(count(&run, "transcripts"), 0);
    run.send(ESC);
    run.shows("Choose files, or drop them here");
    // Each by itself, those after it say why they weren't sent.
    std::fs::remove_file(run.home.path().join("curl-args")).unwrap();
    std::fs::write(films.join("Walk home.m4a"), "Walk home.m4a").unwrap();
    choose_again(&mut run, &films);
    run.shows("From each file");
    run.send(ENTER);
    agree(&mut run, "about $0.13");
    run.shows("It wasn't sent, as the one before it went wrong.");
    assert_eq!((sent(&run), count(&run, "transcripts")), (1, 0));
    run.send("\x03");
    run.ends();
}

/// The key's added on the way, the price is said, and only then is it sent.
#[test]
fn elevenlabs_transcribes_a_file_once_the_price_is_agreed() {
    use std::os::unix::fs::PermissionsExt;
    let mut run = run("");
    let film = run.home.path().join("Beach day.mp4");
    std::fs::write(&film, "a film").unwrap();
    run.paste(film.to_str().unwrap());
    run.send(ENTER);
    run.shows("What do you want?");
    run.send("m");
    run.shows("─ Transcribe with ─");
    run.shows("Needs a key from ElevenLabs");
    run.send("2");
    run.shows("─ Add ElevenLabs ─");
    run.paste(KEY);
    run.shows("•••••");
    run.send(ENTER);
    run.shows("Main language");
    run.send(ENTER);
    run.shows("ElevenLabs costs money.");
    let kept = std::fs::metadata(app(&run).join("elevenlabs-key")).unwrap();
    assert_eq!(kept.permissions().mode() & 0o777, 0o600);
    run.send(ENTER);
    run.shows("about $0.05");
    run.shows("The audio is sent to ElevenLabs.");
    assert_eq!(read(&run, "curl-args"), "", "sent before it was agreed");
    run.wait(Duration::from_millis(900));
    run.send(ENTER);
    run.shows("Elinor: Running.");
    run.shows("Speaker 1: Is it on?");
    run.shows("Transcribed by ElevenLabs (Scribe v3)");
    // Any program can see what another was started with.
    assert!(!read(&run, "curl-args").contains(KEY));
    let told = read(&run, "curl-told");
    assert!(told.contains(KEY) && told.contains("model_id=scribe_v3"));
    assert!(!told.contains("Beach"), "its name was sent: {told}");
    let options = std::fs::read_to_string(app(&run).join("options")).unwrap();
    assert!(options.contains("transcribe_with = elevenlabs") && !options.contains(KEY));
    run.send(ESC);
    run.home_again();
    run.send("h");
    // Its own words, as the front page names the film too.
    run.shows("Type / to search 1 transcript ");
    run.send(ENTER);
    run.shows("Transcribed by ElevenLabs (Scribe v3)");
    run.send("\x03");
    run.ends();
}

/// The same from Options, where adding the key chooses it as well. It's still
/// chosen after that, and next time.
#[test]
fn a_key_added_in_options_is_used_from_then_on() {
    let mut run = run("");
    run.option("Transcribing", "ElevenLabs settings");
    run.send(ENTER);
    run.shows("─ Add ElevenLabs ─");
    run.paste(KEY);
    run.send(ENTER);
    run.shows("Main language");
    run.send(ENTER);
    run.shows("─ Options  Transcribing ─");
    run.shows("Scribe v3");
    run.leave_options();
    let chosen = |run: &Run| {
        let kept = std::fs::read_to_string(app(run).join("options")).unwrap();
        kept.contains("transcribe_with = elevenlabs")
    };
    assert!(chosen(&run));
    // Nothing done since has put it back.
    run.send("a");
    run.shows("Nothing yet.");
    run.send(ESC);
    run.home_again();
    run.option("Transcribing", "ElevenLabs settings");
    run.leave_options();
    run.send("\x03");
    run.ends();
    assert!(chosen(&run));
}

/// The key's on a row of its own, to replace or take away. It's never shown, and
/// the old one stays until there's another.
#[test]
fn the_key_can_be_replaced_or_removed_from_its_own_row() {
    const ANOTHER: &str = "sk_another9876543210zyxwvutsrq";
    let mut run = run("transcribe_with = elevenlabs\n");
    let key = app(&run).join("elevenlabs-key");
    let kept = || std::fs::read_to_string(&key).unwrap_or_default();
    run.option("Transcribing", "ElevenLabs settings");
    run.send(ENTER);
    run.shows("API key");
    run.shows("Added");
    run.send(ENTER);
    run.shows("─ Your API key ─");
    run.shows("Replace it");
    run.shows("Remove it");
    run.send(ENTER);
    run.shows("─ Replace your API key ─");
    // Gone back from, or not a key, it's as it was.
    run.send(ESC);
    run.shows("─ Your API key ─");
    run.send(ENTER);
    run.shows("─ Replace your API key ─");
    run.paste("hello");
    run.send(ENTER);
    run.shows("That doesn't look like a key.");
    assert_eq!(kept(), KEY);
    run.paste(ANOTHER);
    run.shows("•••••");
    run.send(ENTER);
    run.shows("Your new key is in use from now on.");
    assert_eq!(kept(), ANOTHER);
    // Asked twice before it's taken away.
    run.send(ENTER);
    run.shows("─ Your API key ─");
    run.send(DOWN);
    run.wait(AGREE);
    run.send(ENTER);
    run.shows("Press Return again to take it off");
    assert_eq!(kept(), ANOTHER);
    run.wait(AGREE);
    run.send(ENTER);
    run.shows("Not set up");
    assert!(!key.exists());
    let written = String::from_utf8_lossy(&run.written).into_owned();
    assert!(!written.contains(KEY) && !written.contains(ANOTHER));
    run.send(ENTER);
    run.shows("─ Add ElevenLabs ─");
    run.send(ESC);
    run.shows("Not set up");
    run.leave_options();
    let options = std::fs::read_to_string(app(&run).join("options")).unwrap();
    assert!(options.contains("transcribe_with = parakeet"), "{options}");
    run.send("\x03");
    run.ends();
}

/// A link's own words are free, so they come first. With none, it asks.
#[test]
fn elevenlabs_is_asked_only_when_a_link_has_no_words_of_its_own() {
    let mut run = run("transcribe_with = elevenlabs\n");
    run.go(QUICK);
    run.shows("Hello there.");
    run.send(ESC);
    run.home_again();
    run.go("https://youtu.be/nocaptions_");
    run.shows("under $0.01");
    run.send(ESC);
    run.home_again();
    assert_eq!(read(&run, "curl-args"), "");
    run.go("https://youtu.be/nocaptions_");
    run.shows("under $0.01");
    run.wait(Duration::from_millis(900));
    run.send(ENTER);
    run.shows("Elinor: Running.");
    run.send("\x03");
    run.ends();
    assert_eq!(read(&run, "curl-args").lines().count(), 1);
}

#[test]
fn elevenlabs_saying_no_is_said_plainly_and_nothing_is_kept() {
    let mut run = run("transcribe_with = elevenlabs\n");
    std::fs::write(run.home.path().join("no-credit"), "").unwrap();
    run.go("https://youtu.be/nocaptions_");
    run.shows("under $0.01");
    run.wait(Duration::from_millis(900));
    run.send(ENTER);
    run.shows("enough credit left");
    // It isn't tried again by itself.
    assert_eq!(read(&run, "curl-args").lines().count(), 1);
    run.send("\x03");
    run.ends();
}

/// It's copied and in History before anything more is downloaded, so leaving
/// then loses nothing.
#[test]
fn leaving_while_the_audio_downloads_keeps_the_transcript() {
    for key in [ESC, "\x03"] {
        let mut run = run("get = both\n");
        std::fs::write(run.home.path().join("slow-download"), "").unwrap();
        run.go(QUICK);
        run.shows("GETTING THE AUDIO");
        run.until("the download", |run, _| {
            run.home.path().join("downloading").exists()
        });
        let words: i64 = Connection::open(app(&run).join("transclip.db"))
            .unwrap()
            .query_row("SELECT count(*) FROM transcripts", [], |r| r.get(0))
            .unwrap();
        assert_eq!(words, 1);
        run.send(key);
        if key == ESC {
            run.shows("Stopped, so it wasn't kept.");
            run.shows("Hello there.");
            run.send("\x03");
        }
        run.ends();
        assert!(files(&run).is_empty());
    }
}

/// Both at once, as when it's held down: the second was for the page before.
#[test]
fn a_return_pressed_twice_never_pays() {
    let mut run = run("transcribe_with = elevenlabs\n");
    run.go("https://youtu.be/nocaptions_");
    run.shows("under $0.01");
    run.wait(Duration::from_millis(900));
    run.send("2");
    run.shows("just for this one");
    for _ in 0..5 {
        run.send(ENTER);
        run.wait(Duration::from_millis(60));
    }
    run.wait(Duration::from_millis(300));
    assert_eq!(read(&run, "curl-args"), "");
    // Held down, its first repeat comes well after it was pressed.
    run.send(ESC);
    run.shows("under $0.01");
    for page in ["2", ENTER] {
        run.wait(Duration::from_millis(700));
        if page == "2" {
            hold(&mut run);
            run.wait(Duration::from_millis(900));
            run.send(page);
            run.shows("just for this one");
        }
        hold(&mut run);
        assert_eq!(read(&run, "curl-args"), "");
    }
    run.wait(Duration::from_millis(900));
    run.send(ENTER);
    run.shows("Elinor: Running.");
    run.send("\x03");
    run.ends();
}

/// Return's repeats, as they come once it's been held for a while.
fn hold(run: &mut Run) {
    for _ in 0..12 {
        run.send(ENTER);
        run.wait(Duration::from_millis(40));
    }
}

/// Its price was for how long it was. One that's still being recorded can be
/// much longer by the time it's agreed to.
#[test]
fn a_file_that_grows_while_its_price_is_asked_is_not_sent() {
    let mut run = run("transcribe_with = elevenlabs\n");
    let film = run.home.path().join("Beach day.mp4");
    std::fs::write(&film, "a film").unwrap();
    run.paste(film.to_str().unwrap());
    run.send(ENTER);
    run.shows("What do you want?");
    run.send(ENTER);
    agree(&mut run, "14:02, about $0.05");
    run.shows("Elinor: Running.");
    run.send("i");
    run.shows("+ Transcribe it again (ElevenLabs)");
    run.send(DOWN);
    run.send(ENTER);
    run.shows("14:02, about $0.05");
    std::fs::write(&film, ".mp4 .mp4 .mp4 .mp4").unwrap();
    std::fs::write(run.home.path().join("really-long"), "").unwrap();
    agree(&mut run, "14:02, about $0.05");
    run.shows("It's 20:20 long, not the 14:02 its price was for");
    assert_eq!(sent(&run), 1);
    run.send("\x03");
    run.ends();
}

/// It was paid for, so all of it is there, and it's said where.
#[test]
fn an_answer_that_cannot_be_read_is_saved_as_it_came() {
    for odd in [
        r#"{"words":"these have moved","text":"Is it on?"}"#,
        r#"{"language_code":"en","words":[],"text":"Is it on?"}"#,
    ] {
        let mut run = run("transcribe_with = elevenlabs\nsave_original = off\n");
        std::fs::write(run.home.path().join("answer"), odd).unwrap();
        let film = run.home.path().join("Beach day.mp4");
        std::fs::write(&film, "a film").unwrap();
        run.paste(film.to_str().unwrap());
        run.send(ENTER);
        run.shows("What do you want?");
        run.send(ENTER);
        agree(&mut run, "about $0.05");
        run.shows("What you paid for isn't lost");
        assert_eq!(in_hand(&run), 0);
        let kept = "From my files/Beach day/Transcript (ElevenLabs).json";
        assert_eq!(files(&run), [kept]);
        let home = home_of(&run, "From my files");
        let all = std::fs::read(home.join("Transcript (ElevenLabs).json")).unwrap();
        assert_eq!(all, odd.as_bytes());
        run.send("\x03");
        run.ends();
    }
}

/// For a link as well, where nothing else is saved beside it.
#[test]
fn words_missing_from_a_link_are_said_and_saved() {
    let mut run = run("transcribe_with = elevenlabs\n");
    let missing = r#"{"language_code":"en","text":"Is it on? No, wait.","words":[
        {"text":"Is","type":"word","start":0.5,"end":0.7},
        {"text":" ","type":"spacing"},
        {"text":"it","type":"word","start":0.8,"end":0.9},
        {"text":" ","type":"spacing"},
        {"text":"on?","type":"word","start":0.9,"end":1.0}]}"#;
    std::fs::write(run.home.path().join("answer"), missing).unwrap();
    run.go("https://youtu.be/nocaptions_");
    agree(&mut run, "under $0.01");
    run.shows("Is it on?");
    run.shows("Some of ElevenLabs' words aren't in the transcript.");
    let made = files(&run);
    assert_eq!(made.len(), 1, "{made:?}");
    assert!(made[0].starts_with("Audio/YouTube/") && made[0].ends_with("(ElevenLabs).json"));
    let all = std::fs::read(run.home.path().join("Transclip").join(&made[0])).unwrap();
    assert_eq!(all, missing.as_bytes());
    run.send("\x03");
    run.ends();
    assert_eq!(in_hand(&run), 0);
}

/// Paying isn't the only way when they're only out of reach for now.
#[test]
fn captions_that_are_free_again_soon_are_mentioned_with_the_price() {
    let mut run = run("transcribe_with = elevenlabs\n");
    let cache = match cfg!(target_os = "macos") {
        true => run.home.path().join("Library/Caches"),
        false => run.home.path().to_path_buf(),
    };
    std::fs::create_dir_all(cache.join("transclip")).unwrap();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let until = now.unwrap().as_secs() + 20 * 60;
    let note = cache.join("transclip/captions-paused-until");
    std::fs::write(note, until.to_string()).unwrap();
    run.go(QUICK);
    run.shows("under $0.01");
    run.shows("YouTube is refusing captions just now.");
    run.shows("they're free");
    run.shows("20 min.");
    run.send("\x03");
    run.ends();
}

/// The local model, in Options, is for files of your own too. It says there
/// that ElevenLabs isn't used, though it's chosen.
#[test]
fn this_computer_means_no_elevenlabs() {
    let mut run = run("transcribe_with = elevenlabs\nwords_from = here\n");
    let film = run.home.path().join("Beach day.mp4");
    std::fs::write(&film, "a film").unwrap();
    run.paste(film.to_str().unwrap());
    run.send(ENTER);
    run.shows("What do you want?");
    run.shows("It takes about ");
    run.shows_no("costs money");
    run.send("?");
    run.shows("it's Parakeet now");
    run.send(ESC);
    run.shows("What do you want?");
    // Back to where it was dropped.
    run.send(ESC);
    run.home_again();
    run.option("Transcribing", "If there are no captions, use");
    run.shows("Not used just now");
    // Nor is it offered for one that's there already.
    run.down_to("ElevenLabs settings");
    run.send(UP);
    run.send(UP);
    run.shows("▌ Use captions first");
    run.send(RIGHT);
    run.shows("quicker and free");
    run.leave_options();
    run.go(QUICK);
    run.shows("Hello there.");
    run.send(ESC);
    run.home_again();
    run.go(QUICK);
    run.shows("You already have this one:");
    run.shows("Again, with ElevenLabs");
    run.send(ESC);
    // The link's still in the box.
    run.shows_no("You already have this one:");
    run.send(ESC);
    run.home_again();
    run.option("Transcribing", "Use captions first");
    run.send(RIGHT);
    run.shows("Off: everything");
    run.leave_options();
    run.go(QUICK);
    run.shows("You already have this one:");
    run.shows_no("ElevenLabs");
    run.send("\x03");
    run.ends();
}

/// Its page says it's cleared when Transclip is next opened, so changing how long
/// it keeps things, or putting every setting back, can be put right before then.
#[test]
fn the_bin_is_not_cleared_by_leaving_options() {
    let mut run = run("bin = 1 year\n");
    run.go(QUICK);
    run.shows("Hello there.");
    run.send(DEL);
    run.shows("In the bin until ");
    let db = Connection::open(app(&run).join("transclip.db")).unwrap();
    let old = "UPDATE bin SET deleted_at = '2026-01-15T10:00:00.000Z'";
    assert_eq!(db.execute(old, []).unwrap(), 1);
    run.option("What's kept", "Empty the bin after");
    run.send(ENTER);
    run.shows("Or until a date");
    run.send("r");
    run.shows("30");
    run.send(ESC);
    run.shows("30 days");
    run.leave_options();
    assert_eq!(count(&run, "bin"), 1);
    run.option("Start again", "Restore default settings");
    run.send(ENTER);
    run.wait(Duration::from_millis(200));
    run.leave_options();
    assert_eq!(count(&run, "bin"), 1);
    run.send("\x03");
    run.ends();
}

/// With History off, its own page wouldn't have them to go back to.
#[test]
fn words_made_again_are_not_lost_to_its_own_page() {
    let mut run = run_keeping("get = audio\ntranscribe_with = elevenlabs\n", "2");
    run.go(QUICK);
    run.shows("Audio kept, ");
    run.shows("+ Transcribe it (ElevenLabs)");
    run.send(UP);
    run.send(ENTER);
    agree(&mut run, "about $0.04");
    run.shows("Elinor: Running.");
    run.send("i");
    run.wait(Duration::from_millis(400));
    run.shows("Elinor: Running.");
    run.shows_no("Info");
    run.send("\x03");
    run.ends();
}

/// It's only there if its file is.
#[test]
fn audio_whose_file_has_gone_is_kept_again() {
    let mut run = run("get = audio\n");
    run.go(QUICK);
    run.shows("Audio kept, ");
    run.send(ESC);
    run.home_again();
    let kept = run
        .home
        .path()
        .join("Transclip/Audio/YouTube/A quick video.opus");
    std::fs::remove_file(&kept).unwrap();
    run.go(QUICK);
    run.shows("Audio kept, ");
    assert!(kept.exists());
    run.send("\x03");
    run.ends();
}

/// Only stopping is offered there, so that's all that q does.
#[test]
fn q_while_files_are_made_keeps_what_is_only_here() {
    let mut run = run_keeping(
        "transcribe_with = elevenlabs\nsave_text = off\nsave_original = off\nsave_subtitles = off\n",
        "2",
    );
    std::fs::write(run.home.path().join("slow-second"), "").unwrap();
    let films = three(&run);
    choose_all(&mut run, &films);
    run.shows("From each file");
    run.shows("History is off, so the words are only here");
    run.send(ENTER);
    agree(&mut run, "about $0.13");
    run.until("the second", |run, _| {
        run.home.path().join("sending").exists()
    });
    run.send("q");
    run.shows("─ Made ─");
    run.shows("Beach day 1");
    run.shows("only here until you go back.");
    run.send("\x03");
    run.ends();
}

/// What's chosen on one page doesn't put back what was chosen on another.
#[test]
fn choosing_files_leaves_how_history_is_sorted() {
    let mut run = run("");
    run.go(QUICK);
    run.shows("Hello there.");
    run.send(ESC);
    run.home_again();
    let films = three(&run);
    run.send("h");
    run.shows("1 transcript");
    run.send("s");
    run.shows("Most words");
    run.send(DOWN);
    run.send(DOWN);
    run.send(ENTER);
    run.shows("▼ words");
    let sorted = |run: &Run| {
        let options = std::fs::read_to_string(app(run).join("options")).unwrap();
        options.lines().any(|l| l == "history_sort = 2")
    };
    run.until("it's kept", |run, _| sorted(run));
    run.send(TAB);
    run.shows("Nothing yet.");
    run.send("a");
    run.shows("─ Choose files");
    run.paste(films.to_str().unwrap());
    run.shows("Beach day 1.mp4");
    run.send(ENTER);
    run.shows("What do you want?");
    let from = |run: &Run| {
        let options = std::fs::read_to_string(app(run).join("options")).unwrap();
        options.contains("files_from = ") && options.contains("Films")
    };
    run.until("where from is kept", |run, _| from(run));
    assert!(sorted(&run));
    run.send("\x03");
    run.ends();
}

// ---- What's paid for, whatever happens meanwhile ------------------------

/// In front of the one that answers: notes that it's all been sent (or not),
/// and waits to be told to go on. It's never left behind by a test.
const WAITS: &str = r#"#!/bin/sh
echo >> "$HOME/times"
if [ -e "$HOME/in-hand" ]; then
  cat > "$HOME/told-first"
  printf '  %% Total    %% Received %% Xferd\n' >&2
  printf '\r 45 5859k    0     0   45 2636k      0  2954k\r%3s 5859k    0     0' "$(cat "$HOME/in-hand")" >&2
  echo $PPID > "$HOME/sending-for"
  echo $$ > "$HOME/sending"
  while [ ! -e "$HOME/go" ]; do [ -d "$HOME" ] || exit 1; sleep 0.05; done
  if [ -e "$HOME/cut" ]; then printf '000 5859 56'; exit 56; fi
  exec "$(dirname "$0")/curl-answers" "$@" < "$HOME/told-first"
fi
exec "$(dirname "$0")/curl-answers" "$@"
"#;

/// A film that's been sent, or is so far gone (out of 100).
fn film_sent(history: &str, options: &str, gone: &str) -> Run {
    let mut run = run_keeping(&format!("transcribe_with = elevenlabs\n{options}"), history);
    let bin = run.bin.path();
    std::fs::rename(bin.join("curl"), bin.join("curl-answers")).unwrap();
    common::stand_in(bin, "curl", WAITS);
    let awake = "#!/bin/sh\necho \"$*\" >> \"$HOME/awake\"\n";
    common::stand_in(bin, "caffeinate", awake);
    std::fs::write(run.home.path().join("in-hand"), gone).unwrap();
    std::fs::write(run.home.path().join("Beach day.mp4"), "a film").unwrap();
    ask_for_the_film(&mut run);
    run.wait(AGREE);
    run.send(ENTER);
    run.until("it being sent", |run, _| !read(run, "sending").is_empty());
    // A Mac doesn't go to sleep by itself until it's done.
    if cfg!(target_os = "macos") {
        let sending = read(&run, "sending-for");
        let until = format!("-i -w {}", sending.trim());
        run.until("it kept awake", |run, _| read(run, "awake").trim() == until);
    }
    run
}

fn ask_for_the_film(run: &mut Run) {
    let film = run.home.path().join("Beach day.mp4");
    run.paste(film.to_str().unwrap());
    run.send(ENTER);
    run.shows("What do you want?");
    run.send(ENTER);
    run.until("the price", |_, now| {
        now.contains("The audio is sent to ElevenLabs.") || now.contains("from before")
    });
}

/// How often it's been paid for.
fn times_sent(run: &Run) -> usize {
    read(run, "times").lines().count()
}

fn still_running(run: &Run) -> bool {
    common::running(read(run, "sending").trim().parse().unwrap())
}

/// Let it answer, and wait for it to be done.
fn let_it_answer(run: &Run) {
    std::fs::write(run.home.path().join("go"), "").unwrap();
    let since = std::time::Instant::now();
    while still_running(run) {
        assert!(since.elapsed() < Duration::from_secs(20), "it never ended");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// What's kept of those that are paid for and not saved.
fn in_hand(run: &Run) -> usize {
    let all = std::fs::read_dir(app(run).join("paid")).into_iter();
    all.flatten()
        .filter(|f| f.as_ref().unwrap().path().is_dir())
        .count()
}

/// Whether the sound that was sent is still there.
fn sound_left(run: &Run) -> bool {
    let all = std::fs::read_dir(app(run).join("paid")).into_iter();
    all.flatten()
        .any(|f| f.unwrap().path().join("to-send.flac").exists())
}

/// Whatever ends Transclip once it's been sent, it's only paid for once, and is
/// there the next time.
#[test]
fn what_is_paid_for_is_saved_however_transclip_ends() {
    for how in ["q", "ctrl-c", "hang up", "power cut"] {
        let mut run = film_sent("1", "", "100");
        match how {
            "q" => run.send("q"),
            "ctrl-c" => run.send("\x03"),
            "hang up" => run.hang_up(),
            // Nothing's put back after that. What it wrote is read meanwhile, as
            // it can't finish ending on a Mac until it has been.
            _ => {
                run.program().kill().unwrap();
                while run.program().try_wait().unwrap().is_none() {
                    run.wait(Duration::from_millis(20));
                }
            }
        }
        let written = match how {
            "power cut" => String::new(),
            _ => run.ends().1,
        };
        if ["q", "ctrl-c"].contains(&how) {
            assert!(
                written.contains("ElevenLabs is still transcribing Beach day. It'll be saved when you next open Transclip."),
                "{written}"
            );
        }
        assert!(still_running(&run), "{how}: it was ended as well");
        // The key isn't among what's kept of it.
        for folder in std::fs::read_dir(app(&run).join("paid")).unwrap() {
            let folder = folder.unwrap().path();
            for file in std::fs::read_dir(folder).into_iter().flatten() {
                let kept = std::fs::read(file.unwrap().path()).unwrap();
                let kept = String::from_utf8_lossy(&kept).into_owned();
                assert!(!kept.contains(KEY));
            }
        }
        // Opened while it's still going: it's not done, and not sent again.
        run.begin(&[], &[]);
        run.home_again();
        ask_for_the_film(&mut run);
        run.shows(
            "ElevenLabs is still transcribing Beach day from before, so it wasn't sent again.",
        );
        run.send("\x03");
        run.ends();
        let_it_answer(&run);
        run.begin(&[], &[]);
        run.shows("ElevenLabs finished Beach day. It's in History.");
        run.send("h");
        // Its own words, as the front page names the film too.
        run.shows("Type / to search 1 transcript ");
        run.send(ENTER);
        run.shows("Elinor: Running.");
        run.shows("Transcribed by ElevenLabs (Scribe v3)");
        assert_eq!((times_sent(&run), in_hand(&run)), (1, 0), "{how}");
        let text = "From my files/Beach day/Transcript (ElevenLabs).txt";
        assert!(files(&run).iter().any(|f| f == text), "{:?}", files(&run));
        run.send("\x03");
        run.ends();
        // Once, and not each time it's opened.
        run.begin(&[], &[]);
        run.home_again();
        run.shows("Beach day");
        run.shows_no("ElevenLabs finished");
        run.send("\x03");
        run.ends();
    }
}

/// Gone back from, it's left to finish as well, and comes in by itself.
#[test]
fn what_is_paid_for_comes_in_on_the_front_page() {
    let mut run = film_sent("1", "", "100");
    run.send(ESC);
    run.shows("ElevenLabs is still transcribing Beach day, as it's paid for.");
    run.send(ESC);
    run.home_again();
    assert!(still_running(&run));
    let_it_answer(&run);
    run.shows("ElevenLabs finished Beach day. It's in History.");
    assert_eq!((times_sent(&run), in_hand(&run)), (1, 0));
    run.send("\x03");
    run.ends();
}

/// While the sound's still going, stopping means it isn't sent. A connection
/// that drops isn't that.
#[test]
fn what_has_not_all_gone_is_stopped_by_someone_but_not_by_a_hang_up() {
    for key in [ESC, "q"] {
        let mut run = film_sent("1", "", "45");
        run.send(key);
        if key == ESC {
            run.shows("What do you want?");
        } else {
            let (_, written) = run.ends();
            assert!(!written.contains("still transcribing"), "{written}");
        }
        let since = std::time::Instant::now();
        while still_running(&run) || in_hand(&run) > 0 {
            assert!(
                since.elapsed() < Duration::from_secs(10),
                "{key:?}: it went on"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        if key == ESC {
            run.send("\x03");
            run.ends();
        }
    }
    let mut run = film_sent("1", "", "45");
    run.hang_up();
    run.ends();
    assert!(still_running(&run));
    let_it_answer(&run);
    run.begin(&[], &[]);
    run.shows("ElevenLabs finished Beach day. It's in History.");
    assert_eq!(times_sent(&run), 1);
    run.send("\x03");
    run.ends();
}

/// Cut off once it's all gone, it can't be had back. That's said, and said
/// again before it's paid for twice, whether or not Transclip was there.
#[test]
fn what_was_cut_off_is_said_before_it_is_sent_again() {
    for there in [true, false] {
        let mut run = film_sent("1", "", "100");
        std::fs::write(run.home.path().join("cut"), "").unwrap();
        if there {
            let_it_answer(&run);
            run.shows("The connection to ElevenLabs was cut off.");
            run.send("\x03");
            run.ends();
        } else {
            run.hang_up();
            run.ends();
            let_it_answer(&run);
            run.begin(&[], &[]);
            run.shows("was cut off while it was transcribing Beach day");
            run.send("\x03");
            run.ends();
        }
        for left in ["cut", "go", "in-hand"] {
            std::fs::remove_file(run.home.path().join(left)).unwrap();
        }
        run.begin(&[], &[]);
        run.home_again();
        ask_for_the_film(&mut run);
        run.shows("That may have been charged for, so sending it again could");
        assert_eq!(times_sent(&run), 1, "sent by itself");
        // Agreed to, it goes, and isn't warned of any more.
        run.wait(AGREE);
        run.send(ENTER);
        run.shows("Elinor: Running.");
        run.send("\x03");
        run.ends();
        assert_eq!(times_sent(&run), 2);
        assert_eq!(in_hand(&run), 0);
    }
}

/// With History off it's saved as a file, as it would be nowhere.
#[test]
fn what_is_paid_for_is_a_file_with_history_off() {
    let mut run = film_sent("2", "", "100");
    run.hang_up();
    run.ends();
    let_it_answer(&run);
    run.begin(&[], &[]);
    run.shows("ElevenLabs finished Beach day. It's in ");
    let text = "From my files/Beach day/Transcript (ElevenLabs).txt";
    assert!(files(&run).iter().any(|f| f == text), "{:?}", files(&run));
    assert_eq!((times_sent(&run), in_hand(&run)), (1, 0));
    run.send("\x03");
    run.ends();
}

/// A link's is made from what was known of it, and one that says no is said.
#[test]
fn a_link_that_is_paid_for_is_saved_the_next_time() {
    for refused in [false, true] {
        let mut run = run("transcribe_with = elevenlabs\n");
        let bin = run.bin.path();
        std::fs::rename(bin.join("curl"), bin.join("curl-answers")).unwrap();
        common::stand_in(bin, "curl", WAITS);
        std::fs::write(run.home.path().join("in-hand"), "100").unwrap();
        run.go("https://youtu.be/nocaptions_");
        run.shows("under $0.01");
        run.wait(AGREE);
        run.send(ENTER);
        run.until("it being sent", |run, _| !read(run, "sending").is_empty());
        run.hang_up();
        run.ends();
        if refused {
            std::fs::write(run.home.path().join("no-credit"), "").unwrap();
        }
        let_it_answer(&run);
        run.begin(&[], &[]);
        if refused {
            run.shows("wasn't transcribed. There isn't enough credit left");
            assert_eq!(count(&run, "transcripts"), 0);
        } else {
            run.shows("It's in History.");
            assert_eq!(count(&run, "transcripts"), 1);
            run.go("https://youtu.be/nocaptions_");
            run.shows("Open the saved one");
            run.send(ENTER);
            run.shows("Elinor: Running.");
        }
        assert_eq!((times_sent(&run), in_hand(&run)), (1, 0));
        run.send("\x03");
        run.ends();
    }
}

/// Of several, the one that was sent is kept, and the rest aren't sent.
#[test]
fn one_of_several_that_was_sent_is_saved_and_the_rest_are_not_sent() {
    let mut run = run("transcribe_with = elevenlabs\n");
    let bin = run.bin.path();
    std::fs::rename(bin.join("curl"), bin.join("curl-answers")).unwrap();
    common::stand_in(bin, "curl", WAITS);
    std::fs::write(run.home.path().join("in-hand"), "100").unwrap();
    let films = three(&run);
    choose_all(&mut run, &films);
    run.shows("From each file");
    run.send(ENTER);
    agree(&mut run, "about $0.13");
    run.until("the first", |run, _| !read(run, "sending").is_empty());
    run.send("\x03");
    run.ends();
    let_it_answer(&run);
    run.begin(&[], &[]);
    run.shows("ElevenLabs finished Beach day 1. It's in History.");
    assert_eq!((times_sent(&run), in_hand(&run)), (1, 0));
    assert_eq!(count(&run, "transcripts"), 1);
    run.send("\x03");
    run.ends();
}

/// Nothing that's only for sending is left on the disk, though Transclip isn't
/// there to delete it.
#[test]
fn the_sound_is_gone_once_it_has_been_sent() {
    for (gone, key) in [("100", Some("q")), ("100", None), ("45", None)] {
        let mut run = film_sent("1", "", gone);
        match key {
            Some(key) => run.send(key),
            None => run.hang_up(),
        }
        run.ends();
        let_it_answer(&run);
        let since = std::time::Instant::now();
        while sound_left(&run) {
            assert!(since.elapsed() < Duration::from_secs(5), "{gone} {key:?}");
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(in_hand(&run), 1);
    }
}

/// Words that couldn't be read are only in the answer. If that can't be saved it
/// stays, though the rest is in History, until it can be.
#[test]
fn an_answer_with_words_of_its_own_stays_until_it_is_saved() {
    let missing = r#"{"language_code":"eng","text":"Is it on? Yes, it is.","words":[
{"text":"Is","type":"word","start":0.5,"end":0.7},{"text":" ","type":"spacing"},
{"text":"it","type":"word","start":0.8,"end":0.9},{"text":" ","type":"spacing"},
{"text":"on?","type":"word","start":0.9,"end":1.0}]}"#;
    for (link, history) in [(true, "1"), (false, "1"), (false, "2")] {
        let mut run = run_keeping("transcribe_with = elevenlabs\n", history);
        let home = run.home.path().to_path_buf();
        std::fs::write(home.join("answer"), missing).unwrap();
        // Nothing can be saved there.
        std::fs::write(home.join("Transclip"), "a file").unwrap();
        if link {
            run.go("https://youtu.be/nocaptions_");
            run.shows("under $0.01");
        } else {
            std::fs::write(home.join("Beach day.mp4"), "a film").unwrap();
            ask_for_the_film(&mut run);
        }
        run.wait(AGREE);
        run.send(ENTER);
        run.shows("Is it on?");
        run.send("\x03");
        run.ends();
        assert_eq!(in_hand(&run), 1, "{link} {history}: it's gone");
        std::fs::remove_file(home.join("Transclip")).unwrap();
        run.begin(&[], &[]);
        run.home_again();
        run.until("it saved", |run, _| in_hand(run) == 0);
        let all = files(&run);
        let saved = all.iter().find(|f| f.ends_with(".json"));
        let saved = home.join("Transclip").join(saved.expect("not saved"));
        // Its folder has when it was made in its name.
        if link {
            assert_eq!(std::fs::read(saved).unwrap(), missing.as_bytes());
        }
        if history == "1" {
            assert_eq!(count(&run, "transcripts"), 1);
        }
        run.send("\x03");
        run.ends();
    }
}
