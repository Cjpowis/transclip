//! Reading what was pasted, before YouTube is asked anything: the YouTube
//! link in it, and the plain answer when that link isn't a video's.

use std::collections::HashSet;

/// The plain answer when there's no link to use.
pub const NO_LINK: &str = "There's no YouTube link in that. Paste a link to one video.";

/// The YouTube link in what was pasted, or the plain answer if there isn't
/// one, or it isn't a link to a video. With several, the first video's.
pub fn read(pasted: &str) -> Result<String, &'static str> {
    let links = youtube_links(pasted);
    let link = links
        .iter()
        .find(|l| video_id(l).is_some())
        .or_else(|| links.first())
        .ok_or(NO_LINK)?;
    match plain_answer(link) {
        Some(answer) => Err(answer),
        None => Ok(link.clone()),
    }
}

/// Every YouTube link in a piece of text, in order, the same one only once.
/// Each comes back starting "https://", whether it was written so or not.
pub fn youtube_links(text: &str) -> Vec<String> {
    // Shells put backslashes in front of ? and & in a link. No link has any.
    let text = text.replace('\\', "");
    let mut found: Vec<String> = Vec::new();
    // The video's id, or the whole link if it isn't a video's.
    let mut seen: HashSet<String> = HashSet::new();
    for word in text.split(ends_a_link) {
        for piece in pieces(word) {
            let piece = piece.trim_end_matches(['.', ',', ';', ':', '!', '?', '…', '*', '~']);
            let Some(parts) = Parts::of(piece) else {
                continue;
            };
            let link = format!("https://{}{}", parts.host, parts.rest);
            if seen.insert(video_id(&link).unwrap_or(&link).to_string()) {
                found.push(link);
            }
        }
    }
    found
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
/// it's YouTube's: the link inside is the only one that's sure to be a link.)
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

/// A YouTube link, in parts.
struct Parts<'a> {
    /// In lower case.
    host: String,
    /// Everything after the host.
    rest: &'a str,
}

impl<'a> Parts<'a> {
    /// None if it isn't on YouTube.
    fn of(link: &'a str) -> Option<Parts<'a>> {
        let lower = link.to_ascii_lowercase();
        let skip = ["https://", "http://"]
            .iter()
            .find(|scheme| lower.starts_with(*scheme))
            .map_or(0, |scheme| scheme.len());
        let link = &link[skip..];
        let end = link.find(['/', '?', '#']).unwrap_or(link.len());
        let host = &lower[skip..][..end];
        // Written with the port it would use anyway.
        let host = [":443", ":80"]
            .iter()
            .find_map(|port| host.strip_suffix(port))
            .unwrap_or(host)
            .to_string();
        let on = |site: &str| host == site || host.ends_with(&format!(".{site}"));
        [
            "youtube.com",
            "youtu.be",
            "youtube-nocookie.com",
            "youtubekids.com",
        ]
        .into_iter()
        .any(on)
        .then(|| Parts {
            host,
            rest: &link[end..],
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

/// The video a link is to, where the link says so.
pub fn video_id(link: &str) -> Option<&str> {
    let mut parts = Parts::of(link)?;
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
    let parts = Parts::of(link)?;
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
    fn text_with_no_youtube_link_says_so() {
        for text in [
            "see you at 8",
            "",
            "https://vimeo.com/123",
            "https://notyoutube.com/watch?v=abc123XYZ_0",
            "https://youtube.com.example.com/watch?v=abc123XYZ_0",
            "https://youtube.com@example.com/watch?v=abc123XYZ_0",
            "https://youtube.com:443@example.com/watch?v=abc123XYZ_0",
            "https://youtube.com.example.com:443/watch?v=abc123XYZ_0",
            "https://youtube.com:8080/watch?v=abc123XYZ_0",
            "me@youtube.com",
            "https://example.com/?u=https://youtu.be/abc123XYZ_0",
            "hello-world",
        ] {
            assert_eq!(read(text), Err(NO_LINK), "{text:?}");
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
            youtube_links("youtu.be/abc123XYZ_0 youtu.be/def456UVW_1 youtu.be/abc123XYZ_0").len(),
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
            assert_eq!(youtube_links(&both).len(), 2, "{both}");
            assert_eq!(read(&both).as_deref(), Ok(first));
        }
        // But one inside another's address is part of it.
        for one in [
            "https://www.youtube.com/watch?v=abc123XYZ_0&u=/https://youtu.be/def456UVW_1",
            "https://www.youtube.com/@channelname/https://youtu.be/def456UVW_1",
            "https://youtu.be/abc123XYZ_0#ref/https://youtu.be/def456UVW_1",
            "https://youtu.be/abc123XYZ_0/ref/https://youtu.be/def456UVW_1",
        ] {
            assert_eq!(youtube_links(one), [one]);
        }
        let elsewhere = "https://web.archive.org/web/2020/https://youtu.be/def456UVW_1";
        assert_eq!(youtube_links(elsewhere), [""; 0]);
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
        assert_eq!(youtube_links(&text).len(), 20_000);
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    #[test]
    fn a_long_run_of_addresses_in_one_does_not_take_long_either() {
        let text = format!("https://example.com/{}", "https://a/".repeat(40_000));
        let started = std::time::Instant::now();
        assert_eq!(youtube_links(&text).len(), 0);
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
        ] {
            assert_eq!(video_id(link), None, "{link}");
        }
    }
}
