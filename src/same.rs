//! Whether a feed is the same podcast's as another. Anyone can copy a podcast's
//! name, times and even the addresses of its sound into a feed of their own, so
//! looking the same doesn't confirm one: only Apple does, or a feed that Apple
//! has confirmed.

use crate::feed::{Feed, ends_with, same_name};
use crate::web::Address;

/// A podcast as it's known already.
pub struct Known<'a> {
    pub name: &'a str,
    /// The feed it has, if that can be read.
    pub feed: Option<&'a Feed>,
    /// The addresses that are certainly its own.
    pub confirmed: &'a [Address],
}

/// How another feed compares with that.
#[derive(Clone, Debug, PartialEq)]
pub struct Compared {
    pub episodes: usize,
    pub listed: usize,
    pub name: Option<String>,
    pub same_name: bool,
    /// How many of its sound files are the same, and of how many. None: there
    /// was nothing to compare with.
    pub same_files: Option<(usize, usize)>,
    pub confirmed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Confirmed,
    Same,
    /// It has the same name, and there was nothing else to go by.
    NameOnly,
    Different,
}

/// How many of the newest episodes of each are compared, and how many have to
/// have the same sound.
const NEWEST: usize = 50;
const ENOUGH: usize = 5;

/// Compare the feed `new`, which is at `at`, with a podcast that's known.
pub fn compare(new: &Feed, at: &Address, known: &Known) -> Compared {
    let name = new.name.as_deref().unwrap_or_default();
    let same_files = known.feed.and_then(|old| {
        let (old, new) = (newest_sounds(old), newest_sounds(new));
        let same = |a: &&str| {
            let mut others = new.iter();
            others.any(|b| ends_with(Some(a), Some(b)) || ends_with(Some(b), Some(a)))
        };
        let count = old.iter().filter(|a| same(a)).count();
        (!old.is_empty()).then_some((count, old.len()))
    });
    // As Apple calls it, or as its feed does.
    let known_as = |known: &str| same_name(known, name);
    Compared {
        episodes: new.episodes.len(),
        listed: new.listed(),
        name: new.name.clone(),
        same_name: known_as(known.name)
            || known
                .feed
                .is_some_and(|feed| feed.name.as_deref().is_some_and(known_as)),
        same_files,
        confirmed: known.confirmed.contains(at),
    }
}

/// Where the sound of a feed's newest episodes is. Those without a date count
/// as the oldest.
fn newest_sounds(feed: &Feed) -> Vec<&str> {
    let mut all: Vec<_> = feed.episodes.iter().collect();
    all.sort_by_key(|e| std::cmp::Reverse(e.released));
    let newest = all.into_iter().take(NEWEST);
    newest.filter_map(|e| e.sound.as_deref()).collect()
}

impl Compared {
    pub fn verdict(&self) -> Verdict {
        match self.same_files {
            _ if self.confirmed => Verdict::Confirmed,
            _ if !self.same_name => Verdict::Different,
            None => Verdict::NameOnly,
            Some(_) if self.same_enough() => Verdict::Same,
            Some(_) => Verdict::Different,
        }
    }

    /// Whether enough of its files are the same. A new podcast can have fewer
    /// than that altogether.
    pub fn same_enough(&self) -> bool {
        let files = self.same_files;
        files.is_some_and(|(same, of)| same >= ENOUGH.min(of))
    }
}

/// The addresses that are certainly a podcast's own: the one Apple gives, where
/// that has moved for good, and what the feed there calls itself.
pub fn confirmed_by_apple(
    apple: &str,
    moved: Option<&Address>,
    feed: Option<&Feed>,
) -> Vec<Address> {
    let own = feed.map_or(&[][..], |feed| &feed.own);
    let mut all: Vec<Address> = Address::read(apple).into_iter().collect();
    all.extend(moved.cloned());
    all.extend(own.iter().filter_map(|at| Address::read(at)));
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feed::Episode;

    /// A feed of episodes 1 to `count`, the last the newest, with their sound
    /// at `site`.
    fn feed(name: &str, site: &str, count: usize) -> Feed {
        let episode = |n: usize| Episode {
            title: format!("Episode {n}"),
            released: Some(n as i64 * 86_400),
            sound: Some(format!("https://{site}/{n}.mp3")),
            ..Episode::default()
        };
        Feed {
            name: Some(name.into()),
            episodes: (1..=count).map(episode).collect(),
            ..Feed::default()
        }
    }

    fn at(url: &str) -> Address {
        Address::read(url).unwrap()
    }

    const NEW: &str = "https://new.site.com/feed";

    fn compared(new: &Feed, old: Option<&Feed>) -> Compared {
        let known = Known {
            name: "Harbour Lights Radio",
            feed: old,
            confirmed: &[at("https://old.site.com/feed")],
        };
        compare(new, &at(NEW), &known)
    }

    #[test]
    fn four_files_are_not_enough_and_five_are() {
        let old = feed("Harbour Lights Radio", "files.site.com", 200);
        for (same, verdict) in [(4, Verdict::Different), (5, Verdict::Same)] {
            let mut new = feed("Harbour Lights Radio", "other.site.com", 200);
            for n in 0..same {
                // Through a service that counts listeners.
                new.episodes[199 - n].sound = Some(format!(
                    "https://count.com/r/files.site.com/{}.mp3",
                    200 - n
                ));
            }
            let compared = compared(&new, Some(&old));
            assert_eq!(compared.same_files, Some((same, 50)));
            assert_eq!(compared.verdict(), verdict);
            assert!(!compared.confirmed);
            // Either way round.
            let known = Known {
                name: "Harbour Lights Radio",
                feed: Some(&new),
                confirmed: &[],
            };
            let other = compare(&old, &at(NEW), &known);
            assert_eq!(other.same_files, Some((same, 50)));
        }
    }

    /// Wherever they are in the feed.
    #[test]
    fn only_the_newest_are_compared() {
        let old = feed("Harbour Lights Radio", "files.site.com", 200);
        let mut new = feed("Harbour Lights Radio", "files.site.com", 200);
        new.episodes.reverse();
        assert_eq!(compared(&new, Some(&old)).same_files, Some((50, 50)));
        // One left behind a year ago has nothing new in it.
        new.episodes.retain(|e| e.released.unwrap() <= 150 * 86_400);
        assert_eq!(compared(&new, Some(&old)).same_files, Some((0, 50)));
    }

    /// All there are will do.
    #[test]
    fn a_new_podcast_has_fewer_than_five() {
        let old = feed("Harbour Lights Radio", "files.site.com", 3);
        let new = feed("Harbour Lights Radio", "files.site.com", 3);
        assert_eq!(compared(&new, Some(&old)).verdict(), Verdict::Same);
        let two = feed("Harbour Lights Radio", "files.site.com", 2);
        assert_eq!(compared(&two, Some(&old)).verdict(), Verdict::Different);
        // One file in it doesn't make a feed this podcast's.
        let long = feed("Harbour Lights Radio", "files.site.com", 60);
        let mut one = feed("Harbour Lights Radio", "files.site.com", 60);
        one.episodes.drain(..59);
        assert_eq!(compared(&one, Some(&long)).verdict(), Verdict::Different);
        // And one with no episodes shows nothing.
        let none = feed("Harbour Lights Radio", "files.site.com", 0);
        assert_eq!(compared(&new, Some(&none)).same_files, None);
        assert_eq!(compared(&none, Some(&old)).verdict(), Verdict::Different);
    }

    #[test]
    fn the_same_files_under_another_name_look_different() {
        let old = feed("Harbour Lights Radio", "files.site.com", 60);
        let new = feed("Harbour News Daily", "files.site.com", 60);
        let compared = compared(&new, Some(&old));
        assert_eq!(
            (compared.same_name, compared.verdict()),
            (false, Verdict::Different)
        );
        assert_eq!(compared.name.as_deref(), Some("Harbour News Daily"));
        // Nor is one part the other.
        for (a, b, same) in [
            ("Harbour Lights: Part 1", "Harbour Lights: Part 2", false),
            ("Harbour Lights Radio", "harbour lights, RADIO!", true),
            ("Harbour Lights Radio", "Harbour Lights Radio 2", false),
            (
                "Harbour Lights Radio",
                "Harbour Lights Radio: The Unofficial Fan Recap",
                false,
            ),
        ] {
            let known = Known {
                name: a,
                feed: Some(&old),
                confirmed: &[],
            };
            let new = feed(b, "files.site.com", 60);
            assert_eq!(compare(&new, &at(NEW), &known).same_name, same, "{b}");
        }
    }

    #[test]
    fn with_nothing_to_compare_it_says_so() {
        let new = feed("Harbour Lights Radio", "files.site.com", 60);
        let same = compared(&new, None);
        assert_eq!((same.same_files, same.verdict()), (None, Verdict::NameOnly));
        let other = compared(&feed("Another", "files.site.com", 60), None);
        assert_eq!(other.verdict(), Verdict::Different);
        assert_eq!((same.episodes, same.listed), (60, 0));
        // Nor does it have the same name as one that has none.
        let nameless = Known {
            name: " ",
            feed: None,
            confirmed: &[],
        };
        assert!(!compare(&new, &at(NEW), &nameless).same_name);
    }

    #[test]
    fn an_address_is_confirmed_only_by_apple_or_a_confirmed_feed() {
        const APPLES: &str = "https://old.site.com/feed";
        let mut apples = feed("Harbour Lights Radio", "files.site.com", 60);
        let confirmed = |by: &[Address], new: &Feed| {
            let known = Known {
                name: "Harbour Lights Radio",
                feed: None,
                confirmed: by,
            };
            compare(new, &at(NEW), &known).confirmed
        };
        // A copy that says it's at its own address, or at Apple's.
        let mut copy = feed("Harbour Lights Radio", "files.site.com", 60);
        copy.own = vec![NEW.into(), APPLES.into()];
        let by = confirmed_by_apple(APPLES, None, Some(&apples));
        assert_eq!(by, [at(APPLES)]);
        assert!(!confirmed(&by, &copy));
        // Apple's feed says it's there, or it has gone there for good.
        apples.own = vec![
            "not an address".into(),
            "http://NEW.site.com/feed#top".into(),
        ];
        assert!(confirmed(
            &confirmed_by_apple(APPLES, None, Some(&apples)),
            &copy
        ));
        assert!(confirmed(
            &confirmed_by_apple(APPLES, Some(&at(NEW)), None),
            &copy
        ));
        // Or Apple itself does.
        assert!(confirmed(&confirmed_by_apple(NEW, None, None), &copy));
        // One that's a letter out isn't it.
        for near in [
            "https://new.site.com/Feed",
            "https://new.site.com/feed?a",
            "https://site.com/feed",
        ] {
            assert!(
                !confirmed(&confirmed_by_apple(near, None, None), &copy),
                "{near}"
            );
        }
        assert!(confirmed_by_apple("https://192.168.1.1/feed", None, None).is_empty());
        // Whatever it's called: a podcast can take another name.
        let renamed = feed("Another name", "files.site.com", 60);
        let known = Known {
            name: "Harbour Lights Radio",
            feed: None,
            confirmed: &[at(NEW)],
        };
        assert_eq!(
            compare(&renamed, &at(NEW), &known).verdict(),
            Verdict::Confirmed
        );
    }
}
