//! Where an episode of a podcast can be watched. Only pages are offered,
//! never the address of a stream or a file, and nothing is downloaded but the
//! lists a stream is made of, to see that it has a picture and isn't a
//! trailer.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::platform::Platform;
use crate::web::{self, Address, Ask};

/// The most a list may be, in bytes. The longest real one seen was 353 KB, of an
/// hour in two-second pieces.
const LIST: usize = 4 * 1024 * 1024;

/// Somewhere to watch an episode.
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub site: &'static str,
    /// A page, not a stream.
    pub url: String,
    /// It's been seen to have a picture, and to be as long as the episode.
    pub checked: bool,
}

impl Link {
    /// A YouTube video that a podcast's feed lists for an episode.
    pub fn listed(id: &str) -> Link {
        Link {
            site: Platform::YouTube.name(),
            url: format!("https://youtu.be/{id}"),
            checked: false,
        }
    }
}

/// What a stream's list of its versions says.
#[derive(Debug, PartialEq)]
struct Versions {
    /// One of them has a picture.
    picture: bool,
    /// Where the pieces of one are listed: the one that's only sound, if
    /// there is one, as the shortest.
    pieces: Option<String>,
}

/// Read a stream's list of its versions. None if it isn't one. That an address
/// ends ".m3u8" says nothing: streams of sound alone do too.
fn versions(list: &str) -> Option<Versions> {
    let list = list.trim_start_matches('\u{feff}');
    if !list.starts_with("#EXTM3U") {
        return None;
    }
    let mut lines = list.lines().map(str::trim).filter(|l| !l.is_empty());
    let mut picture = false;
    let (mut sound, mut plain_sound, mut first) = (None, None, None);
    while let Some(line) = lines.next() {
        if let Some(said) = line.strip_prefix("#EXT-X-MEDIA:") {
            if attribute(said, "TYPE") == Some("AUDIO") {
                sound = sound.or(attribute(said, "URI"));
            }
        } else if let Some(said) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            let shows = has_picture(said);
            picture |= shows;
            let at = lines.find(|l| !l.starts_with('#'))?;
            first = first.or(Some(at));
            plain_sound = plain_sound.or((!shows).then_some(at));
        }
    }
    first?;
    let pieces = sound.or(plain_sound).or(first).map(str::to_string);
    Some(Versions { picture, pieces })
}

/// Whether a version says it has a picture: how big it is, or how it's coded.
fn has_picture(said: &str) -> bool {
    const PICTURES: [&str; 10] = [
        "avc1", "avc3", "hvc1", "hev1", "dvh1", "dvhe", "av01", "vp08", "vp09", "mp4v",
    ];
    let size = attribute(said, "RESOLUTION").and_then(|size| size.split_once(['x', 'X']));
    let size = size.is_some_and(|(w, h)| {
        let some = |n: &str| n.parse::<u32>().is_ok_and(|n| n > 0);
        some(w) && some(h)
    });
    let codecs = attribute(said, "CODECS").unwrap_or_default();
    let coded = codecs.split(',').map(str::trim).any(|codec| {
        let codec = codec.to_ascii_lowercase();
        PICTURES.iter().any(|p| codec.starts_with(p))
    });
    size || coded
}

/// What a line of a list says for `name`: NAME=value,NAME="value, too".
fn attribute<'a>(said: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = said;
    loop {
        let (key, after) = rest.split_once('=')?;
        let (value, next) = match after.strip_prefix('"') {
            Some(quoted) => {
                let (value, next) = quoted.split_once('"')?;
                (value, next.trim_start_matches(','))
            }
            None => after.split_once(',').unwrap_or((after, "")),
        };
        if key.trim() == name {
            return Some(value.trim()).filter(|v| !v.is_empty());
        }
        rest = next;
    }
}

/// How long the pieces in a list are together, in seconds.
fn length(list: &str) -> f64 {
    list.lines()
        .filter_map(|line| line.trim().strip_prefix("#EXTINF:"))
        .filter_map(|said| said.split(',').next()?.trim().parse::<f64>().ok())
        .filter(|seconds| seconds.is_finite() && *seconds > 0.0)
        .sum()
}

/// Whether a stream is as long as the episode, near enough: 19 real ones were
/// 92% to 100% of it (27 December 2026). A trailer isn't.
fn full_length(stream: f64, stated: f64) -> bool {
    stated > 0.0 && (0.85..=1.10).contains(&(stream / stated))
}

/// Looking for an episode's video, while its transcript is got and then while
/// it's read. Nothing waits for it, and it ends when this is dropped.
pub struct Looking {
    thread: Option<JoinHandle<Option<Link>>>,
    enough: Arc<AtomicBool>,
}

/// Look at the stream Apple Podcasts gives for an episode, `stated` seconds
/// long, whose own page is `page`.
pub fn look(stream: String, page: String, stated: f64) -> Looking {
    const TIME: Duration = Duration::from_secs(10);
    let enough = Arc::new(AtomicBool::new(false));
    let over = enough.clone();
    let page = in_plain_letters(&page);
    let looking = move || {
        let stop = || over.load(Ordering::Relaxed);
        let ask = Ask {
            until: Instant::now() + TIME,
            stop: &stop,
        };
        let find = |at: &str| {
            let found = web::find(at, LIST, &ask).ok()?;
            Some((found.all, found.at))
        };
        shows_all(&find, &stream, stated).then(|| Link {
            site: Platform::ApplePodcasts.name(),
            url: page,
            checked: true,
        })
    };
    // Without a thread to spare, it isn't looked for.
    let thread = std::thread::Builder::new().spawn(looking);
    Looking {
        thread: thread.ok(),
        enough,
    }
}

impl Looking {
    /// The link, once, when it's been found.
    pub fn found(&mut self) -> Option<Link> {
        let done = self.thread.take_if(|thread| thread.is_finished())?;
        done.join().ok()?
    }
}

/// However it's left, the looking ends, and what it started.
impl Drop for Looking {
    fn drop(&mut self) {
        self.enough.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// An address as it's sent, whatever it was pasted as. Letters two columns wide
/// can't be told where to go on a second row, nor marked one by one.
fn in_plain_letters(address: &str) -> String {
    let mut plain = String::new();
    for letter in address.chars() {
        if letter.is_ascii() {
            plain.push(letter);
        } else {
            let mut bytes = [0; 4];
            for byte in letter.encode_utf8(&mut bytes).bytes() {
                plain.push_str(&format!("%{byte:02X}"));
            }
        }
    }
    plain
}

/// Whether the stream at `at` has a picture, and is as long as it's `stated`
/// to be.
fn shows_all(find: Find, at: &str, stated: f64) -> bool {
    let read = |at: &str| {
        let (list, at) = find(at)?;
        Some((String::from_utf8_lossy(&list).into_owned(), at))
    };
    let pieces = || {
        let (list, at) = read(at)?;
        let versions = versions(&list).filter(|v| v.picture)?;
        // Written from where the list was in the end.
        read(&at.join(&versions.pieces?)?.url())
    };
    pieces().is_some_and(|(list, _)| full_length(length(&list), stated))
}

/// Something that fetches an address, and says where that led.
type Find<'a> = &'a dyn Fn(&str) -> Option<(Vec<u8>, Address)>;

#[cfg(test)]
mod tests {
    use super::*;

    fn of(attributes: &str) -> String {
        format!("#EXTM3U\n#EXT-X-VERSION:4\n#EXT-X-STREAM-INF:BANDWIDTH=1,{attributes}\nv.m3u8\n")
    }

    #[test]
    fn a_picture_needs_proof() {
        for (attributes, picture) in [
            ("RESOLUTION=640x360", true),
            ("CODECS=\"avc1.64001f,mp4a.40.2\"", true),
            ("CODECS=\"mp4a.40.2, hvc1.1.6.L93\"", true),
            ("CODECS=\"av01.0.04M.08\"", true),
            ("CODECS=\"mp4a.40.2\"", false),
            ("AVERAGE-BANDWIDTH=2", false),
            ("RESOLUTION=0x0", false),
            ("NAME=\"RESOLUTION=640x360\"", false),
        ] {
            let found = versions(&of(attributes)).unwrap();
            assert_eq!(found.picture, picture, "{attributes}");
        }
    }

    #[test]
    fn a_list_that_only_ends_m3u8_proves_nothing() {
        for list in [
            "#EXTM3U\n#EXTINF:10,\n1.ts\n#EXTINF:10,\n2.ts\n#EXT-X-ENDLIST\n",
            "<html>RESOLUTION=640x360</html>",
            "",
            "#EXTM3U\n#EXT-X-STREAM-INF:RESOLUTION=640x360\n",
        ] {
            assert_eq!(versions(list), None, "{list:?}");
        }
    }

    #[test]
    fn the_shortest_list_of_pieces_is_chosen() {
        let sound =
            "#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",NAME=\"One, two\",URI=\"s.m3u8?a=1,2\"\n";
        let words = "#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"b\",URI=\"w.m3u8\"\n";
        let only_sound = "#EXT-X-STREAM-INF:CODECS=\"mp4a.40.2\"\n\n# a note\nonly.m3u8\n";
        let picture = of("RESOLUTION=640x360");
        for (list, pieces) in [
            (picture.clone(), "v.m3u8"),
            (picture.clone() + words, "v.m3u8"),
            (picture.clone() + only_sound, "only.m3u8"),
            (picture + only_sound + sound, "s.m3u8?a=1,2"),
        ] {
            let found = versions(&list.replace('\n', "\r\n")).unwrap();
            assert_eq!(found.pieces.as_deref(), Some(pieces), "{list}");
            assert!(found.picture);
        }
    }

    #[test]
    fn a_link_is_shown_in_plain_letters() {
        let written = "https://podcasts.apple.com/gb/podcast/ゆる-é-%E3%82%86/id77?i=12&x=1";
        assert_eq!(
            in_plain_letters(written),
            "https://podcasts.apple.com/gb/podcast/%E3%82%86%E3%82%8B-%C3%A9-%E3%82%86/id77?i=12&x=1"
        );
    }

    #[test]
    fn a_trailer_is_not_full_length() {
        for (stream, full) in [
            (3060.0, true),
            (3600.0, true),
            (3960.0, true),
            (3059.0, false),
            (3961.0, false),
            (90.0, false),
            (0.0, false),
        ] {
            assert_eq!(full_length(stream, 3600.0), full, "{stream}");
        }
        assert!(!full_length(0.0, 0.0));
        let list =
            "#EXTM3U\n#EXTINF:6.5,\na\n#EXTINF: 4 ,title\nb\n#EXTINF:nan,\nc\n#EXTINF:-9,\nd\n";
        assert_eq!(length(list), 10.5);
    }

    #[test]
    fn a_stream_is_read_and_measured() {
        let all = |long: usize| "#EXTM3U\n".to_string() + &"#EXTINF:10,\nx.ts\n".repeat(long);
        let main = "https://play.site.com/12/main.m3u8?x=1";
        let there = |main_list: &'static str, long: usize| {
            move |at: &str| {
                let list = match at {
                    "https://play.site.com/12/main.m3u8?x=1" => main_list.to_string(),
                    "https://play.site.com/12/low/v.m3u8" => all(long),
                    _ => return None,
                };
                Some((list.into_bytes(), Address::read(at)?))
            }
        };
        let picture = "#EXTM3U\n#EXT-X-STREAM-INF:RESOLUTION=640x360\nlow/v.m3u8\n";
        let sound = "#EXTM3U\n#EXT-X-STREAM-INF:CODECS=\"mp4a.40.2\"\nlow/v.m3u8\n";
        let private = "#EXTM3U\n#EXT-X-STREAM-INF:RESOLUTION=640x360\nhttps://10.0.0.1/v.m3u8\n";
        assert!(shows_all(&there(picture, 60), main, 600.0));
        assert!(!shows_all(&there(picture, 9), main, 600.0));
        assert!(!shows_all(&there(sound, 60), main, 600.0));
        assert!(!shows_all(&there(private, 60), main, 600.0));
        assert!(!shows_all(&there("Not found", 60), main, 600.0));
        assert!(!shows_all(&|_| None, main, 600.0));
    }
}
