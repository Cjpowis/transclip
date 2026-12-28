//! Reading what was pasted, before any site is asked anything: the link in
//! it, and the plain answer when that link isn't a video's.

use std::collections::HashSet;

use crate::platform::{self, Platform, Site};
use crate::text;
use crate::web::Address;

/// The plain answer when there's no link to use.
pub const NO_LINK: &str =
    "There's no link to a video or podcast episode in that. Paste a link to one.";
pub const UNSUPPORTED_SITE: &str =
    "Transclip currently supports YouTube and Facebook videos and Apple Podcasts episodes only.";
/// The plain answers to an Apple Podcasts link with no episode in it.
pub const WHOLE_SHOW: &str = "That's a whole show, not an episode. Open an episode and share that.";
pub const NOT_AN_EPISODE: &str =
    "That's an Apple Podcasts page, not an episode. Open an episode and share that.";

/// And to what isn't a feed's address, or is one that isn't opened.
pub const NOT_A_FEED: &str = "That isn't a feed's address. It starts with https://.";
pub const NOT_PUBLIC: &str = "Transclip only opens feeds on public websites.";

/// And to what isn't a link to a podcast.
pub const NOT_A_PODCAST: &str = "That isn't a podcast's link from Apple Podcasts.";

/// The podcast in what was pasted, by its own link or one of its episodes': its
/// number, and the country.
pub fn podcast(pasted: &str) -> Result<(u64, String), &'static str> {
    // A channel has a number too.
    let is_one = |link: &&str| Parts::of(link).is_some_and(|p| p.path().contains(&"podcast"));
    let mut links = pasted.split_whitespace().filter(is_one);
    links.find_map(show_of).ok_or(NOT_A_PODCAST)
}

/// The feed's address in what was pasted. Podcast apps write one their own way.
pub fn feed_address(pasted: &str) -> Result<Address, &'static str> {
    const THEIRS: [&str; 4] = ["feed:", "podcast:", "pcast:", "itpc:"];
    const WEB: [&str; 2] = ["https://", "http://"];
    let round = |c: char| c.is_whitespace() || "<>\"'".contains(c);
    let pasted = pasted.trim_matches(round);
    let after = |start: &str| {
        let has = pasted.get(..start.len())?.eq_ignore_ascii_case(start);
        has.then(|| &pasted[start.len()..])
    };
    let theirs = THEIRS.into_iter().find_map(after);
    let address = theirs.unwrap_or(pasted);
    let lower = address.to_ascii_lowercase();
    let on_web = WEB.into_iter().find_map(|start| lower.strip_prefix(start));
    let bare = match theirs {
        Some(address) => address.trim_start_matches('/'),
        None => address,
    };
    let site = on_web.unwrap_or(bare).split(['/', '?', '#']).next();
    let site = site.unwrap_or_default();
    // Without "https://" it has to look like a site's name, and not like
    // another kind of address.
    let named = site.contains('.') && !site.contains(':');
    if site.is_empty()
        || address.contains(char::is_whitespace)
        || (on_web.is_none() && theirs.is_none() && !named)
    {
        return Err(NOT_A_FEED);
    }
    let whole = match on_web {
        Some(_) => address.to_string(),
        None => format!("https://{bare}"),
    };
    Address::read(&whole).ok_or(NOT_PUBLIC)
}

/// Check the actual link authority, not a substring or a nested URL.
pub fn supported_link(link: &str) -> bool {
    bare_id(link).is_some()
        || Parts::of(link)
            .and_then(|p| p.site)
            .is_some_and(Platform::supported)
}

fn site_refusal(link: &str) -> Option<&'static str> {
    platform::refused_link(link).or_else(|| (!supported_link(link)).then_some(UNSUPPORTED_SITE))
}

/// The link in what was pasted, or the plain answer if there isn't one, it
/// isn't a link to a video, or it's to a site Transclip doesn't get videos
/// from. With several, the first that may be a video's: one to a YouTube
/// video, or to another site Transclip names. Failing that, the first link.
pub fn read(pasted: &str) -> Result<String, &'static str> {
    let links = links_in(pasted);
    // A site's own name ("reddit.com") isn't a video on it.
    let maybe_a_video = |link: &&String| match Site::of_link(link) {
        Some(Site::Known(Platform::YouTube)) => video_id(link).is_some(),
        Some(Site::Known(Platform::Facebook)) => {
            Parts::of(link).is_some_and(|p| facebook_video(&p))
        }
        Some(Site::Known(Platform::ApplePodcasts)) => {
            Parts::of(link).is_some_and(|p| episode(&p).is_some())
        }
        _ => false,
    };
    let link = links
        .iter()
        .find(maybe_a_video)
        .or_else(|| {
            let usable = |link: &&String| supported_link(link) && plain_answer(link).is_none();
            links.iter().find(usable)
        })
        .or_else(|| links.iter().find(|link| supported_link(link)))
        .or_else(|| links.first())
        .ok_or(NO_LINK)?;
    if let Some(answer) = site_refusal(link) {
        return Err(answer);
    }
    match plain_answer(link) {
        Some(answer) => Err(answer),
        None => Ok(link.clone()),
    }
}

/// Whether a Facebook link may be to a video, by its address: a short or
/// shared link, a Reel, a page's video or post, a story, an embedded video,
/// or any link with the video in it ("?v="). Others (a page, help, a
/// profile) can still be used when nothing else is pasted with them.
fn facebook_video(parts: &Parts) -> bool {
    let path = parts.path();
    if parts.host == "fb.watch" || parts.host.ends_with(".fb.watch") {
        return !path.is_empty();
    }
    let first = path.first().copied().unwrap_or("");
    let second = path.get(1).copied().unwrap_or("");
    matches!(
        first,
        "reel" | "share" | "video" | "story.php" | "permalink.php" | "plugins"
    ) || matches!(second, "videos" | "posts")
        || (first == "groups" && path.iter().any(|p| matches!(*p, "permalink" | "posts")))
        || parts.query("v").is_some()
        || parts.query("story_fbid").is_some()
}

/// The episode an Apple Podcasts link is to, as the plain link to it, the one
/// form yt-dlp reads: "podcasts.apple.com/us/podcast/its-name/id1?i=2". None
/// without the "i", as a show's own link is.
fn episode(parts: &Parts) -> Option<String> {
    let id = parts
        .query("i")
        .filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))?;
    let path = parts.path();
    let after = path.len() - path.iter().position(|p| *p == "podcast")? - 1;
    (1..=2)
        .contains(&after)
        .then(|| format!("https://podcasts.apple.com/{}?i={id}", path.join("/")))
}

/// The number Apple Podcasts knows a show by, and the country whose Apple
/// Podcasts it's in ("us" if it doesn't say), from a link to one of its
/// episodes.
pub fn show_of(link: &str) -> Option<(u64, String)> {
    let parts = Parts::of(link).filter(|p| p.site == Some(Platform::ApplePodcasts))?;
    let path = parts.path();
    let id = path.last()?.strip_prefix("id")?.parse().ok()?;
    let country = path
        .first()
        .filter(|c| c.len() == 2 && c.bytes().all(|b| b.is_ascii_alphabetic()))
        .map_or("us".to_string(), |c| c.to_ascii_lowercase());
    Some((id, country))
}

/// What `transclip <link>` hands yt-dlp: a link that starts "http://" or
/// "https://", as it was given; one to a site Transclip names, written
/// without that, with "https://" put in front; or a YouTube video's id, which
/// yt-dlp takes for a link. An Apple Podcasts episode's is put in the form
/// yt-dlp reads. Anything else (a search, a file) gets the plain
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
    match site_refusal(&link) {
        Some(answer) => Err(answer),
        None => Ok(Parts::of(&link)
            .filter(|p| p.site == Some(Platform::ApplePodcasts))
            .and_then(|p| episode(&p))
            .unwrap_or(link)),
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

/// What's after the "?" of a Facebook link that says which video it is:
/// "watch/?v=", "video/embed?video_id=", "story.php?story_fbid=&id=",
/// "plugins/video.php?href="; and, so that no link to Facebook is left
/// pointing somewhere else, which photo, group post or event it is.
/// Facebook adds all sorts of others to follow who shared it and where from
/// (share_url, rdid, mibextid, fbclid, ref, extid, _rdr, ...).
const FACEBOOK_SAYS_WHICH: [&str; 9] = [
    "v",
    "video_id",
    "story_fbid",
    "id",
    "href",
    "fbid",
    "set",
    "multi_permalinks",
    "event_time_id",
];

/// The same for an Apple Podcasts link: the episode. Apple adds a time to
/// start from, a language and where it was shared.
const APPLE_SAYS_WHICH: [&str; 1] = ["i"];

/// A link to keep and show: one to Facebook or Apple Podcasts without what
/// they add to follow who shared it and where from (only what says which
/// video or episode it is stays, and nothing after a "#"). Any other link is
/// as it was, as are
/// Facebook's oldest way of linking to a video from any page ("#!/...") and
/// its ways out to another site ("l.facebook.com/l.php?u=...", "flx/warn"),
/// which that site's link says.
pub fn without_tracking(link: &str) -> String {
    let host = platform::host_of(link).unwrap_or_default();
    let says_which: &[&str] = match Platform::from_host(&host) {
        Some(Platform::Facebook) => &FACEBOOK_SAYS_WHICH,
        Some(Platform::ApplePodcasts) => &APPLE_SAYS_WHICH,
        _ => return link.to_string(),
    };
    let way_out = matches!(host.as_str(), "l.facebook.com" | "lm.facebook.com")
        || Parts::of(link).is_some_and(|p| p.path().starts_with(&["flx", "warn"]));
    if way_out || link.contains("#!") {
        return link.to_string();
    }
    let link = link.split('#').next().unwrap_or(link);
    let Some((place, query)) = link.split_once('?') else {
        return link.to_string();
    };
    let kept: Vec<&str> = query
        .split('&')
        .filter(|pair| {
            let name = pair.split_once('=').map_or(*pair, |(name, _)| name);
            says_which.contains(&name)
        })
        .collect();
    if kept.is_empty() {
        place.to_string()
    } else {
        format!("{place}?{}", kept.join("&"))
    }
}

/// What another program said, with each web address in it cut to its site
/// ("https://example.com/…"): the rest can hold a code that lets anyone in.
/// It's still an address, for `--report` to leave out.
pub fn only_sites(said: &str) -> String {
    let mut out = String::with_capacity(said.len());
    let mut last = "";
    for word in said.split_inclusive(char::is_whitespace) {
        let address =
            word.trim_end_matches(|c: char| c.is_whitespace() || "'\")>].,;:".contains(c));
        let after = &word[address.len()..];
        if let Some(at) = address.find("://") {
            let scheme = address[..at]
                .trim_end_matches(|c: char| c.is_ascii_alphanumeric() || "+-.".contains(c))
                .len();
            out.push_str(&address[..scheme]);
            match platform::host_of(&address[scheme..]) {
                Some(host) => {
                    let scheme = address[scheme..at].to_ascii_lowercase();
                    out.push_str(&format!("{scheme}://{host}/…"));
                }
                None => out.push_str("(address)"),
            }
            out.push_str(after);
        } else if last.trim_end().eq_ignore_ascii_case("url:") && address.starts_with('/') {
            // "Max retries exceeded with url: /the/rest?of=it"
            out.push_str("(address)");
            out.push_str(after);
        } else {
            out.push_str(word);
        }
        last = word;
    }
    out
}

/// An address as it's shown to the person it's about, without what may be a
/// private code in it: anything after a "?", and in one that's `yours` any long
/// piece with a number in it. Apple's are public.
pub fn shown(url: &str, yours: bool) -> String {
    let address = url.split_once("://").map_or(url, |(_, rest)| rest);
    let address = address.split('#').next().unwrap_or_default();
    let (path, query) = match address.split_once('?') {
        Some((path, _)) => (path, "?…"),
        None => (address, ""),
    };
    let code =
        |piece: &str| piece.chars().count() >= 12 && piece.contains(|c: char| c.is_ascii_digit());
    let pieces: Vec<&str> = path
        .trim_end_matches('/')
        .split('/')
        .enumerate()
        // The site is said whole.
        .map(|(i, piece)| {
            if i > 0 && yours && code(piece) {
                "…"
            } else {
                piece
            }
        })
        .collect();
    text::strip_controls(&(pieces.join("/") + query))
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
/// video's, or an Apple Podcasts one that isn't an episode's. (Playlists and
/// Mixes: see `ytdlp::read_link`.)
pub fn plain_answer(link: &str) -> Option<&'static str> {
    let parts = Parts::of(link)?;
    match parts.site {
        Some(Platform::YouTube) => {}
        Some(Platform::ApplePodcasts) if episode(&parts).is_some() => return None,
        Some(Platform::ApplePodcasts) if parts.path().contains(&"podcast") => {
            return Some(WHOLE_SHOW);
        }
        Some(Platform::ApplePodcasts) => return Some(NOT_AN_EPISODE),
        _ => return None,
    }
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
    fn a_podcast_is_read_from_its_own_link_or_an_episodes() {
        for (pasted, country) in [
            (
                "https://podcasts.apple.com/gb/podcast/harbour-lights/id77",
                "gb",
            ),
            (
                "https://podcasts.apple.com/gb/podcast/harbour-lights/id77?i=9000000000012",
                "gb",
            ),
            ("podcasts.apple.com/podcast/id77", "us"),
            (
                "Listen: https://podcasts.apple.com/DE/podcast/x/id77?l=en \n",
                "de",
            ),
        ] {
            assert_eq!(podcast(pasted), Ok((77, country.to_string())), "{pasted}");
        }
        for not in [
            "",
            "Harbour Lights",
            "77",
            "https://podcasts.apple.com/us/browse",
            "https://podcasts.apple.com/us/channel/wondery/id77",
            "https://music.apple.com/us/album/x/id77",
            "https://good.com/gb/podcast/x/id77",
            "https://good.com/?u=https://podcasts.apple.com.evil.com/gb/podcast/x/id77",
            "https://feeds.good.com/harbour.xml",
        ] {
            assert_eq!(podcast(not), Err(NOT_A_PODCAST), "{not}");
        }
    }

    #[test]
    fn an_address_is_read_however_it_is_pasted() {
        let good = "https://good.com/a?b=1";
        for pasted in [
            good,
            "good.com/a?b=1",
            "http://good.com/a?b=1",
            "feed://good.com/a?b=1",
            "FEED://good.com/a?b=1",
            "podcast://good.com/a?b=1",
            "pcast://good.com/a?b=1",
            "itpc://good.com/a?b=1",
            "feed:https://good.com/a?b=1",
            "pcast:http://good.com/a?b=1",
            " \n https://good.com/a?b=1 \r\n",
            "<https://good.com/a?b=1>",
            "\"https://good.com/a?b=1\"",
        ] {
            let read = feed_address(pasted).map(|at| at.url());
            assert_eq!(read.as_deref(), Ok(good), "{pasted:?}");
        }
        for not in [
            "",
            "Harbour Lights",
            "harbour",
            "https://",
            "https://good.com/a https://good.com/b",
            "ftp://good.com/a",
            "file:///etc/passwd",
            "javascript:alert(1)",
        ] {
            assert_eq!(feed_address(not), Err(NOT_A_FEED), "{not:?}");
        }
    }

    #[test]
    fn an_address_at_home_is_refused_before_anyone_is_asked() {
        for at in [
            "http://192.168.1.1/feed",
            "https://nas.local/feed",
            "nas.local/feed",
            "https://localhost/feed",
            "feed://10.0.0.1/feed",
            "https://[::1]/feed",
            "https://me@good.com/a",
            "https://good.com:8443/a",
        ] {
            assert_eq!(feed_address(at), Err(NOT_PUBLIC), "{at}");
        }
    }

    #[test]
    fn an_address_is_shown_without_its_codes() {
        for (url, yours, is) in [
            (
                "https://feeds.good.com/harbour-lights.xml",
                true,
                "feeds.good.com/harbour-lights.xml",
            ),
            (
                "https://good.com/feed?token=SECRETCODE",
                true,
                "good.com/feed?…",
            ),
            (
                "https://good.com/feed?token=SECRETCODE",
                false,
                "good.com/feed?…",
            ),
            (
                "https://good.com/private/8f3k2j5h6g7d/show.xml#x",
                true,
                "good.com/private/…/show.xml",
            ),
            (
                "https://good.com/550e8400-e29b-41d4-a716-446655440000",
                true,
                "good.com/…",
            ),
            (
                "https://files.good.com/b006qykl0001.rss",
                false,
                "files.good.com/b006qykl0001.rss",
            ),
            ("https://podcast.good.com/", false, "podcast.good.com"),
            ("https://site1234567890.com/a", true, "site1234567890.com/a"),
        ] {
            assert_eq!(shown(url, yours), is);
        }
    }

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
    fn a_link_to_an_unsupported_site_is_refused() {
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
            assert_eq!(read(link), Err(UNSUPPORTED_SITE), "{link}");
            assert_eq!(given(link), Err(UNSUPPORTED_SITE), "{link}");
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
            if supported_link(link) {
                assert_eq!(read(text).as_deref(), Ok(link), "{text}");
            } else {
                assert_eq!(read(text), Err(UNSUPPORTED_SITE), "{text}");
            }
        }
    }

    /// Every shape of Facebook link that led to a public video in live tests
    /// (18 December 2026), including the share links the app makes (yt-dlp
    /// follows them to the video), is handed to yt-dlp just as it was given.
    /// The tokens here are made up: real ones can say who shared the video.
    #[test]
    fn facebook_links_as_people_share_them_are_used_as_they_are() {
        for link in [
            "https://www.facebook.com/share/v/1AbCdEfGhI/",
            "https://www.facebook.com/share/v/1AbCdEfGhI/?mibextid=wwXIfr",
            "https://www.facebook.com/share/r/1AbCdEfGhI/",
            "https://fb.watch/aB-cD_eF12/",
            "https://m.facebook.com/reel/1705339427618762/?mibextid=rS40aB7S9Ucbxw6v",
            "https://m.facebook.com/watch/?v=647537299265662&ref=sharing",
            "https://web.facebook.com/reel/1072179344800198",
            "https://www.facebook.com/watch?v=647537299265662",
            "https://www.facebook.com/cnn/videos/10155529876156509/",
            "https://www.facebook.com/somepage/videos/reel/770948870857389/",
            "https://www.facebook.com/HiattCareerCenter/videos/ig-reel-post-interview-questions/209847237315543/",
            "https://www.facebook.com/story.php?story_fbid=pfbid0Fnzhm8Uu&id=100073071055552",
        ] {
            assert_eq!(read(link).as_deref(), Ok(link), "{link}");
            assert_eq!(given(link).as_deref(), Ok(link), "{link}");
            let pasted = format!("Look at this 👀 {link} so good");
            assert_eq!(read(&pasted).as_deref(), Ok(link), "{pasted}");
        }
    }

    /// What Facebook adds to a link to follow who shared it and from where
    /// is left out; what says which video it is stays. The first ones are
    /// the addresses yt-dlp gave for share links in live tests (18 December
    /// 2026), with made-up tokens.
    #[test]
    fn facebook_links_are_kept_without_what_tracks_them() {
        for (link, kept) in [
            (
                "https://www.facebook.com/somepage/videos/423530896670717/?share_url=https%3A%2F%2Ffb.watch%2FaB-cD_eF12%2F",
                "https://www.facebook.com/somepage/videos/423530896670717/",
            ),
            (
                "https://www.facebook.com/somepage/videos/400049232495568/?vh=e&fs=e&mibextid=wwXIfr&rdid=AbCdEfGhIjKlMnOp&share_url=https%3A%2F%2Fwww.facebook.com%2Fshare%2Fv%2F1AbCdEfGhI%2F%3Fmibextid%3DwwXIfr",
                "https://www.facebook.com/somepage/videos/400049232495568/",
            ),
            (
                "https://www.facebook.com/somepage/videos/696669521635437/?extid=CL-UNK-UNK-UNK-AN_GK0T-GK1C&share_url=https%3A%2F%2Ffb.watch%2FaB-cD_eF12%2F",
                "https://www.facebook.com/somepage/videos/696669521635437/",
            ),
            (
                "https://m.facebook.com/watch/?v=2274446369637113&_rdr",
                "https://m.facebook.com/watch/?v=2274446369637113",
            ),
            (
                "https://www.facebook.com/watch/?v=647537299265662&ref=sharing",
                "https://www.facebook.com/watch/?v=647537299265662",
            ),
            (
                "https://www.facebook.com/reel/1195289147628387/?mibextid=rS40aB7S9Ucbxw6v#top",
                "https://www.facebook.com/reel/1195289147628387/",
            ),
            (
                "https://www.facebook.com/reel/1195289147628387?fbclid=IwAR0abc",
                "https://www.facebook.com/reel/1195289147628387",
            ),
            // What says which video it is, in the order it was written.
            (
                "https://www.facebook.com/story.php?ref=sharing&story_fbid=pfbid0Fnzhm8Uu&mibextid=abc&id=100073071055552",
                "https://www.facebook.com/story.php?story_fbid=pfbid0Fnzhm8Uu&id=100073071055552",
            ),
            (
                "https://www.facebook.com/video.php?v=10204634152394104&fref=nf",
                "https://www.facebook.com/video.php?v=10204634152394104",
            ),
            (
                "https://www.facebook.com/video/embed?video_id=10204634152394104&s=x",
                "https://www.facebook.com/video/embed?video_id=10204634152394104",
            ),
            (
                "https://www.facebook.com/plugins/video.php?href=https%3A%2F%2Fwww.facebook.com%2Fgov.sg%2Fvideos%2F10154383743583686%2F&show_text=0&width=560",
                "https://www.facebook.com/plugins/video.php?href=https%3A%2F%2Fwww.facebook.com%2Fgov.sg%2Fvideos%2F10154383743583686%2F",
            ),
            (
                "https://fb.watch/aB-cD_eF12/?mibextid=wwXIfr",
                "https://fb.watch/aB-cD_eF12/",
            ),
            // CodeRabbit's review: a way out to another site goes by where
            // the link is to, not by what's written after its "?".
            (
                "https://www.facebook.com/watch/?v=647537299265662&ref=https://www.facebook.com/flx/warn",
                "https://www.facebook.com/watch/?v=647537299265662",
            ),
        ] {
            assert_eq!(without_tracking(link), kept, "{link}");
            // And once is enough.
            assert_eq!(without_tracking(kept), kept, "{kept}");
        }
        // Not Facebook's, or the old way of linking to a video from any
        // page ("#!/..."), which is the video itself: as they were.
        for link in [
            "https://youtu.be/abc123XYZ_0?si=x1",
            "https://www.youtube.com/watch?v=abc123XYZ_0&ref=sharing",
            "https://example.com/video.mp4?share_url=x",
            "https://facebook.com.example.org/reel/1?rdid=x",
            "https://www.facebook.com/#!/video/video.php?v=274175099429670&ref=x",
            "abc123XYZ_0",
            // Facebook's ways out to another site, which "u" says.
            "https://l.facebook.com/l.php?u=https%3A%2F%2Fexample.com%2F&h=AT0abc",
            "https://lm.facebook.com/l.php?u=https%3A%2F%2Fexample.com%2F&h=AT0abc",
            "https://www.facebook.com/flx/warn/?u=https%3A%2F%2Fexample.com%2F&h=AT0abc",
        ] {
            assert_eq!(without_tracking(link), link, "{link}");
        }
        // What says which photo, post or event it is stays too: Transclip
        // keeps only videos' links, but the independent review asked that
        // no Facebook link be left pointing somewhere else.
        for (link, kept) in [
            (
                "https://www.facebook.com/photo/?fbid=123&set=a.456&ref=sharing",
                "https://www.facebook.com/photo/?fbid=123&set=a.456",
            ),
            (
                "https://www.facebook.com/groups/1/?multi_permalinks=2&rdid=x",
                "https://www.facebook.com/groups/1/?multi_permalinks=2",
            ),
            (
                "https://www.facebook.com/events/123/?event_time_id=456&mibextid=x",
                "https://www.facebook.com/events/123/?event_time_id=456",
            ),
        ] {
            assert_eq!(without_tracking(link), kept, "{link}");
        }
    }

    /// CodeRabbit's review: any Facebook page came before a video link to
    /// another site. Only links that may be to a video do; another Facebook
    /// link is still used when it's the only one.
    #[test]
    fn a_facebook_page_that_is_no_video_does_not_come_before_a_video() {
        for (text, link) in [
            (
                "Help: https://www.facebook.com/help/123456 and https://youtu.be/abc123XYZ_0",
                "https://youtu.be/abc123XYZ_0",
            ),
            (
                "https://www.facebook.com/somepage then https://www.facebook.com/reel/1195289147628387",
                "https://www.facebook.com/reel/1195289147628387",
            ),
            (
                "https://www.facebook.com/somepage/ https://www.facebook.com/somepage/videos/423530896670717/",
                "https://www.facebook.com/somepage/videos/423530896670717/",
            ),
        ] {
            assert_eq!(read(text).as_deref(), Ok(link), "{text}");
        }
        for alone in [
            "https://www.facebook.com/help/123456",
            "https://www.facebook.com/somepage",
        ] {
            assert_eq!(read(alone).as_deref(), Ok(alone), "{alone}");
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
            read("https://vimeo.com/1 https://www.facebook.com/reel/2").as_deref(),
            Ok("https://www.facebook.com/reel/2")
        );
    }

    /// The first that may be a video's: one to a YouTube video, or to
    /// another site Transclip names, before any other.
    #[test]
    fn of_links_to_several_sites_the_first_supported_video_is_used() {
        for (text, expected) in [
            (
                "https://example.com/page and https://fb.watch/abc123",
                "https://fb.watch/abc123",
            ),
            (
                "youtube.com, then fb.watch/abc123",
                "https://fb.watch/abc123",
            ),
            (
                "https://www.tiktok.com/@a/video/2 https://youtu.be/abc123XYZ_0",
                "https://youtu.be/abc123XYZ_0",
            ),
            (
                "facebook.com then https://youtu.be/abc123XYZ_0",
                "https://youtu.be/abc123XYZ_0",
            ),
            (
                "https://fb.watch/abc123 https://youtu.be/abc123XYZ_0",
                "https://fb.watch/abc123",
            ),
            (
                "https://youtu.be/abc123XYZ_0 https://fb.watch/abc123",
                "https://youtu.be/abc123XYZ_0",
            ),
        ] {
            assert_eq!(read(text).as_deref(), Ok(expected), "{text}");
        }
        assert_eq!(
            read("https://example.com/a https://example.org/b"),
            Err(UNSUPPORTED_SITE)
        );
    }

    #[test]
    fn the_command_line_hands_yt_dlp_only_links() {
        for (arg, link) in [
            ("https://fb.watch/abc123", "https://fb.watch/abc123"),
            ("fb.watch/ZMabcdefg/", "https://fb.watch/ZMabcdefg/"),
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

    const EPISODE: &str = "https://podcasts.apple.com/us/podcast/207-whitney-webb-returns/id1135137367?i=1000482637777";

    #[test]
    fn an_apple_podcasts_episode_is_read_however_its_shared() {
        for (text, link) in [
            (EPISODE, EPISODE),
            (
                "Listen to this: podcasts.apple.com/podcast/id1135137367?i=1000482637777.",
                "https://podcasts.apple.com/podcast/id1135137367?i=1000482637777",
            ),
            // The episode, not the show pasted before it.
            (
                "https://podcasts.apple.com/us/podcast/x/id1135137367 https://podcasts.apple.com/us/podcast/x/id1135137367?l=es&i=1000482637777",
                "https://podcasts.apple.com/us/podcast/x/id1135137367?l=es&i=1000482637777",
            ),
        ] {
            assert_eq!(read(text).as_deref(), Ok(link), "{text}");
        }
    }

    /// yt-dlp only knows an episode's link by its plain form.
    #[test]
    fn yt_dlp_is_given_an_episodes_link_in_the_form_it_reads() {
        let plain = "https://podcasts.apple.com/us/podcast/x/id1?i=1000482637777";
        for link in [
            plain,
            "podcasts.apple.com/us/podcast/x/id1/?i=1000482637777",
            "https://embed.podcasts.apple.com/us/podcast/x/id1?i=1000482637777&theme=dark",
            "https://podcasts.apple.com/us/podcast/x/id1#i=1000482637777",
            "https://podcasts.apple.com/us/podcast/x/id1?l=es;i=1000482637777",
        ] {
            assert_eq!(given(link).as_deref(), Ok(plain), "{link}");
        }
    }

    /// What can't be used doesn't stop what can, pasted after it.
    #[test]
    fn a_show_pasted_before_something_usable_is_passed_over() {
        let show = "https://podcasts.apple.com/us/podcast/x/id1";
        for usable in [
            "https://www.youtube.com/playlist?list=RDabc123XYZ_0",
            "https://www.facebook.com/nasa",
        ] {
            assert_eq!(read(&format!("{show} {usable}")).as_deref(), Ok(usable));
        }
    }

    #[test]
    fn an_apple_podcasts_link_with_no_episode_in_it_says_so() {
        for link in [
            "https://podcasts.apple.com/us/podcast/the-tim-dillon-show/id1135137367",
            "https://podcasts.apple.com/podcast/id1135137367?i=",
            "https://podcasts.apple.com/us/podcast/x/id1135137367?i=abc",
        ] {
            assert_eq!(read(link), Err(WHOLE_SHOW), "{link}");
            assert_eq!(plain_answer(link), Some(WHOLE_SHOW), "{link}");
        }
        for link in [
            "https://podcasts.apple.com/",
            "https://podcasts.apple.com/us/browse",
            "https://podcasts.apple.com/us/browse?i=1000482637777",
            "https://podcasts.apple.com/us/channel/wondery/id6442460105",
        ] {
            assert_eq!(read(link), Err(NOT_AN_EPISODE), "{link}");
        }
        // Apple's other sites aren't Apple Podcasts.
        assert_eq!(
            read("https://music.apple.com/us/album/x/1?i=2"),
            Err(UNSUPPORTED_SITE)
        );
    }

    #[test]
    fn an_episodes_link_is_kept_with_only_which_episode_it_is() {
        assert_eq!(
            without_tracking(&format!("{EPISODE}&t=95&itsct=podcast_box&uo=4#x")),
            EPISODE
        );
    }

    #[test]
    fn a_shows_number_and_country_come_from_its_link() {
        for (link, show) in [
            (EPISODE, Some((1135137367, "us"))),
            (
                "https://podcasts.apple.com/gb/podcast/x/id1296350485?i=1",
                Some((1296350485, "gb")),
            ),
            (
                "https://podcasts.apple.com/GB/podcast/id1296350485?i=1&t=9",
                Some((1296350485, "gb")),
            ),
            (
                "https://podcasts.apple.com/podcast/id12?i=2",
                Some((12, "us")),
            ),
            (
                "https://podcasts.apple.com/podcast/x/id12?i=2",
                Some((12, "us")),
            ),
            ("https://podcasts.apple.com/us/podcast/x/12?i=2", None),
            ("https://podcasts.apple.com/us/podcast/x/id?i=2", None),
            ("https://www.youtube.com/watch?v=abc123XYZ_0", None),
        ] {
            let found = show_of(link);
            let found = found.as_ref().map(|(id, country)| (*id, country.as_str()));
            assert_eq!(found, show, "{link}");
        }
    }

    /// An address in a program's error can hold a code that lets anyone in.
    #[test]
    fn what_a_program_says_keeps_only_the_sites_of_its_addresses() {
        for (said, kept) in [
            ("HTTP Error 404: Not Found", "HTTP Error 404: Not Found"),
            (
                "Error when loading first segment 'https://hls.example/a/0.mp4?br=9&p=CODE'\nError opening input",
                "Error when loading first segment 'https://hls.example/…'\nError opening input",
            ),
            (
                "caused by HTTPS://me:CODE@Audio.Example:8443/x?k=CODE).",
                "caused by https://audio.example/…).",
            ),
            (
                "Max retries exceeded with url: /a/CODE/x.m3u8?k=CODE (Caused by",
                "Max retries exceeded with url: (address) (Caused by",
            ),
            (
                "https://a.example/CODE,https://b.example/CODE went",
                "https://a.example/… went",
            ),
            (
                "can't open crypto+https://a.example/CODE",
                "can't open (address)",
            ),
            (
                "concat:http://a.example/CODE|x",
                "concat:http://a.example/…",
            ),
            (
                "/var/folders/x/audio.mp4: no",
                "/var/folders/x/audio.mp4: no",
            ),
            ("", ""),
        ] {
            assert_eq!(only_sites(said), kept, "{said}");
        }
    }
}
