//! What leaves this computer when ElevenLabs transcribes a file: every byte of
//! the request, as the real app sends it by the real ffmpeg and curl, to a
//! server here that stands in for theirs.
#![cfg(unix)]

mod common;

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use common::run::{ENTER, Run};

const KEY: &str = "sk_madeup0123456789abcdefghij";

/// Where a real program is, or None if it isn't here. Where this has to be
/// tried (rust-ci.yml says so), that's a failure and not something to pass over.
fn real(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut all = std::env::split_paths(&path).map(|folder| folder.join(program));
    let found = all.find(|file| file.is_file());
    let must = std::env::var_os("TRANSCLIP_TESTS_NEED_FFMPEG").is_some();
    assert!(found.is_some() || !must, "{program} isn't here");
    found
}

/// Answer so many requests as ElevenLabs would. Its port, and then every byte of
/// each of them.
fn theirs(requests: usize) -> (u16, std::thread::JoinHandle<Vec<Vec<u8>>>) {
    const ANSWER: &str = r#"{"language_code":"en","text":"Hello.","words":[
        {"text":"Hello.","type":"word","start":0.1,"end":0.4}]}"#;
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    let take_one = move |_| {
        let (mut stream, _) = server.accept().unwrap();
        let (mut all, mut some) = (Vec::new(), [0; 65536]);
        while !is_whole(&all) {
            let n = stream.read(&mut some).unwrap();
            assert!(n > 0, "it was cut off");
            all.extend_from_slice(&some[..n]);
        }
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            ANSWER.len()
        );
        stream.write_all((head + ANSWER).as_bytes()).unwrap();
        all
    };
    let all = move || (0..requests).map(take_one).collect();
    (port, std::thread::spawn(all))
}

/// Where the first of these is.
fn find(all: &[u8], what: &[u8]) -> Option<usize> {
    all.windows(what.len()).position(|w| w == what)
}

/// What comes before what's sent, a line each, and that.
fn head_and_body(request: &[u8]) -> Option<(Vec<String>, &[u8])> {
    let ends = find(request, b"\r\n\r\n")?;
    let head = String::from_utf8(request[..ends].to_vec()).unwrap();
    Some((
        head.lines().map(str::to_string).collect(),
        &request[ends + 4..],
    ))
}

fn is_whole(request: &[u8]) -> bool {
    head_and_body(request).is_some_and(|(head, body)| {
        let long = head
            .iter()
            .find_map(|l| l.strip_prefix("Content-Length: "))
            .expect("it says how long it is");
        body.len() >= long.parse::<usize>().unwrap()
    })
}

/// What a FLAC file has besides the sound: the kinds of its blocks, and what
/// it says of itself, each a "name=value".
fn besides_the_sound(flac: &[u8]) -> (Vec<u8>, Vec<String>) {
    let (mut kinds, mut says) = (Vec::new(), Vec::new());
    let mut rest = flac.strip_prefix(b"fLaC").expect("it's a FLAC file");
    loop {
        let (kind, last) = (rest[0] & 127, rest[0] & 128 != 0);
        let long = u32::from_be_bytes([0, rest[1], rest[2], rest[3]]) as usize;
        let mut block = &rest[4..4 + long];
        kinds.push(kind);
        // Room left for later has nothing in it.
        assert!(kind != 1 || block.iter().all(|b| *b == 0));
        if kind == 4 {
            let number = |from: &mut &[u8]| {
                let (n, after) = from.split_at(4);
                *from = after;
                u32::from_le_bytes(n.try_into().unwrap()) as usize
            };
            // What made it, and then how many more there are.
            let made_by = number(&mut block);
            says.push(String::from_utf8_lossy(&block[..made_by]).into_owned());
            block = &block[made_by..];
            for _ in 0..number(&mut block) {
                let long = number(&mut block);
                says.push(String::from_utf8_lossy(&block[..long]).into_owned());
                block = &block[long..];
            }
        }
        rest = &rest[4 + long..];
        if last {
            return (kinds, says);
        }
    }
}

/// Files as they come from a phone, a podcast and a disc, with something private
/// in every place that one can have it. What was put in them, and the files.
fn planted(folder: &Path, ffmpeg: &Path) -> (Vec<&'static str>, Vec<PathBuf>) {
    let does = |args: &[&str]| {
        let done = Command::new(ffmpeg)
            .current_dir(folder)
            .args(["-nostdin", "-v", "error", "-y"])
            .args(args)
            .status();
        assert!(done.unwrap().success(), "{args:?}");
    };
    let write = |name: &str, words: &str| std::fs::write(folder.join(name), words).unwrap();
    write(
        "captions.srt",
        "1\n00:00:00,000 --> 00:00:01,000\nPRIVATE-caption\n",
    );
    write(
        "chapters.txt",
        ";FFMETADATA1\n[CHAPTER]\nTIMEBASE=1/1\nSTART=0\nEND=1\ntitle=PRIVATE-chapter\n",
    );
    let tone = ["-f", "lavfi", "-i", "sine=d=2"];
    let picture = ["-f", "lavfi", "-i", "testsrc=s=64x64:d=2"];
    does(&[&picture[..], &["-frames:v", "1", "cover.png"]].concat());
    let phone = [
        &tone[..],
        &picture,
        &["-map", "0:a", "-map", "1:v", "-c:a", "aac"],
        &["-movflags", "use_metadata_tags"],
        &["-metadata", "title=PRIVATE-appointment"],
        &[
            "-metadata",
            "com.apple.quicktime.location.ISO6709=+51.4816-003.1791/PRIVATE-place",
        ],
        &["-metadata", "com.apple.quicktime.make=PRIVATE-maker"],
        &["-metadata", "com.apple.quicktime.model=PRIVATE-phone"],
        &[
            "-metadata",
            "com.apple.quicktime.creationdate=2026-12-30T14:05:00+0000 PRIVATE-when",
        ],
        &["-metadata", "com.apple.quicktime.author=PRIVATE-owner"],
        &["-metadata:s:a:0", "handler_name=PRIVATE-track"],
        &["PRIVATE-name on a phone.mov"],
    ];
    does(&phone.concat());
    let podcast = [
        &tone[..],
        &[
            "-i",
            "cover.png",
            "-map",
            "0:a",
            "-map",
            "1:v",
            "-c:v",
            "copy",
        ],
        &[
            "-metadata",
            "title=PRIVATE-episode",
            "-metadata",
            "artist=PRIVATE-host",
        ],
        &[
            "-metadata",
            "album=PRIVATE-show",
            "-metadata",
            "lyrics=PRIVATE-notes",
        ],
        &[
            "-metadata",
            "comment=https://play.site.com/a.mp3?token=PRIVATE-token",
        ],
        &["-metadata:s:v", "title=PRIVATE-cover"],
        &["PRIVATE-name of a podcast.mp3"],
    ];
    does(&podcast.concat());
    let film = [
        &tone[..],
        &["-i", "captions.srt", "-i", "chapters.txt"],
        &["-map", "0:a", "-map", "1:s", "-map_metadata", "2"],
        &[
            "-metadata",
            "title=PRIVATE-film",
            "-metadata",
            "description=PRIVATE-about",
        ],
        &["-metadata:s:a:0", "title=PRIVATE-commentary"],
        &[
            "-attach",
            "cover.png",
            "-metadata:s:t",
            "mimetype=image/png",
        ],
        &["-metadata:s:t", "filename=PRIVATE-attachment.png"],
        &["PRIVATE-name of a film.mkv"],
    ];
    does(&film.concat());
    let inside = vec![
        "PRIVATE-appointment",
        "PRIVATE-place",
        "PRIVATE-maker",
        "PRIVATE-phone",
        "PRIVATE-when",
        "PRIVATE-owner",
        "PRIVATE-track",
        "PRIVATE-episode",
        "PRIVATE-host",
        "PRIVATE-show",
        "PRIVATE-notes",
        "PRIVATE-token",
        "PRIVATE-cover",
        "PRIVATE-film",
        "PRIVATE-about",
        "PRIVATE-commentary",
        "PRIVATE-chapter",
        "PRIVATE-caption",
        "PRIVATE-attachment",
    ];
    let files = [
        "PRIVATE-name on a phone.mov",
        "PRIVATE-name of a podcast.mp3",
        "PRIVATE-name of a film.mkv",
    ];
    (inside, files.map(|name| folder.join(name)).into())
}

/// README says that only the audio and what was chosen for it are sent. This is
/// all of what's sent: what's in it that shouldn't be is looked for, and
/// anything at all besides what's expected is a failure too.
#[test]
fn only_the_sound_and_what_was_chosen_are_sent() {
    let (Some(ffmpeg), Some(ffprobe), Some(curl)) = (real("ffmpeg"), real("ffprobe"), real("curl"))
    else {
        return;
    };
    let mut run = Run::new();
    let folder = run.home.path().join("PRIVATE-folder");
    std::fs::create_dir(&folder).unwrap();
    let (private, files) = planted(&folder, &ffmpeg);
    let sources: Vec<u8> = files
        .iter()
        .flat_map(|f| std::fs::read(f).unwrap())
        .collect();
    for words in &private {
        assert!(
            find(&sources, words.as_bytes()).is_some(),
            "no {words} to leave out"
        );
    }
    // The real ones, but that curl asks the server here, for all that it would
    // have asked theirs for. Any other address becomes one that's found out
    // below, and it can't reach theirs whatever it's told.
    let (port, requests) = theirs(files.len());
    let stand_in = |name: &str, script: String| common::stand_in(run.bin.path(), name, &script);
    let as_it_is = |program: &Path| format!("#!/bin/sh\nexec '{}' \"$@\"\n", program.display());
    stand_in("ffmpeg", as_it_is(&ffmpeg));
    stand_in("ffprobe", as_it_is(&ffprobe));
    stand_in(
        "curl",
        format!(
            "#!/bin/sh\necho >> \"$HOME/times\"\n\
             sed -e 's|^url = \"https://api\\.elevenlabs\\.io/|url = \"http://127.0.0.1:{port}/|' \
             -e '/^url = \"http:/!s|^url.*|url = \"http://127.0.0.1:{port}/elsewhere\"|' | \
             '{}' \"$@\" --proto '=http' --noproxy '*'\n",
            curl.display()
        ),
    );
    let app = run.home.path().join(match cfg!(target_os = "macos") {
        true => "Library/Application Support/transclip",
        false => "transclip",
    });
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(app.join("elevenlabs-key"), KEY).unwrap();
    std::fs::write(app.join("options"), "transcribe_with = elevenlabs\n").unwrap();
    run.begin(&[], &[]);
    run.welcome("1");
    let dropped: Vec<String> = files.iter().map(|f| format!("'{}'", f.display())).collect();
    run.paste(&dropped.join(" "));
    run.send(ENTER);
    run.shows("3 transcripts, one for each");
    run.send(ENTER);
    run.shows("under $0.01");
    run.wait(Duration::from_millis(900));
    run.send(ENTER);
    run.shows("All of it is kept.");
    run.send("\x03");
    run.ends();
    // Nothing was sent besides these.
    let times = std::fs::read_to_string(run.home.path().join("times")).unwrap();
    assert_eq!(times.lines().count(), files.len());

    for request in requests.join().unwrap() {
        let was_sent = |words: &&&str| find(&request, words.as_bytes()).is_some();
        let sent: Vec<_> = private.iter().filter(was_sent).collect();
        assert!(sent.is_empty(), "these were sent: {sent:?}");
        // Such as in its name, or the folder it's in.
        assert!(find(&request, b"PRIVATE").is_none(), "its name was sent");
        let home = run.home.path().to_str().unwrap();
        assert!(
            find(&request, home.as_bytes()).is_none(),
            "where it is was sent"
        );
        let (head, body) = head_and_body(&request).unwrap();
        // Curl makes up what goes between the parts of the form.
        let between = head.last().unwrap().split_once("boundary=").unwrap().1;
        let made_up = between.strip_prefix(&"-".repeat(24)).unwrap();
        assert!(made_up.len() <= 22 && made_up.chars().all(|c| c.is_ascii_alphanumeric()));
        let expected = [
            "POST /v1/speech-to-text HTTP/1.1".to_string(),
            format!("Host: 127.0.0.1:{port}"),
            format!("User-Agent: Transclip/{}", env!("CARGO_PKG_VERSION")),
            "Accept: */*".to_string(),
            format!("xi-api-key: {KEY}"),
            format!("Content-Length: {}", body.len()),
            format!("Content-Type: multipart/form-data; boundary={between}"),
        ];
        assert_eq!(head, expected);
        // Each part of the form, as its lines and what's in it.
        let mark = format!("--{between}");
        let mut parts = Vec::new();
        let mut rest = body.strip_prefix(mark.as_bytes()).unwrap();
        while let Some(ends) = find(rest, format!("\r\n{mark}").as_bytes()) {
            let (part, after) = rest.split_at(ends);
            let (lines, is) = head_and_body(part.strip_prefix(b"\r\n").unwrap()).unwrap();
            parts.push((lines.join("; "), is.to_vec()));
            rest = &after[2 + mark.len()..];
        }
        assert_eq!(rest, b"--\r\n", "there's more after the form");
        let (file, chosen) = parts.split_last().unwrap();
        let field = |name: &str| format!("Content-Disposition: form-data; name=\"{name}\"");
        let chosen: Vec<_> = chosen
            .iter()
            .map(|(name, is)| (name.clone(), String::from_utf8(is.clone()).unwrap()))
            .collect();
        let expected = [
            ("model_id", "scribe_v3"),
            ("timestamps_granularity", "word"),
            ("diarize", "true"),
            ("no_verbatim", "true"),
            ("tag_audio_events", "false"),
            ("infer_speaker_names", "true"),
        ];
        assert_eq!(chosen, expected.map(|(name, is)| (field(name), is.into())));
        assert_eq!(
            file.0,
            field("file") + "; filename=\"audio.flac\"; Content-Type: audio/flac"
        );
        // And the file says nothing but which ffmpeg made it: no pictures, or
        // anything else that a FLAC can hold (kind 2 is a program's own, 5 a
        // disc's tracks, 6 a picture).
        let (kinds, says) = besides_the_sound(&file.1);
        assert!(kinds.iter().all(|k| [0, 1, 3, 4].contains(k)), "{kinds:?}");
        let version = says[0].strip_prefix("Lavf").unwrap();
        assert!(version.chars().all(|c| c.is_ascii_digit() || c == '.'));
        assert_eq!(says[1..], [format!("encoder={}", says[0])]);
    }
}
