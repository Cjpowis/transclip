//! The video sites Transclip names, and telling which one a video is on: by
//! what yt-dlp says read it, or by a link's address. Videos on other sites
//! that yt-dlp can read work too; they're named by their address instead.
//! A few sites Transclip doesn't get videos from at all, by choice.

use crate::history::Place;

/// A site Transclip names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    YouTube,
    Facebook,
    ApplePodcasts,
    Instagram,
    TikTok,
    X,
    Reddit,
}

impl Platform {
    pub const ALL: [Platform; 7] = [
        Platform::YouTube,
        Platform::Facebook,
        Platform::ApplePodcasts,
        Platform::Instagram,
        Platform::TikTok,
        Platform::X,
        Platform::Reddit,
    ];

    /// The sites Transclip gets the words from. Other names are still
    /// recognised for existing History entries and error redaction.
    pub fn supported(self) -> bool {
        matches!(
            self,
            Platform::YouTube | Platform::Facebook | Platform::ApplePodcasts
        )
    }

    /// As people call it.
    pub fn name(self) -> &'static str {
        match self {
            Platform::YouTube => "YouTube",
            Platform::Facebook => "Facebook",
            Platform::ApplePodcasts => "Apple Podcasts",
            Platform::Instagram => "Instagram",
            Platform::TikTok => "TikTok",
            Platform::X => "X",
            Platform::Reddit => "Reddit",
        }
    }

    /// What yt-dlp's names for the parts of it that read this site start
    /// with, in lower case and without colons: "Youtube", "FacebookReel",
    /// "apple:podcasts" and so on.
    fn extractors(self) -> &'static str {
        match self {
            Platform::YouTube => "youtube",
            Platform::Facebook => "facebook",
            Platform::ApplePodcasts => "applepodcasts",
            Platform::Instagram => "instagram",
            Platform::TikTok => "tiktok",
            Platform::X => "twitter",
            Platform::Reddit => "reddit",
        }
    }

    /// Its addresses. Any address that ends in one of these, after a dot, is
    /// its too: "vm.tiktok.com", "old.reddit.com".
    fn hosts(self) -> &'static [&'static str] {
        match self {
            Platform::YouTube => &[
                "youtube.com",
                "youtu.be",
                "youtube-nocookie.com",
                "youtubekids.com",
            ],
            Platform::Facebook => &["facebook.com", "fb.watch", "fb.com"],
            Platform::ApplePodcasts => &["podcasts.apple.com"],
            Platform::Instagram => &["instagram.com", "instagr.am"],
            Platform::TikTok => &["tiktok.com"],
            Platform::X => &["x.com", "twitter.com"],
            Platform::Reddit => &["reddit.com", "redd.it"],
        }
    }

    /// The site yt-dlp's extractor reads, from its key ("Youtube",
    /// "FacebookReel") or its name in messages ("youtube", "facebook:reel"),
    /// in any case.
    pub fn from_extractor(key: &str) -> Option<Platform> {
        let key = key.to_ascii_lowercase().replace(':', "");
        Platform::ALL
            .into_iter()
            .find(|p| key.starts_with(p.extractors()))
    }

    /// The site an address is on, given in lower case without its port:
    /// "www.youtube.com", "vm.tiktok.com".
    pub fn from_host(host: &str) -> Option<Platform> {
        Platform::ALL.into_iter().find(|p| on_any(host, p.hosts()))
    }
}

/// Whether an address is Apple's own.
pub fn is_apples(host: &str) -> bool {
    on_any(host, &["apple.com"])
}

/// Whether an address is one of `sites`, or under one ("vm.tiktok.com" under
/// "tiktok.com"). Given in lower case, without its port.
fn on_any(host: &str, sites: &[&str]) -> bool {
    let host = host.strip_suffix('.').unwrap_or(host);
    sites.iter().any(|site| {
        host.strip_suffix(site)
            .is_some_and(|before| before.is_empty() || before.ends_with('.'))
    })
}

/// A site Transclip doesn't get videos from, by choice: links to it are
/// refused before yt-dlp is asked, and so is a video on it that another
/// link leads to.
struct Refused {
    /// What's said instead.
    answer: &'static str,
    hosts: &'static [&'static str],
    /// What yt-dlp's names for the parts of it that read this site start
    /// with, in lower case.
    extractors: &'static str,
}

const REFUSED: [Refused; 3] = [
    Refused {
        answer: "Transclip doesn't get videos from Vimeo.",
        hosts: &["vimeo.com"],
        extractors: "vimeo",
    },
    Refused {
        answer: "Transclip doesn't get videos from Dailymotion.",
        hosts: &["dailymotion.com", "dai.ly"],
        extractors: "dailymotion",
    },
    Refused {
        answer: "Transclip doesn't get videos from Twitch.",
        hosts: &["twitch.tv"],
        extractors: "twitch",
    },
];

/// What's said for an address on a site Transclip doesn't get videos from.
pub fn refused_host(host: &str) -> Option<&'static str> {
    REFUSED
        .iter()
        .find(|r| on_any(host, r.hosts))
        .map(|r| r.answer)
}

/// The same for a link that starts "http://" or "https://".
pub fn refused_link(link: &str) -> Option<&'static str> {
    refused_host(&host_of(link)?)
}

/// The same for a video one of yt-dlp's extractors read, by its key
/// ("TwitchVod") or its name in messages ("twitch:vod"), in any case.
pub fn refused_extractor(key: &str) -> Option<&'static str> {
    let key = key.to_ascii_lowercase();
    REFUSED
        .iter()
        .find(|r| key.starts_with(r.extractors))
        .map(|r| r.answer)
}

/// Where a video is from: a site Transclip names, or another site, by its
/// address ("example.com").
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Site {
    Known(Platform),
    Other(String),
    /// None: it's a person's own file.
    Own,
}

impl Site {
    /// The site a link is to, by its address. None if it isn't a link that
    /// starts "http://" or "https://".
    pub fn of_link(link: &str) -> Option<Site> {
        let host = host_of(link)?;
        Some(match Platform::from_host(&host) {
            Some(p) => Site::Known(p),
            None => Site::Other(host.strip_prefix("www.").unwrap_or(&host).to_string()),
        })
    }

    /// The site of a video yt-dlp looked up: by the extractor that read it,
    /// or else by its address, or the link it was given.
    pub fn of_video(extractor: Option<&str>, url: &str, link: &str) -> Site {
        extractor
            .and_then(Platform::from_extractor)
            .map(Site::Known)
            .or_else(|| Site::of_link(url))
            .or_else(|| Site::of_link(link))
            // A bare YouTube id, which yt-dlp takes for a link.
            .unwrap_or(Site::Known(Platform::YouTube))
    }

    pub fn is_youtube(&self) -> bool {
        *self == Site::Known(Platform::YouTube)
    }

    /// "TikTok", or "example.com".
    pub fn name(&self) -> &str {
        match self {
            Site::Known(p) => p.name(),
            Site::Other(host) => host,
            Site::Own => "Your own file",
        }
    }

    /// "TikTok's automatic transcript", or "the site's automatic transcript"
    /// for a site not named here.
    pub fn automatic_transcript(&self) -> String {
        match self {
            // Its name ends in an s already.
            Site::Known(p @ Platform::ApplePodcasts) => {
                format!("{}' automatic transcript", p.name())
            }
            Site::Known(p) => format!("{}'s automatic transcript", p.name()),
            Site::Other(_) | Site::Own => "the site's automatic transcript".into(),
        }
    }

    /// What one of the things on it is called: "episode" or "video".
    pub fn noun(&self) -> &'static str {
        match self {
            Site::Known(Platform::ApplePodcasts) => "episode",
            Site::Own => "file",
            _ => "video",
        }
    }

    pub fn is_podcasts(&self) -> bool {
        *self == Site::Known(Platform::ApplePodcasts)
    }

    /// The places its words can come from, in the order they're tried.
    pub fn places(&self) -> &'static [Place] {
        match self {
            Site::Known(Platform::ApplePodcasts) => &[Place::Captions, Place::Here],
            Site::Own => &[Place::Here],
            _ => &[Place::Captions, Place::Auto, Place::Here],
        }
    }

    /// What the words published with it are called, in the middle of a
    /// sentence.
    pub fn own_words(&self) -> &'static str {
        match self.is_podcasts() {
            true => "the publisher's transcript",
            false => "the video's own captions",
        }
    }

    /// "TikTok", or "the site", in the middle of a sentence.
    pub fn called(&self) -> &str {
        match self {
            Site::Known(p) => p.name(),
            Site::Other(_) => "the site",
            Site::Own => "your file",
        }
    }
}

/// The start of a sentence: its first letter a capital.
pub fn capitalised(words: &str) -> String {
    let mut chars = words.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// A link's address, in lower case, without its port or anything before an
/// "@" ("user@host"). None if it doesn't start "http://" or "https://".
pub fn host_of(link: &str) -> Option<String> {
    let lower = link.trim().to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.rsplit('@').next().unwrap_or(authority);
    let host = match host.rsplit_once(':') {
        Some((host, port)) if port.bytes().all(|b| b.is_ascii_digit()) => host,
        _ => host,
    };
    (!host.is_empty()).then(|| host.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_site_is_known_by_its_addresses() {
        for (host, platform) in [
            ("youtube.com", Platform::YouTube),
            ("www.youtube.com", Platform::YouTube),
            ("m.youtube.com", Platform::YouTube),
            ("music.youtube.com", Platform::YouTube),
            ("youtu.be", Platform::YouTube),
            ("www.youtube-nocookie.com", Platform::YouTube),
            ("www.youtubekids.com", Platform::YouTube),
            ("www.facebook.com", Platform::Facebook),
            ("m.facebook.com", Platform::Facebook),
            ("fb.watch", Platform::Facebook),
            ("podcasts.apple.com", Platform::ApplePodcasts),
            ("www.instagram.com", Platform::Instagram),
            ("instagr.am", Platform::Instagram),
            ("www.tiktok.com", Platform::TikTok),
            ("vm.tiktok.com", Platform::TikTok),
            ("vt.tiktok.com", Platform::TikTok),
            ("x.com", Platform::X),
            ("twitter.com", Platform::X),
            ("mobile.twitter.com", Platform::X),
            ("www.reddit.com", Platform::Reddit),
            ("old.reddit.com", Platform::Reddit),
            ("redd.it", Platform::Reddit),
            ("v.redd.it", Platform::Reddit),
            ("youtube.com.", Platform::YouTube),
        ] {
            assert_eq!(Platform::from_host(host), Some(platform), "{host}");
        }
    }

    #[test]
    fn an_address_that_only_looks_like_a_sites_is_not_it() {
        for host in [
            "notyoutube.com",
            "youtube.com.example.com",
            "fox.com",
            "myx.com",
            "netflix.com",
            "example.com",
            // Refused, not named.
            "vimeo.com",
            "dai.ly",
            "www.twitch.tv",
            "",
        ] {
            assert_eq!(Platform::from_host(host), None, "{host}");
        }
    }

    #[test]
    fn vimeo_dailymotion_and_twitch_are_refused_however_they_are_reached() {
        for host in [
            "vimeo.com",
            "player.vimeo.com",
            "www.dailymotion.com",
            "dai.ly",
            "www.twitch.tv",
            "clips.twitch.tv",
            "m.twitch.tv.",
        ] {
            assert!(refused_host(host).is_some(), "{host}");
        }
        for host in [
            "notvimeo.com",
            "vimeo.co",
            "twitch.tv.example.com",
            "www.youtube.com",
        ] {
            assert_eq!(refused_host(host), None, "{host}");
        }
        assert_eq!(
            refused_link("https://WWW.Twitch.tv/videos/1234567890"),
            Some("Transclip doesn't get videos from Twitch.")
        );
        assert_eq!(refused_link("twitch.tv/videos/1"), None);
        for (key, site) in [
            ("Vimeo", "Vimeo"),
            ("vimeo:ondemand", "Vimeo"),
            ("Dailymotion", "Dailymotion"),
            ("TwitchVod", "Twitch"),
            ("twitch:clips", "Twitch"),
        ] {
            assert_eq!(
                refused_extractor(key),
                Some(format!("Transclip doesn't get videos from {site}.").as_str()),
                "{key}"
            );
        }
        for key in ["Youtube", "TikTok", "Generic"] {
            assert_eq!(refused_extractor(key), None, "{key}");
        }
    }

    #[test]
    fn each_site_is_known_by_what_yt_dlp_says_read_it() {
        for (key, platform) in [
            ("Youtube", Platform::YouTube),
            ("youtube:tab", Platform::YouTube),
            ("Facebook", Platform::Facebook),
            ("FacebookReel", Platform::Facebook),
            ("ApplePodcasts", Platform::ApplePodcasts),
            ("apple:podcasts", Platform::ApplePodcasts),
            ("Instagram", Platform::Instagram),
            ("TikTok", Platform::TikTok),
            ("TikTokVM", Platform::TikTok),
            ("Twitter", Platform::X),
            ("twitter:broadcast", Platform::X),
            ("Reddit", Platform::Reddit),
        ] {
            assert_eq!(Platform::from_extractor(key), Some(platform), "{key}");
        }
        for key in ["Generic", "BiliBili", "XHamster", "Vimeo", "TwitchVod", ""] {
            assert_eq!(Platform::from_extractor(key), None, "{key}");
        }
    }

    #[test]
    fn a_link_says_which_site_it_is_on() {
        assert_eq!(
            Site::of_link("https://vm.tiktok.com/ZMabc/"),
            Some(Site::Known(Platform::TikTok))
        );
        assert_eq!(
            Site::of_link("HTTPS://WWW.Example.com:8080/a.mp4"),
            Some(Site::Other("example.com".into()))
        );
        assert_eq!(
            Site::of_link("https://youtube.com@example.com/watch?v=abc123XYZ_0"),
            Some(Site::Other("example.com".into()))
        );
        assert_eq!(Site::of_link("youtu.be/abc123XYZ_0"), None);
        assert_eq!(Site::of_link("abc123XYZ_0"), None);
        assert_eq!(Site::of_link("https:///nothing"), None);
    }

    #[test]
    fn a_videos_site_goes_by_what_read_it_first() {
        let tiktok = "https://www.tiktok.com/@nasa/video/7106594312292453675";
        assert_eq!(
            Site::of_video(Some("TikTok"), "https://example.com/x", tiktok),
            Site::Known(Platform::TikTok)
        );
        assert_eq!(
            Site::of_video(Some("Generic"), "https://example.com/x.mp4", tiktok),
            Site::Other("example.com".into())
        );
        assert_eq!(
            Site::of_video(None, "abc123XYZ_0", "https://youtu.be/abc123XYZ_0"),
            Site::Known(Platform::YouTube)
        );
        assert_eq!(
            Site::of_video(None, "abc123XYZ_0", "abc123XYZ_0"),
            Site::Known(Platform::YouTube)
        );
    }

    #[test]
    fn a_site_not_named_here_is_called_the_site() {
        let other = Site::Other("example.com".into());
        assert_eq!(other.name(), "example.com");
        assert_eq!(other.called(), "the site");
        assert_eq!(
            other.automatic_transcript(),
            "the site's automatic transcript"
        );
        let x = Site::Known(Platform::X);
        assert_eq!(x.automatic_transcript(), "X's automatic transcript");
        assert_eq!(
            capitalised(&other.automatic_transcript()),
            "The site's automatic transcript"
        );
    }
}
