//! Reading what was pasted, before any site is asked anything: the link in
//! it, and the plain answer when that link isn't a video's.

use std::collections::HashSet;

use crate::platform::{self, Platform, Site};

/// The plain answer when there's no link to use.
pub const NO_LINK: &str = "There's no video link in that. Paste a link to one video.";

/// The link in what was pasted, or the plain answer if there isn't one, it
/// isn't a link to a video, or it's to a site Transclip doesn't get videos
/// from. With several, the first that may be a video's: one to a YouTube
/// video, or to another site Transclip names. Failing that, the first link.
pub fn read(pasted: &str) -> Result<String, &'static str> {
    let links = links_in(pasted);
    // A site's own name ("reddit.com") isn't a video on it.
    let maybe_a_video = |link: &&String| match Site::of_link(link) {
        Some(Site::Known(Platform::YouTube)) => video_id(link).is_some(),
        Some(Site::Known(_)) => Parts::of(link).is_some_and(|p| !p.path().is_empty()),
        _ => false,
    };
    let link = links
        .iter()
        .find(maybe_a_video)
        .or_else(|| links.first())
        .ok_or(NO_LINK)?;
    if let Some(answer) = platform::refused_link(link) {
        return Err(answer);
    }
    match plain_answer(link) {
        Some(answer) => Err(answer),
        None => Ok(link.clone()),
    }
}

/// What `transclip <link>` hands yt-dlp: a link that starts "http://" or
/// "https://", as it was given; one to a site Transclip names, written
/// without that, with "https://" put in front; or a YouTube video's id, which
/// yt-dlp takes for a link. Anything else (a search, a file) gets the plain
/// answer, rather than being handed to yt-dlp to read as it likes, and so
/// does a link to a site Transclip doesn't get videos from.
pub fn given(arg: &str) -> Result<String, &'static str> {
    let arg = arg.trim();
    if bare_id(arg).is_some() {
        return Ok(arg.to_string());
    }
    let link = match Parts::of(arg) {
        Some(_) if has_scheme(arg) => arg.to_string(),
        Some(_) => format!("https://{arg}"),
        None => return Err(NO_LINK),
    };
    match platform::refused_link(&link) {
        Some(answer) => Err(answer),
        None => Ok(link),
    }
}

/// Whether it starts "http://" or "https://", in any case.
fn has_scheme(link: &str) -> bool {
    scheme_length(link) > 0
}

fn scheme_length(link: &str) -> usize {
    ["https://", "http://"]
        .iter()
        .find(|scheme| {
            link.get(..scheme.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(scheme))
        })
        .map_or(0, |scheme| scheme.len())
}

/// Every link in a piece of text, in order, the same one only once: those
/// that start "http://" or "https://", and those to a site Transclip names
/// or refuses, written without it. A link to a named site, or one written
/// without it, comes back starting "https://"; any other, as it was written.
pub fn links_in(text: &str) -> Vec<String> {
    // Shells put backslashes in front of ? and & in a link. No link has any.
    let text = text.replace('\\', "");
    let mut found: Vec<String> = Vec::new();
    // The video's id, or the whole link if it isn't a YouTube video's.
    let mut seen: HashSet<String> = HashSet::new();
    for word in text.split(ends_a_link) {
        for piece in pieces(word) {
            let piece = piece.trim_end_matches(['.', ',', ';', ':', '!', '?', '…', '*', '~']);
            let Some(parts) = Parts::of(piece) else {
                continue;
            };
            let link = if parts.site.is_some() || !has_scheme(piece) {
                format!("https://{}{}", parts.host, parts.rest)
            } else {
                piece.to_string()
            };
            if seen.insert(video_id(&link).unwrap_or(&link).to_string()) {
                found.push(link);
            }
        }
    }
    found
}

/// Whether there's a link in it.
pub fn has_a_link(text: &str) -> bool {
    !links_in(text).is_empty()
}

/// What can't be part of a link: spaces, and the marks people put round one.
fn ends_a_link(c: char) -> bool {
    c.is_whitespace()
        || c.is_control()
        || "<>\"'`()[]{}|“”‘’«»「」『』（）".contains(c)
        // Marks that take up no room, which apps slip into shared text.
        || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{feff}')
}

/// The links run together in one word: "Watch:https://…", or one pasted twice
/// with no space between. A link inside another's address ("?q=https://…") is
/// part of that one. (Not if that one's written without its "https://", unless
/// it's to a site Transclip names: the link inside is the only one that's sure
/// to be a link.)
fn pieces(word: &str) -> Vec<&str> {
    let lower = word.to_ascii_lowercase();
    let mut starts: Vec<usize> = ["http://", "https://"]
        .iter()
        .flat_map(|scheme| lower.match_indices(scheme).map(|(at, _)| at))
        .collect();
    starts.sort_unstable();
    let Some(&first) = starts.first() else {
        return vec![word];
    };
    if first > 0 && Parts::of(word).is_some() {
        starts.insert(0, 0);
    }
    let mut from = starts[0];
    starts.retain(|&at| {
        let before = &word[from..at];
        let apart = at == from
            || !before.ends_with(['=', '/', ':'])
            // A whole link with a slash on its end, and then another: the
            // video's id and the slash are the end of it. (One is short, so a
            // long address isn't looked through again and again.)
            || (before.len() < 100
                && !before.contains(['?', '#'])
                && video_id(before)
                    .is_some_and(|id| before.strip_suffix('/').is_some_and(|b| b.ends_with(id))));
        if apart {
            from = at;
        }
        apart
    });
    let ends = starts.iter().skip(1).copied().chain([word.len()]);
    starts
        .iter()
        .zip(ends)
        .map(|(&from, to)| &word[from..to])
        .collect()
}

/// A link, in parts.
struct Parts<'a> {
    /// In lower case, without the port it would use anyway.
    host: String,
    /// Everything after the host.
    rest: &'a str,
    /// The site it's on, if it's one Transclip names.
    site: Option<Platform>,
}

impl<'a> Parts<'a> {
    /// None if it isn't a link: it doesn't start "http://" or "https://",
    /// and isn't to a site Transclip names or refuses either, or it has no
    /// host.
    fn of(link: &'a str) -> Option<Parts<'a>> {
        let skip = scheme_length(link);
        let lower = link.to_ascii_lowercase();
        let link = &link[skip..];
        let end = link.find(['/', '?', '#']).unwrap_or(link.len());
        let host = &lower[skip..][..end];
        // Written with the port it would use anyway.
        let host = [":443", ":80"]
            .iter()
            .find_map(|port| host.strip_suffix(port))
            .unwrap_or(host)
            .to_string();
        let site = Platform::from_host(&host);
        let named = host.contains(|c: char| c.is_ascii_alphanumeric());
        let known = site.is_some() || platform::refused_host(&host).is_some();
        (named && (skip > 0 || known)).then(|| Parts {
            host,
            rest: &link[end..],
            site,
        })
    }

    /// The path's parts: "/shorts/abc?x=y" gives "shorts" and "abc".
    fn path(&self) -> Vec<&'a str> {
        let path = self.rest.split(['?', '#']).next().unwrap_or("");
        path.split('/').filter(|p| !p.is_empty()).collect()
    }

    /// A value from after the "?", or the older ways of writing one: after a
    /// "#" or "#!", or after a ";".
    fn query(&self, name: &str) -> Option<&'a str> {
        let (link, after) = self.rest.split_once('#').unwrap_or((self.rest, ""));
        let query = link.split_once('?').map_or("", |(_, query)| query);
        let after = after.strip_prefix('!').unwrap_or(after);
        query
            .split(['&', ';'])
            .chain(after.split(['&', ';']))
            .filter_map(|pair| pair.split_once('='))
            .find_map(|(n, value)| (n == name).then_some(value))
    }
}

/// The YouTube video a link is to, where the link says so.
pub fn video_id(link: &str) -> Option<&str> {
    let mut parts = Parts::of(link).filter(|p| p.site == Some(Platform::YouTube))?;
    // An old way of linking to a video, from any page: "/#/watch?v=…".
    if let Some(at) = parts.rest.find("#/") {
        parts.rest = &parts.rest[at + 1..];
    }
    let path = parts.path();
    let short = parts.host.ends_with("youtu.be");
    let id = match path.as_slice() {
        [id, ..] if short => id,
        ["watch" | "watch_popup"] | [] => parts.query("v")?,
        ["shorts" | "live" | "embed" | "v" | "e", id, ..] => id,
        _ => return None,
    };
    is_id(id).then_some(id)
}

/// The video meant by just its id, which yt-dlp takes for a link.
pub fn bare_id(pasted: &str) -> Option<&str> {
    is_id(pasted).then_some(pasted)
}

fn is_id(id: &str) -> bool {
    let ok = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
    id.len() == 11 && id.bytes().all(ok)
}

/// The plain answer to a YouTube link that its address alone says isn't a
/// video's. (Playlists and Mixes: see `ytdlp::read_link`.)
pub fn plain_answer(link: &str) -> Option<&'static str> {
    let parts = Parts::of(link).filter(|p| p.site == Some(Platform::YouTube))?;
    // An old way of linking to a video, from any page: "/#/watch?v=…".
    if parts.rest.contains("#/") {
        return None;
    }
    let path = parts.path();
    Some(match path.as_slice() {
        ["results" | "search", ..] => {
            "That's a YouTube search page, not a video. Paste a link to one video."
        }
        ["hashtag", _, ..] => "That's a hashtag page, not a video. Paste a link to one video.",
        ["post", _, ..] => "That's a channel post, not a video. Paste a link to one video.",
        // The older way of linking to one, from the channel's own page.
        [.., "community"] if parts.query("lb").is_some() => {
            "That's a channel post, not a video. Paste a link to one video."
        }
        ["playlist"] => match parts.query("list")? {
            "WL" => "That's your Watch Later list, which YouTube only shows when you're signed in.",
            "LL" => {
                "That's your Liked videos list, which YouTube only shows when you're signed in."
            }
            _ => return None,
        },
        // Older ways again: "/?feature=x;v=…", "/#v=…", "/#!v=…".
        [] if parts.query("v").is_none() => {
            "That's YouTube's home page, not a video. Paste a link to one video."
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "abc123XYZ_0";

    #[test]
    fn words_round_one_link_just_use_the_link() {
        for text in [
            "Check this out, it's brilliant https://youtu.be/abc123XYZ_0?si=x1 honestly",
            "https://youtu.be/abc123XYZ_0?si=x1",
            "  https://youtu.be/abc123XYZ_0?si=x1\n",
            "Have you seen it (https://youtu.be/abc123XYZ_0?si=x1)?",
            "Watch:https://youtu.be/abc123XYZ_0?si=x1.",
            "\"https://youtu.be/abc123XYZ_0?si=x1\"",
            "<https://youtu.be/abc123XYZ_0?si=x1>",
            "[a video](https://youtu.be/abc123XYZ_0?si=x1)",
            "HTTPS://YouTu.be/abc123XYZ_0?si=x1",
            "youtu.be/abc123XYZ_0?si=x1",
            // As a shell leaves it.
            r"https://youtu.be/abc123XYZ_0\?si\=x1",
            // Pasted twice, with and without a space.
            "https://youtu.be/abc123XYZ_0?si=x1 https://youtu.be/abc123XYZ_0?si=x2",
            "https://youtu.be/abc123XYZ_0?si=x1https://youtu.be/abc123XYZ_0",
            // A mark that takes up no room, stuck to the end.
            "https://youtu.be/abc123XYZ_0?si=x1\u{200b}",
        ] {
            assert_eq!(
                read(text).as_deref(),
                Ok("https://youtu.be/abc123XYZ_0?si=x1"),
                "{text:?}"
            );
        }
    }

    #[test]
    fn a_link_can_end_in_the_marks_an_id_can() {
        assert_eq!(
            read("https://youtu.be/abc123XYZ_-").as_deref(),
            Ok("https://youtu.be/abc123XYZ_-")
        );
    }

    #[test]
    fn text_with_no_link_says_so() {
        for text in [
            "see you at 8",
            "see you at 8.30",
            "",
            "me@youtube.com",
            "hello-world",
            "example.com/video",
            "https://",
            "ytsearch:bridges",
            "file:///Users/sam/video.mp4",
        ] {
            assert_eq!(read(text), Err(NO_LINK), "{text:?}");
        }
    }

    /// Not YouTube's, so they're left for yt-dlp to look up as they are.
    #[test]
    fn a_link_to_another_site_is_used_as_it_is() {
        for link in [
            "https://notyoutube.com/watch?v=abc123XYZ_0",
            "https://youtube.com.example.com/watch?v=abc123XYZ_0",
            "https://youtube.com@example.com/watch?v=abc123XYZ_0",
            "https://youtube.com:443@example.com/watch?v=abc123XYZ_0",
            "https://youtube.com.example.com:443/watch?v=abc123XYZ_0",
            "https://youtube.com:8080/watch?v=abc123XYZ_0",
            "https://example.com/?u=https://youtu.be/abc123XYZ_0",
            "http://example.com/a/video.mp4",
            "HTTPS://Example.com/Video.MP4",
        ] {
            assert_eq!(read(link).as_deref(), Ok(link), "{link}");
        }
    }

    /// Short links, shared links (with what the app adds to them), Reels,
    /// Shorts and clips, written with or without "https://".
    #[test]
    fn links_to_the_sites_transclip_names_are_links_however_they_are_written() {
        for (text, link) in [
            (
                "https://www.tiktok.com/@nasa/video/7106594312292453675?is_from_webapp=1&sender_device=pc",
                "https://www.tiktok.com/@nasa/video/7106594312292453675?is_from_webapp=1&sender_device=pc",
            ),
            (
                "vm.tiktok.com/ZMabcdefg/",
                "https://vm.tiktok.com/ZMabcdefg/",
            ),
            (
                "https://vt.tiktok.com/ZSabcdefg/",
                "https://vt.tiktok.com/ZSabcdefg/",
            ),
            (
                "https://www.instagram.com/reel/C1a2B3c4D5e/?igsh=MTc4MmM1YmI2Ng==",
                "https://www.instagram.com/reel/C1a2B3c4D5e/?igsh=MTc4MmM1YmI2Ng==",
            ),
            (
                "instagram.com/p/C1a2B3c4D5e",
                "https://instagram.com/p/C1a2B3c4D5e",
            ),
            (
                "https://www.facebook.com/reel/1234567890123456",
                "https://www.facebook.com/reel/1234567890123456",
            ),
            ("fb.watch/aBcDeFgHiJ/", "https://fb.watch/aBcDeFgHiJ/"),
            (
                "Look: https://x.com/NASA/status/1234567890123456789?s=46&t=abc",
                "https://x.com/NASA/status/1234567890123456789?s=46&t=abc",
            ),
            (
                "twitter.com/NASA/status/1234567890123456789",
                "https://twitter.com/NASA/status/1234567890123456789",
            ),
            (
                "https://www.reddit.com/r/space/comments/abc123/a_title/",
                "https://www.reddit.com/r/space/comments/abc123/a_title/",
            ),
            ("redd.it/abc123", "https://redd.it/abc123"),
        ] {
            assert_eq!(read(text).as_deref(), Ok(link), "{text}");
        }
    }

    /// Transclip doesn't get videos from these, by choice: their links are
    /// refused, however they're written, before yt-dlp is asked.
    #[test]
    fn links_to_vimeo_dailymotion_and_twitch_are_refused() {
        for (text, site) in [
            ("https://vimeo.com/76979871", "Vimeo"),
            ("Watch: vimeo.com/76979871", "Vimeo"),
            ("https://player.vimeo.com/video/76979871", "Vimeo"),
            ("dai.ly/x8abcde", "Dailymotion"),
            ("https://www.dailymotion.com/video/x8abcde", "Dailymotion"),
            ("https://www.twitch.tv/videos/1234567890", "Twitch"),
            ("clips.twitch.tv/SomeClipName-abc123", "Twitch"),
        ] {
            let answer = format!("Transclip doesn't get videos from {site}.");
            assert_eq!(read(text), Err(answer.as_str()), "{text}");
            let link = text.trim_start_matches("Watch: ");
            assert_eq!(given(link), Err(answer.as_str()), "{link}");
        }
        // Another that may be a video comes first.
        assert_eq!(
            read("https://vimeo.com/1 https://www.tiktok.com/@nasa/video/2").as_deref(),
            Ok("https://www.tiktok.com/@nasa/video/2")
        );
    }

    /// The first that may be a video's: one to a YouTube video, or to
    /// another site Transclip names, before any other.
    #[test]
    fn of_links_to_several_sites_the_first_that_may_be_a_video_is_used() {
        for (text, link) in [
            (
                "https://example.com/page and https://redd.it/abc123",
                "https://redd.it/abc123",
            ),
            (
                "youtube.com, then vm.tiktok.com/ZMabcdefg/",
                "https://vm.tiktok.com/ZMabcdefg/",
            ),
            // A site named in passing isn't a video on it.
            (
                "Found on reddit.com: https://youtu.be/abc123XYZ_0",
                "https://youtu.be/abc123XYZ_0",
            ),
            (
                "via x.com https://www.youtube.com/watch?v=abc123XYZ_0",
                "https://www.youtube.com/watch?v=abc123XYZ_0",
            ),
            ("tiktok.com/ and redd.it/abc123", "https://redd.it/abc123"),
            (
                "https://redd.it/abc123 https://youtu.be/abc123XYZ_0",
                "https://redd.it/abc123",
            ),
            (
                "https://youtu.be/abc123XYZ_0 https://redd.it/abc123",
                "https://youtu.be/abc123XYZ_0",
            ),
            (
                "https://example.com/a https://example.org/b",
                "https://example.com/a",
            ),
        ] {
            assert_eq!(read(text).as_deref(), Ok(link), "{text}");
        }
    }

    #[test]
    fn the_command_line_hands_yt_dlp_only_links() {
        for (arg, link) in [
            ("https://redd.it/abc123", "https://redd.it/abc123"),
            ("HTTP://example.com/v.mp4", "HTTP://example.com/v.mp4"),
            (
                "vm.tiktok.com/ZMabcdefg/",
                "https://vm.tiktok.com/ZMabcdefg/",
            ),
            ("youtu.be/abc123XYZ_0", "https://youtu.be/abc123XYZ_0"),
            ("abc123XYZ_0", "abc123XYZ_0"),
            (
                " https://youtu.be/abc123XYZ_0 ",
                "https://youtu.be/abc123XYZ_0",
            ),
        ] {
            assert_eq!(given(arg).as_deref(), Ok(link), "{arg}");
        }
        for arg in [
            "ytsearch:bridges",
            "ytsearch10:bridges",
            "file:///etc/passwd",
            "/Users/sam/video.mp4",
            "bridges",
            "example.com/video",
            "-o",
            "",
        ] {
            assert_eq!(given(arg), Err(NO_LINK), "{arg}");
        }
    }

    #[test]
    fn of_several_links_the_first_video_is_used() {
        assert_eq!(
            read("Two: https://youtu.be/abc123XYZ_0 and https://youtu.be/def456UVW_1").as_deref(),
            Ok("https://youtu.be/abc123XYZ_0")
        );
        assert_eq!(
            read("Saw it on youtube.com, https://youtu.be/abc123XYZ_0").as_deref(),
            Ok("https://youtu.be/abc123XYZ_0")
        );
        assert_eq!(
            links_in("youtu.be/abc123XYZ_0 youtu.be/def456UVW_1 youtu.be/abc123XYZ_0").len(),
            2
        );
        // The first written in an old way, and looked up as it's written.
        for first in [
            "https://m.youtube.com/#/watch?v=abc123XYZ_0",
            "https://www.youtube.com/#/shorts/abc123XYZ_0",
            "https://www.youtube.com/#v=abc123XYZ_0",
            "https://www.youtube.com/#!v=abc123XYZ_0",
            "https://www.youtube.com/?feature=x;v=abc123XYZ_0",
            "https://www.youtube.com/watch_popup?v=abc123XYZ_0",
        ] {
            let both = format!("{first} https://youtu.be/def456UVW_1");
            assert_eq!(read(&both).as_deref(), Ok(first));
        }
    }

    #[test]
    fn a_link_inside_another_is_part_of_it() {
        for (text, link) in [
            (
                "https://www.youtube.com/watch?v=abc123XYZ_0&u=https://youtu.be/def456UVW_1",
                "https://www.youtube.com/watch?v=abc123XYZ_0&u=https://youtu.be/def456UVW_1",
            ),
            (
                "youtube.com/watch?v=abc123XYZ_0&u=https://youtu.be/def456UVW_1",
                "https://youtube.com/watch?v=abc123XYZ_0&u=https://youtu.be/def456UVW_1",
            ),
            (
                "youtu.be/abc123XYZ_0https://youtu.be/def456UVW_1",
                "https://youtu.be/abc123XYZ_0",
            ),
            // Not sure to be a link, so the one that is is used.
            (
                "example.com/?u=https://youtu.be/abc123XYZ_0",
                "https://youtu.be/abc123XYZ_0",
            ),
        ] {
            assert_eq!(read(text).as_deref(), Ok(link), "{text}");
        }
    }

    #[test]
    fn links_run_together_after_a_slash_are_two() {
        for first in [
            "https://www.youtube.com/shorts/abc123XYZ_0/",
            "https://youtu.be/abc123XYZ_0/",
        ] {
            let both = format!("{first}https://youtu.be/def456UVW_1");
            assert_eq!(links_in(&both).len(), 2, "{both}");
            assert_eq!(read(&both).as_deref(), Ok(first));
        }
        // But one inside another's address is part of it.
        for one in [
            "https://www.youtube.com/watch?v=abc123XYZ_0&u=/https://youtu.be/def456UVW_1",
            "https://www.youtube.com/@channelname/https://youtu.be/def456UVW_1",
            "https://youtu.be/abc123XYZ_0#ref/https://youtu.be/def456UVW_1",
            "https://youtu.be/abc123XYZ_0/ref/https://youtu.be/def456UVW_1",
        ] {
            assert_eq!(links_in(one), [one]);
        }
        // On another site: one link, to that site.
        let elsewhere = "https://web.archive.org/web/2020/https://youtu.be/def456UVW_1";
        assert_eq!(links_in(elsewhere), [elsewhere]);
    }

    #[test]
    fn a_link_can_say_the_port_it_would_use_anyway() {
        for link in [
            "https://www.youtube.com:443/watch?v=abc123XYZ_0",
            "http://www.youtube.com:80/watch?v=abc123XYZ_0",
        ] {
            assert_eq!(
                read(link).as_deref(),
                Ok("https://www.youtube.com/watch?v=abc123XYZ_0")
            );
        }
    }

    /// Nobody pastes this many, but if they did it shouldn't hang.
    #[test]
    fn thousands_of_links_do_not_take_long() {
        let text: String = (0..20_000)
            .map(|i| format!("https://youtu.be/abc{i:08} "))
            .collect();
        let started = std::time::Instant::now();
        assert_eq!(links_in(&text).len(), 20_000);
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    #[test]
    fn a_long_run_of_addresses_in_one_does_not_take_long_either() {
        let text = format!("https://example.com/{}", "https://a/".repeat(40_000));
        let started = std::time::Instant::now();
        assert_eq!(links_in(&text).len(), 1);
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    #[test]
    fn a_video_can_be_meant_by_just_its_id() {
        assert_eq!(bare_id(ID), Some(ID));
        for not in [
            "",
            "abc123XYZ_",
            "abc123XYZ_01",
            "abc123XYZ 0",
            "https://you",
        ] {
            assert_eq!(bare_id(not), None, "{not}");
        }
    }

    #[test]
    fn pages_that_are_not_videos_get_a_plain_answer() {
        for (link, says) in [
            (
                "https://www.youtube.com/results?search_query=bridges",
                "search page",
            ),
            ("https://music.youtube.com/search?q=bridges", "search page"),
            ("https://www.youtube.com/hashtag/bridges", "hashtag page"),
            (
                "https://www.youtube.com/post/UgkxAbCdEfGhIjKl",
                "channel post",
            ),
            (
                "https://www.youtube.com/channel/UCabc/community?lb=UgkxAbC",
                "channel post",
            ),
            ("https://www.youtube.com/", "home page"),
            ("youtube.com", "home page"),
            ("https://m.youtube.com/?app=desktop", "home page"),
            ("https://www.youtube.com/?prev=1", "home page"),
            ("https://www.youtube.com/#prev=1", "home page"),
            ("https://www.youtube.com/playlist?list=WL", "Watch Later"),
            (
                "https://www.youtube.com/playlist?si=x&list=LL",
                "Liked videos",
            ),
        ] {
            let answer = read(link).unwrap_err();
            assert!(answer.contains(says), "{link}: {answer}");
            assert_eq!(
                answer.contains("not a video"),
                !says.contains(char::is_uppercase)
            );
        }
    }

    #[test]
    fn videos_playlists_and_channels_are_left_to_be_looked_up() {
        for link in [
            "https://www.youtube.com/watch?v=abc123XYZ_0&list=WL&index=2",
            "https://www.youtube.com/?v=abc123XYZ_0",
            // Older ways of linking to a video, which yt-dlp knows.
            "https://www.youtube.com/?feature=x;v=abc123XYZ_0",
            "https://www.youtube.com/#v=abc123XYZ_0",
            "https://www.youtube.com/#!v=abc123XYZ_0",
            "https://m.youtube.com/#/watch?v=abc123XYZ_0",
            "https://www.youtube.com/#/shorts/abc123XYZ_0",
            "https://www.youtube.com/results?search_query=a#/watch?v=abc123XYZ_0",
            "https://www.youtube.com/shorts/abc123XYZ_0",
            "https://www.youtube.com/live/abc123XYZ_0?si=x",
            "https://www.youtube.com/playlist?list=PLx0sYbCqOb8TBPRdmBHs5Iftvv9TPboYG",
            "https://www.youtube.com/playlist?list=RDabc123XYZ_0",
            "https://www.youtube.com/@channelname",
            "https://www.youtube.com/@channelname/community",
        ] {
            assert_eq!(read(link).as_deref(), Ok(link));
        }
    }

    #[test]
    fn finds_the_video_a_link_is_to() {
        for link in [
            "https://youtu.be/abc123XYZ_0?t=4",
            "https://www.youtube.com/watch?app=desktop&v=abc123XYZ_0#t=1",
            "https://music.youtube.com/watch?v=abc123XYZ_0",
            "https://www.youtube.com/shorts/abc123XYZ_0/",
            "https://www.youtube.com/watch_popup?v=abc123XYZ_0",
            "https://www.youtube-nocookie.com/embed/abc123XYZ_0",
        ] {
            assert_eq!(video_id(link), Some(ID), "{link}");
        }
        for link in [
            "https://youtu.be/abc",
            "https://www.youtube.com/@channelname",
            "https://vimeo.com/watch?v=abc123XYZ_0",
            "https://example.com/watch?v=abc123XYZ_0",
            "https://example.com/shorts/abc123XYZ_0",
        ] {
            assert_eq!(video_id(link), None, "{link}");
        }
    }
}
