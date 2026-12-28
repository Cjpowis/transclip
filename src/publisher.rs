//! A podcast's own transcript of an episode: finding where it's published,
//! choosing one, and checking it before it's used. The wrong words, or part of
//! them given as all, would be worse than none, so each way it can go wrong has
//! a reason of its own, and the episode is transcribed here instead.

use std::cell::Cell;
use std::time::{Duration, Instant};

use crate::checking::{Say, Step, Verdict, Went};
use crate::feed::{self, Episode, Feed, Listed, Match, Wanted};
use crate::podcasts::{self, Facts, Heard, Podcast, Podcasts, Source, Whose};
use crate::same::{self, Compared, Known};
use crate::text::{self, Timed};
use crate::web::{self, Address, Ask, Found, Trouble};
use crate::ytdlp::base_lang;
use crate::{captions, cleanup, links};

/// The most each may be, in bytes, once unpacked.
const LOOKUP: usize = 1024 * 1024;
const FEED: usize = 64 * 1024 * 1024;
const TRANSCRIPT: usize = 10 * 1024 * 1024;

/// The most transcripts of one episode that are fetched to find a good one.
const TRIED: usize = 4;

/// Why a podcast's own transcript wasn't used.
#[derive(Clone, Debug, PartialEq)]
pub enum Why {
    NotListed,
    OtherFormat,
    Empty,
    Unreadable,
    /// It stops at `at` seconds, in an episode `of` seconds long.
    Incomplete {
        at: f32,
        of: f64,
    },
    /// Its first caption is at `at` seconds.
    StartsLate {
        at: f32,
    },
    WrongTimes,
    Summary,
    NotInFeed,
    /// More than one episode in the feed could be it.
    Unsure,
    FeedUnread,
    /// Apple doesn't say where the feed is.
    NoFeed,
    Proxy,
    /// Apple didn't answer, as someone waits to hear.
    Unasked,
    NotFetched,
    /// By a person, for this podcast.
    TurnedOff,
}

impl Why {
    /// In a word or two, for the right of its row.
    pub fn right(&self) -> &'static str {
        match self {
            Why::NotListed => "none",
            Why::OtherFormat => "other format",
            Why::Empty => "empty",
            Why::Unreadable => "unreadable",
            Why::Incomplete { .. } | Why::StartsLate { .. } => "incomplete",
            Why::WrongTimes => "wrong times",
            Why::Summary => "a summary",
            Why::NotInFeed => "not in feed",
            Why::Unsure => "no clear match",
            Why::FeedUnread | Why::NoFeed | Why::Proxy | Why::Unasked => "couldn't check",
            Why::NotFetched => "couldn't fetch",
            Why::TurnedOff => "turned off",
        }
    }

    /// In a sentence, for the line under it.
    pub fn line(&self) -> String {
        match self {
            Why::NotListed => "This podcast doesn't list one for this episode.",
            Why::OtherFormat => "It's only published in a format Transclip can't use yet.",
            Why::Empty => "The podcast's transcript is empty.",
            Why::Unreadable => "What the podcast links to isn't text that can be read.",
            Why::Incomplete { at, of } => {
                let (at, of) = (text::clock(f64::from(*at)), text::clock(*of));
                return format!("It stops at {at} of {of}, so it wasn't used.");
            }
            Why::StartsLate { at } => {
                let at = text::clock(f64::from(*at));
                return format!("It only starts at {at}, so it wasn't used.");
            }
            Why::WrongTimes => "Its times don't fit the episode, so it wasn't used.",
            Why::Summary => "It's too short to be the whole episode, so it wasn't used.",
            Why::NotInFeed => "This episode isn't in the podcast's public feed.",
            Why::Unsure => "Transclip couldn't be sure which episode in the feed this is.",
            Why::FeedUnread => "The podcast's feed couldn't be read, so there may still be one.",
            Why::NoFeed => "Apple doesn't say where this podcast's feed is.",
            Why::Proxy => "A proxy is set, so Transclip can't check that the feed is safe to open.",
            Why::Unasked => "Apple's podcast directory didn't answer.",
            Why::NotFetched => "The transcript couldn't be downloaded.",
            Why::TurnedOff => "Turned off for this podcast, in Podcast sources.",
        }
        .into()
    }
}

/// A transcript that passed.
#[derive(Debug)]
pub struct Words {
    pub items: Vec<Timed>,
    pub language: Option<String>,
    /// When its last caption ends, in seconds. It isn't said to be complete:
    /// nothing here shows that.
    pub runs_to: f32,
}

/// What a podcast's feed had to say of an episode.
#[derive(Debug)]
pub struct Answer {
    pub words: Result<Words, Why>,
    /// The language the podcast says it's in, if its feed was read.
    pub language: Option<String>,
    /// The YouTube video it lists for the episode, by its id.
    pub video: Option<String>,
    /// If it didn't come from the first address, as it should have.
    pub instead: Option<Instead>,
    /// Whether that's certainly the podcast's own address.
    pub confirmed: bool,
}

/// That an address was used in place of the one that comes first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Instead {
    /// Whose comes first, and why it wasn't that.
    pub first: Whose,
    pub how: How,
    /// Whose was used.
    pub used: Whose,
}

/// What was wrong with the one that comes first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    Unread,
    /// The episode isn't there.
    Lacks,
    /// Something's like it, and it isn't certain: somebody's own feed can have
    /// its sound somewhere else.
    Unsure,
}

impl Instead {
    pub fn line(self) -> String {
        let (first, used) = match (self.first, self.used) {
            (Whose::You, Whose::Apple) => ("Your", "Apple's"),
            (Whose::You, Whose::You) => ("Your", "another of yours"),
            (Whose::Apple, _) => ("Apple's", "yours"),
        };
        let how = match self.how {
            How::Unread => "didn't answer",
            How::Lacks => "doesn't have this episode",
            How::Unsure => "couldn't be matched to this episode",
        };
        format!("{first} address {how}, so {used} was used.")
    }
}

impl Answer {
    pub fn without(why: Why) -> Answer {
        Answer {
            words: Err(why),
            language: None,
            video: None,
            instead: None,
            confirmed: true,
        }
    }
}

/// Something that fetches an address, up to so many bytes.
type Get<'a> = &'a dyn Fn(&str, usize) -> Result<Vec<u8>, Trouble>;

/// Whether it's time to give up.
type Over<'a> = &'a dyn Fn() -> bool;

/// Leaves time for this many more after what's asked for next.
type Limit<'a> = &'a dyn Fn(usize);

/// How long one address may take, if there's another to go to.
const EACH: Duration = Duration::from_secs(8);

/// How long this one may take, with so much time `left` and so many more to go
/// to: Apple's comes last, and is the likeliest to work.
fn share(left: Duration, more: usize) -> Duration {
    match more {
        0 => left,
        more => EACH.min(left / (more as u32 + 1)),
    }
}

/// How often an address can fail in a row before it's no longer waited for
/// when there's a transcript already, only to compare them; and for how long,
/// in seconds, as it can come back.
pub const FAILING: u32 = 2;
const GIVEN_UP_ON: i64 = 24 * 60 * 60;

/// How long an address from Apple is used for before Apple's asked again, in
/// seconds. It's asked sooner if there's any trouble with it.
const FRESH: i64 = 7 * 24 * 60 * 60;

/// An episode to look for.
pub struct Look<'a> {
    /// Apple's number for the podcast.
    pub show: u64,
    /// Which country's Apple Podcasts the link is to ("gb").
    pub country: &'a str,
    pub wanted: &'a Wanted,
    /// The language asked for, if one was.
    pub lang: Option<&'a str>,
    /// Even if the podcast is turned off: it was chosen for this episode.
    pub anyway: bool,
}

/// The transcript a podcast lists for an episode, if it's a good one: in the
/// language asked for if there is one, or the podcast's. Its feed is where a
/// person has said, or it's known to be, or Apple says.
pub fn go_through(look: &Look, podcasts: &Podcasts, ask: &Ask) -> Answer {
    let until = Cell::new(ask.until);
    let limit = |more: usize| {
        let now = Instant::now();
        let left = ask.until.saturating_duration_since(now);
        until.set(now + share(left, more));
    };
    let now_asking = || Ask {
        until: until.get(),
        stop: ask.stop,
    };
    let get = |at: &str, most| web::get(at, most, &now_asking());
    let over = || now_asking().over();
    let now = podcasts::now();
    let (answer, heard) = go_through_with((&get, &over, &limit), look, podcasts, now);
    // Nothing's written down of one that's been stopped.
    if let Some(heard) = heard
        && !(ask.stop)()
    {
        cleanup::deliver(|| podcasts.note_at(look.show, &heard, now));
    }
    answer
}

/// How an address went.
struct Tried {
    whose: Whose,
    /// None: Apple didn't say.
    at: Option<String>,
    answer: Answer,
}

impl Tried {
    /// Whether there was a feed there.
    fn read(&self) -> bool {
        !matches!(
            self.answer.words,
            Err(Why::FeedUnread | Why::NoFeed | Why::Proxy)
        )
    }
}

/// The same, with what's to be noted of the podcast, if anyone was asked.
///
/// Its addresses are tried in order until one has a transcript that passes.
/// That's the end of it if the address is certainly the podcast's own. If not,
/// anyone could have written it, so one that is gets to say otherwise.
fn go_through_with(
    (get, over, limit): (Get, Over, Limit),
    look: &Look,
    podcasts: &Podcasts,
    now: i64,
) -> (Answer, Option<Heard>) {
    let known = podcasts.one(look.show);
    if known.as_ref().is_some_and(|k| !k.on) && !look.anyway {
        return (Answer::without(Why::TurnedOff), None);
    }
    let mut heard = Heard {
        country: look.country.into(),
        ..Heard::default()
    };
    let apple = |heard: &mut Heard| {
        let says = apple_says(get, look.show, look.country)?;
        heard.name = says.name;
        heard.apple = Some(says.feed.clone());
        Ok(says.feed)
    };
    // One that has stopped answering may have moved.
    let fresh = |s: &Source| {
        let lately = s.asked.is_some_and(|at| (0..FRESH).contains(&(now - at)));
        lately && s.failures < FAILING
    };
    let read = |at: &str, confirmed: bool, heard: &mut Heard| {
        let (mut answer, facts) = look_with((get, over), at, look.wanted, look.lang, confirmed);
        // One that may be anybody's shows no video, and only says what language
        // its own words are in.
        answer.video = answer.video.filter(|_| confirmed);
        if answer.words.is_err() {
            answer.language = answer.language.filter(|_| confirmed);
        }
        answer.confirmed = confirmed;
        // With a proxy it wasn't tried.
        if !matches!(answer.words, Err(Why::Proxy)) {
            heard.feeds.push((at.into(), facts));
        }
        answer
    };

    // Apple's, if it isn't known yet, is None.
    let of_apple = |s: &Source| s.whose == Whose::Apple;
    let mut order: Vec<Option<Source>> =
        known.map_or_else(Vec::new, |k| k.now.into_iter().map(Some).collect());
    let apples = order.iter().flatten().find(|s| of_apple(s));
    let apples = apples.map(|s| s.url.clone());
    if apples.is_none() {
        order.push(None);
    }
    let mut asked = false;
    let mut tried: Vec<Tried> = Vec::new();
    // Which of those is used, and whether that's certain.
    let mut used: Option<usize> = None;
    let last = order.len() - 1;
    for (i, source) in order.into_iter().enumerate() {
        let whose = source.as_ref().map_or(Whose::Apple, |s| s.whose);
        let confirmed = whose == Whose::Apple
            || source
                .as_ref()
                .is_some_and(|s| s.confirmed || apples.as_ref() == Some(&s.url));
        let failing = source.as_ref().is_some_and(|s| {
            let lately = |at| (0..GIVEN_UP_ON).contains(&(now - at));
            s.failures >= FAILING && s.tried_at.is_some_and(lately)
        });
        if used.is_some() && (!confirmed || failing) {
            continue;
        }
        limit(0);
        if over() {
            break;
        }
        limit((last - i).max(usize::from(used.is_some())));
        let at = match source {
            Some(s) if whose == Whose::You || fresh(&s) => Ok(s.url),
            old => {
                asked = true;
                apple(&mut heard).or_else(|why: Why| old.map(|s| s.url).ok_or(why))
            }
        };
        if tried.iter().any(|t| t.at.as_ref() == at.as_ref().ok()) {
            continue;
        }
        let answer = match &at {
            Ok(at) => read(at, confirmed, &mut heard),
            Err(why) => Answer::without(why.clone()),
        };
        let passed = answer.words.is_ok();
        tried.push(Tried {
            whose,
            at: at.ok(),
            answer,
        });
        if passed {
            used = Some(tried.len() - 1);
            if confirmed {
                break;
            }
        }
    }
    limit(0);
    // Before it's said there's none: it may have moved, and left behind a feed
    // that isn't added to, or whose files are gone. Asking is nothing beside
    // transcribing.
    let proxy = tried
        .iter()
        .any(|t| matches!(t.answer.words, Err(Why::Proxy)));
    if used.is_none()
        && !asked
        && !proxy
        && !over()
        && let Ok(new) = apple(&mut heard)
        && !tried.iter().any(|t| t.at.as_ref() == Some(&new))
    {
        let there = Tried {
            whose: Whose::Apple,
            answer: read(&new, true, &mut heard),
            at: Some(new),
        };
        let old = tried.iter().position(|t| t.whose == Whose::Apple);
        let at = old.unwrap_or(tried.len());
        // One that can't be read says less than one that could.
        if there.read() || old.is_none() {
            used = there.answer.words.is_ok().then_some(at);
            tried.splice(at..tried.len().min(at + 1), [there]);
        }
    }
    let instead = used
        .filter(|used| *used > 0)
        .and_then(|used| match tried[0].answer.words {
            Err(Why::NotInFeed) => Some((used, How::Lacks)),
            Err(Why::Unsure) => Some((used, How::Unsure)),
            _ if !tried[0].read() => Some((used, How::Unread)),
            _ => None,
        })
        .map(|(used, how)| Instead {
            first: tried[0].whose,
            how,
            used: tried[used].whose,
        });
    // Why there's none is for the first that could be read to say.
    let says = used.or_else(|| tried.iter().position(Tried::read));
    let says = says.unwrap_or(0);
    let video = tried.iter().find_map(|t| t.answer.video.clone());
    let language = tried.iter().find_map(|t| t.answer.language.clone());
    let answer = match says < tried.len() {
        true => {
            let Tried { at, answer, .. } = tried.swap_remove(says);
            // What's kept of the podcast is what the last feed said.
            if let Some(n) = heard
                .feeds
                .iter()
                .position(|(url, _)| Some(url) == at.as_ref())
            {
                let this = heard.feeds.remove(n);
                heard.feeds.push(this);
            }
            answer
        }
        false => Answer::without(Why::FeedUnread),
    };
    let answer = Answer {
        video: answer.video.or(video),
        language: answer.language.or(language),
        instead,
        ..answer
    };
    heard.last = Some(match &answer.words {
        Ok(_) => "passed",
        Err(why) => why.right(),
    });
    (answer, Some(heard))
}

/// What Apple's public lookup says of a podcast.
#[derive(Clone, Debug, PartialEq)]
pub struct AppleSays {
    pub feed: String,
    pub name: Option<String>,
}

fn apple_says(get: Get, show: u64, country: &str) -> Result<AppleSays, Why> {
    let (feed, name) = ask_apple(get, show, country)?;
    Ok(AppleSays {
        feed: feed.ok_or(Why::NoFeed)?,
        name,
    })
}

/// Where a podcast's feed is, and its name, if Apple says.
fn ask_apple(get: Get, show: u64, country: &str) -> Result<(Option<String>, Option<String>), Why> {
    let address = format!("https://itunes.apple.com/lookup?id={show}&country={country}");
    let answer = get(&address, LOOKUP).map_err(feed_trouble)?;
    let said: serde_json::Value = serde_json::from_slice(&answer).map_err(|_| Why::FeedUnread)?;
    let found = &said["results"][0];
    let text = |of: &str| found[of].as_str().map(str::to_string);
    // Only one that could be asked for: it takes the place of one that worked.
    // Written as yours are, so that the same one is known for the same.
    let feed = text("feedUrl").and_then(|at| Address::read(&at));
    Ok((feed.map(|at| at.url()), text("collectionName")))
}

/// What the feed at `feed` has of an episode, and what it says of itself, if
/// it could be read.
fn look_with(
    (get, over): (Get, Over),
    feed: &str,
    wanted: &Wanted,
    lang: Option<&str>,
    confirmed: bool,
) -> (Answer, Option<Facts>) {
    let feed = match read_feed(get, over, feed) {
        Ok(feed) => feed,
        Err(why) => return (Answer::without(why), None),
    };
    let own = language(feed.language.as_deref());
    let mut video = None;
    let find = if confirmed {
        feed::find
    } else {
        feed::find_strictly
    };
    let words = match find(&feed.episodes, wanted) {
        Match::One(i) => {
            let episode = &feed.episodes[i];
            video = youtube(&feed.episodes, i);
            let length = wanted.length.or(episode.length);
            best(
                (get, over),
                &episode.transcripts,
                length,
                lang,
                own.as_deref(),
            )
        }
        Match::NotThere => Err(Why::NotInFeed),
        Match::Unsure => Err(Why::Unsure),
    };
    let facts = facts_of(&feed, confirmed);
    let answer = Answer {
        words,
        language: own,
        video,
        instead: None,
        confirmed,
    };
    (answer, Some(facts))
}

/// What a test of a podcast does.
pub const TEST: &[Step] = &[
    ("Ask Apple for the address", "Address"),
    ("Read the feed", "Feed"),
    ("Count the transcripts listed", "Transcripts listed"),
    ("Open the newest one, and check it", "Newest one"),
];

/// And looking for its address again.
pub const LOOK_AGAIN: &[Step] = &[
    ("Ask Apple for the address", "Address"),
    ("Read the feed", "Feed"),
];

/// Said when Apple's directory can't be asked, or doesn't say.
fn apples_trouble(why: &Why) -> String {
    match why {
        Why::NoFeed | Why::Proxy => why.line(),
        _ => "Apple's podcast directory didn't answer.".into(),
    }
}

/// And when a feed can't be read, as someone waits to hear.
fn feeds_trouble(why: &Why) -> String {
    match why {
        Why::Proxy => why.line(),
        _ => "The podcast's feed can't be read just now.".into(),
    }
}

/// Try an address of a podcast's, the first if it isn't said which, and its
/// newest transcript, saying each step. With the verdict goes what's to be
/// noted, which has no new address.
pub fn test(podcast: &Podcast, which: Option<&Source>, say: Say, ask: &Ask) -> (Verdict, Heard) {
    let get = |at: &str, most| web::get(at, most, ask);
    test_with((&get, &|| ask.over()), podcast, which, say)
}

fn test_with(
    (get, over): (Get, Over),
    podcast: &Podcast,
    which: Option<&Source>,
    say: Say,
) -> (Verdict, Heard) {
    let mut heard = Heard {
        country: podcast.country.clone(),
        ..Heard::default()
    };
    let known = which.or(podcast.now.first());
    let apples = podcast.now.iter().find(|s| s.whose == Whose::Apple);
    let says = apple_says(get, podcast.show, &podcast.country);
    let new = says
        .as_ref()
        .is_ok_and(|says| apples.is_none_or(|a| a.url != says.feed));
    say(match &says {
        Ok(_) if new => Went::Badly("a new one".into()),
        Ok(_) => Went::Well("the same as before".into()),
        Err(Why::NoFeed) => Went::Badly("Apple doesn't say".into()),
        Err(_) => Went::Badly("couldn't ask".into()),
    });
    let at = match (known, &says) {
        (Some(known), _) => known.url.clone(),
        (None, Ok(says)) => says.feed.clone(),
        (None, Err(why)) => return (Verdict::Bad(apples_trouble(why)), heard),
    };
    let feed = match read_feed(get, over, &at) {
        Ok(feed) => feed,
        Err(why) => {
            say(Went::Badly("can't be read".into()));
            if why != Why::Proxy {
                heard.feeds.push((at, None));
            }
            return (Verdict::Bad(feeds_trouble(&why)), heard);
        }
    };
    let sure = known.is_none_or(|s| s.whose == Whose::Apple || s.confirmed);
    let facts = facts_of(&feed, sure);
    say(Went::Well(episodes(facts.episodes)));
    let (listed, of) = (facts.listed, facts.episodes);
    heard.feeds.push((at, Some(facts)));
    let working = |more: &str| Verdict::Good(format!("Working. {more}"));
    let listing = feed.episodes.iter().filter(|e| !e.transcripts.is_empty());
    // Undated ones count as the oldest, and the first of those alike.
    let newest = listing.rev().max_by_key(|e| e.released);
    let Some(newest) = newest else {
        say(Went::Well("none".into()));
        return (working("It doesn't list any transcripts."), heard);
    };
    let (listed, of) = (text::thousands(listed), text::thousands(of));
    say(Went::Well(format!("{listed} of {of}")));
    let own = language(feed.language.as_deref());
    let passed = best(
        (get, over),
        &newest.transcripts,
        newest.length,
        None,
        own.as_deref(),
    );
    let verdict = match (passed, says) {
        (Ok(words), says) => {
            let count: usize = words
                .items
                .iter()
                .map(|i| i.text.split_whitespace().count())
                .sum();
            let count = text::thousands(count);
            say(Went::Well(format!("passed its checks · {count} words")));
            match says {
                Ok(_) if new => {
                    working("Apple has a new address for it. Look for the address again to use it.")
                }
                Ok(_) => working("Nothing needed changing."),
                Err(why) => working(&apples_trouble(&why)),
            }
        }
        (Err(why), _) => {
            say(Went::Badly(why.right().into()));
            Verdict::Look(format!(
                "The feed works, but its newest transcript didn't pass. {}",
                why.line()
            ))
        }
    };
    (verdict, heard)
}

/// The same, when a person's own address comes first.
pub const LOOK_AGAIN_FROM_YOURS: &[Step] = &[
    ("Read the feed at yours", "Yours"),
    ("Ask Apple for the address", "Apple's address"),
    ("Read the feed there", "Apple's feed"),
];

/// What looking again came to.
#[derive(Debug)]
pub struct Looked {
    pub verdict: Verdict,
    pub heard: Heard,
    /// Yours goes on not answering, and Apple's does: how many transcripts
    /// that lists.
    pub offer: Option<usize>,
}

/// Ask Apple where a podcast's feed is, and read that, saying each step. With
/// the verdict goes what's to be noted: its new address, if it has one that
/// works.
pub fn look_again(podcast: &Podcast, say: Say, ask: &Ask) -> Looked {
    let find = |at: &str, most| web::find(at, most, ask);
    look_again_with((&find, &|| ask.over()), podcast, say)
}

fn look_again_with(means: (Find, Over), podcast: &Podcast, say: Say) -> Looked {
    let (find, over) = means;
    let mine = podcast.now.first().filter(|s| s.whose == Whose::You);
    let Some(mine) = mine else {
        let (verdict, heard, _) = look_at_apples(means, podcast, say);
        return Looked {
            verdict,
            heard,
            offer: None,
        };
    };
    let get = |at: &str, most| find(at, most).map(|found| found.all);
    let read = read_feed(&get, over, &mine.url);
    say(match &read {
        Ok(_) => Went::Well("working".into()),
        Err(_) => Went::Badly("no answer".into()),
    });
    let (apples, mut heard, confirmed) = look_at_apples(means, podcast, say);
    // Only Apple's own feed can say, so if that wasn't read it's as it was.
    let sure = match (Address::read(&mine.url), confirmed.is_empty()) {
        (Some(at), false) => confirmed.contains(&at),
        _ => mine.confirmed,
    };
    if sure != mine.confirmed {
        heard.sure = Some((mine.url.clone(), sure));
    }
    let known = |at: &String| {
        let mut now = podcast.now.iter();
        now.any(|s| s.whose == Whose::Apple && s.url == *at)
    };
    let new = heard.apple.as_ref().is_some_and(|at| !known(at));
    let listed = heard.feeds.iter().find_map(|(_, facts)| facts.as_ref());
    let listed = listed.map(|facts| facts.listed);
    // Why there's no feed to read, if it's that Apple didn't say where.
    let unsaid = match apples {
        Verdict::Bad(said) if heard.name.is_none() => Some(said),
        _ => None,
    };
    // Once may be nothing: it's when it goes on that there's a choice.
    let offer = listed.filter(|_| read.is_err() && mine.failures + 1 >= FAILING);
    let verdict = match (&read, listed) {
        (Err(Why::Proxy), _) => Verdict::Bad(Why::Proxy.line()),
        (Ok(_), _) if sure && !mine.confirmed => Verdict::Good(
            "Yours works, and it's confirmed now: the podcast's own feed gives that address."
                .into(),
        ),
        (Ok(_), _) if !sure && mine.confirmed => Verdict::Look(
            "Yours works, but the podcast's own feed doesn't give that address any more, so it's not confirmed now."
                .into(),
        ),
        (Ok(_), Some(_)) if new => Verdict::Good(
            "Yours works. Apple's address has changed, and the new one is kept after yours.".into(),
        ),
        (Ok(_), Some(_)) => Verdict::Good("Yours works, and nothing needed changing.".into()),
        (Ok(_), None) => {
            let trouble = unsaid.unwrap_or("Apple's can't be read just now.".into());
            Verdict::Good(format!("Yours works. {trouble}"))
        }
        (Err(_), Some(_)) => Verdict::Look(
            "Yours didn't answer just now. Apple's does, and is used while yours doesn't.".into(),
        ),
        (Err(_), None) => Verdict::Bad(match unsaid {
            Some(trouble) => format!("Yours can't be read just now. {trouble}"),
            None => "Neither yours nor Apple's can be read just now.".into(),
        }),
    };
    if !matches!(read, Err(Why::Proxy)) {
        let facts = read.as_ref().ok().map(|feed| facts_of(feed, sure));
        // Last, as it's the one that's used.
        heard.feeds.push((mine.url.clone(), facts));
    }
    Looked {
        verdict,
        heard,
        offer,
    }
}

/// Ask Apple, and read what's there. With what that comes to and what's to be
/// noted go the addresses that are certainly the podcast's, if it could be
/// read.
fn look_at_apples(
    (find, over): (Find, Over),
    podcast: &Podcast,
    say: Say,
) -> (Verdict, Heard, Vec<Address>) {
    let moved = Cell::new(None);
    let get = |at: &str, most| {
        let found = find(at, most)?;
        moved.set(found.for_good);
        Ok(found.all)
    };
    let mut heard = Heard {
        country: podcast.country.clone(),
        ..Heard::default()
    };
    let says = match apple_says(&get, podcast.show, &podcast.country) {
        Ok(says) => says,
        Err(why) => {
            say(Went::Badly(match why {
                Why::NoFeed => "Apple doesn't say".into(),
                _ => "couldn't ask".into(),
            }));
            return (Verdict::Bad(apples_trouble(&why)), heard, Vec::new());
        }
    };
    let apples = podcast.now.iter().find(|s| s.whose == Whose::Apple);
    let same = apples.is_some_and(|a| a.url == says.feed);
    say(Went::Well(match same {
        true => "the same as before".into(),
        false => "a new one".into(),
    }));
    heard.name = says.name;
    match read_feed(&get, over, &says.feed) {
        Ok(feed) => {
            let moved = moved.take();
            let confirmed = same::confirmed_by_apple(&says.feed, moved.as_ref(), Some(&feed));
            let facts = facts_of(&feed, true);
            say(Went::Well(match facts.listed {
                0 => "no transcripts listed".into(),
                1 => "1 transcript listed".into(),
                n => format!("{} transcripts listed", text::thousands(n)),
            }));
            heard.feeds.push((says.feed.clone(), Some(facts)));
            heard.apple = Some(says.feed);
            let said = match same {
                true => "Nothing new. Apple lists the address you have, and it works.",
                false => "Found a new address. It's used from now on.",
            };
            (Verdict::Good(said.into()), heard, confirmed)
        }
        Err(why) => {
            say(Went::Badly("can't be read".into()));
            // A new one isn't taken up until it works.
            if same && why != Why::Proxy {
                heard.feeds.push((says.feed, None));
            }
            let said = match same {
                true => "Apple lists the address you have.",
                false => "Apple has a new address, which isn't used until it works.",
            };
            (
                Verdict::Bad(format!("{} {said}", feeds_trouble(&why))),
                heard,
                Vec::new(),
            )
        }
    }
}

/// What looking up a podcast to be added does.
pub const LOOK_UP: &[Step] = &[
    ("Ask Apple for its feed", "Apple Podcasts"),
    ("Read the feed", "Feed"),
    ("Count the transcripts listed", "Transcripts"),
];

/// Ask Apple about a podcast, and read its feed, saying each step. With how
/// that went goes what's to be kept of it.
pub fn look_up(show: u64, country: &str, say: Say, ask: &Ask) -> (Result<(), Why>, Heard) {
    let get = |at: &str, most| web::get(at, most, ask);
    look_up_with((&get, &|| ask.over()), show, country, say)
}

fn look_up_with(
    (get, over): (Get, Over),
    show: u64,
    country: &str,
    say: Say,
) -> (Result<(), Why>, Heard) {
    let mut heard = Heard {
        country: country.into(),
        ..Heard::default()
    };
    let (feed, name) = match ask_apple(get, show, country) {
        Ok(said) => said,
        Err(why) => {
            say(Went::Badly("couldn't ask".into()));
            let why = match why {
                Why::Proxy => Why::Proxy,
                _ => Why::Unasked,
            };
            return (Err(why), heard);
        }
    };
    heard.name = name;
    let Some(at) = feed else {
        say(Went::Badly("Apple doesn't say".into()));
        return (Err(Why::NoFeed), heard);
    };
    say(Went::Well("found".into()));
    heard.apple = Some(at.clone());
    let feed = match read_feed(get, over, &at) {
        Ok(feed) => feed,
        Err(why) => {
            say(Went::Badly("can't be read".into()));
            heard.feeds.push((at, None));
            return (Err(why), heard);
        }
    };
    let facts = facts_of(&feed, true);
    say(Went::Well(episodes(facts.episodes)));
    say(Went::Well(listed(facts.listed)));
    heard.feeds.push((at, Some(facts)));
    (Ok(()), heard)
}

/// "185 episodes".
fn episodes(n: usize) -> String {
    match n {
        1 => "1 episode".into(),
        n => format!("{} episodes", text::thousands(n)),
    }
}

/// "179 listed".
fn listed(n: usize) -> String {
    match n {
        0 => "none listed".into(),
        n => format!("{} listed", text::thousands(n)),
    }
}

/// What checking an address does.
pub const CHECK: &[Step] = &[
    ("Read the feed", "Read the feed"),
    ("Same name", "Same name"),
    ("Same audio files", "Same audio files"),
    ("Confirmed by the podcast", "Confirmed by the podcast"),
    ("Transcripts", "Transcripts"),
];

/// Something that fetches an address, and says where that led.
type Find<'a> = &'a dyn Fn(&str, usize) -> Result<Found, Trouble>;

/// Compare the feed at an address with a podcast, saying each step. Nothing's
/// noted of it: it may be anyone's.
pub fn check_address(
    at: &Address,
    podcast: &Podcast,
    say: Say,
    ask: &Ask,
) -> Result<Compared, Why> {
    let find = |at: &str, most| web::find(at, most, ask);
    check_with((&find, &|| ask.over()), at, podcast, say)
}

fn check_with(
    (find, over): (Find, Over),
    at: &Address,
    podcast: &Podcast,
    say: Say,
) -> Result<Compared, Why> {
    let get = |at: &str, most| find(at, most).map(|found| found.all);
    let new = read_feed(&get, over, &at.url()).inspect_err(|_| {
        say(Went::Badly("can't be read".into()));
    })?;
    say(Went::Well(episodes(new.episodes.len())));

    // Where it certainly is: what Apple says now, and has said, and what's been
    // confirmed. Anything else could be no more this podcast's than the new one.
    let says = apple_says(&get, podcast.show, &podcast.country).ok();
    let sure = |s: &&Source| s.whose == Whose::Apple || s.confirmed;
    let own = says.iter().map(|says| &says.feed);
    let own = own.chain(podcast.now.iter().filter(sure).map(|s| &s.url));
    let mut confirmed: Vec<Address> = Vec::new();
    let mut known: Option<Feed> = None;
    for its in own.filter_map(|url| Address::read(url)) {
        if confirmed.contains(&its) {
            continue;
        }
        confirmed.push(its.clone());
        if known.is_some() || over() || its == *at {
            continue;
        }
        let moved = Cell::new(None);
        let get = |url: &str, most| {
            let found = find(url, most)?;
            moved.set(found.for_good);
            Ok(found.all)
        };
        known = read_feed(&get, over, &its.url()).ok();
        if known.is_some() {
            let moved = moved.take();
            confirmed.extend(same::confirmed_by_apple(
                &its.url(),
                moved.as_ref(),
                known.as_ref(),
            ));
        }
    }
    let name = match podcast.name.trim() {
        "" => says.and_then(|says| says.name).unwrap_or_default(),
        name => name.to_string(),
    };
    let known = Known {
        name: &name,
        feed: known.as_ref(),
        confirmed: &confirmed,
    };
    let compared = same::compare(&new, at, &known);
    let verdict = compared.verdict();
    let not = |words: String| match verdict {
        same::Verdict::Different => Went::Wrongly(words),
        _ => Went::Badly(words),
    };
    say(match (&compared.name, compared.same_name) {
        (_, true) => Went::Well("yes".into()),
        (Some(name), false) => not(podcasts::clean_name(name)),
        (None, false) => not("it has none".into()),
    });
    say(match compared.same_files {
        Some((same, of)) if compared.same_enough() => Went::Well(format!("{same} of {of}")),
        Some((same, of)) => not(format!("{same} of {of}")),
        None if compared.confirmed => Went::Well("not needed".into()),
        None => Went::Badly("nothing to compare".into()),
    });
    say(match compared.confirmed {
        true => Went::Well("yes".into()),
        false => not("no".into()),
    });
    if verdict != same::Verdict::Different {
        say(Went::Well(listed(compared.listed)));
    }
    Ok(compared)
}

/// What a feed says of itself: only what's in it, if it may be anybody's.
fn facts_of(feed: &Feed, confirmed: bool) -> Facts {
    Facts {
        episodes: feed.episodes.len(),
        listed: feed.listed(),
        language: language(feed.language.as_deref()).filter(|_| confirmed),
        name: feed.name.clone().filter(|_| confirmed),
    }
}

/// The YouTube video a feed lists for an episode, if it's a video, and no
/// other episode's: one they share is an advert for the podcast, or a mistake.
fn youtube(episodes: &[Episode], which: usize) -> Option<String> {
    let of = |e: usize| episodes[e].videos.iter().filter_map(|v| links::video_id(v));
    let id = of(which).next()?;
    let others = (0..episodes.len()).filter(|e| *e != which);
    (!others.flat_map(of).any(|other| other == id)).then(|| id.to_string())
}

/// Fetch the feed and read it. If it comes cut short, or something else comes,
/// it's asked for once more.
fn read_feed(get: Get, over: Over, feed: &str) -> Result<Feed, Why> {
    for _ in 0..2 {
        let xml = get(feed, FEED).map_err(feed_trouble)?;
        if let Ok(feed) = feed::read(&xml, over) {
            return Ok(feed);
        }
    }
    Err(Why::FeedUnread)
}

/// Why there's no feed to go by. Not that it lists nothing: nobody looked.
fn feed_trouble(trouble: Trouble) -> Why {
    match trouble {
        Trouble::Proxy => Why::Proxy,
        _ => Why::FeedUnread,
    }
}

/// The first of the `listed` transcripts that passes, best first; or why the
/// best of them didn't.
fn best(
    (get, over): (Get, Over),
    listed: &[Listed],
    length: Option<f64>,
    lang: Option<&str>,
    own: Option<&str>,
) -> Result<Words, Why> {
    // Each that can be used, with its language: the podcast's, if it doesn't
    // say.
    let usable: Vec<(&Listed, u8, String)> = listed
        .iter()
        .filter_map(|l| {
            let own = own.unwrap_or_default().to_string();
            let said = language(l.language.as_deref()).unwrap_or(own);
            Some((l, format(l)?, said))
        })
        .collect();
    let Some((_, _, first)) = usable.first() else {
        return Err(match listed {
            [] => Why::NotListed,
            _ => Why::OtherFormat,
        });
    };
    let lang = language(lang);
    let there = |want: &&str| {
        usable
            .iter()
            .any(|(_, _, l)| base_lang(l) == base_lang(want))
    };
    let want = [lang.as_deref(), own]
        .into_iter()
        .flatten()
        .find(there)
        .unwrap_or(first)
        .to_string();
    let mut fit: Vec<_> = usable
        .iter()
        .filter(|(_, _, l)| base_lang(l) == base_lang(&want))
        .collect();
    // Another region's last, and otherwise by format. Those alike stay as
    // listed.
    let region = |l: &str| l.split_once('-').map(|(_, r)| r.to_ascii_lowercase());
    let another = |l: &str| region(l).zip(region(&want)).is_some_and(|(a, b)| a != b);
    fit.sort_by_key(|(_, format, l)| (another(l), *format, !l.eq_ignore_ascii_case(&want)));
    let mut why = None;
    for (listed, _, language) in fit.into_iter().take(TRIED) {
        if over() {
            break;
        }
        let passed = get(&listed.url, TRANSCRIPT)
            .map_err(|_| Why::NotFetched)
            .and_then(|file| check(&file, length));
        match passed {
            Ok((items, runs_to)) => {
                return Ok(Words {
                    items,
                    language: (!language.is_empty()).then(|| language.clone()),
                    runs_to,
                });
            }
            Err(e) => why = why.or(Some(e)),
        }
    }
    Err(why.unwrap_or(Why::NotFetched))
}

/// How good a listed transcript's format is, the lowest best; None for one
/// that can't be used. WebVTT can say who's speaking. Plain text is only
/// tried in case it's captions, wrongly labelled.
fn format(listed: &Listed) -> Option<u8> {
    let kind = listed.kind.split(';').next().unwrap_or_default().trim();
    let path = listed.url.split(['?', '#']).next().unwrap_or_default();
    let path = path.to_ascii_lowercase();
    match kind {
        "text/vtt" => Some(0),
        "application/x-subrip" | "application/srt" | "text/srt" => Some(1),
        _ if path.ends_with(".vtt") => Some(0),
        _ if path.ends_with(".srt") => Some(1),
        "text/plain" => Some(2),
        _ => None,
    }
}

/// A language's code as it's shown and saved ("en-GB"), if that's what it is.
fn language(said: Option<&str>) -> Option<String> {
    let code = said?.trim().replace('_', "-");
    let part = |p: &str| (1..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphanumeric());
    let (name, rest) = code.split_at(code.find('-').unwrap_or(code.len()));
    if code.len() > 35 || !code.split('-').all(part) || !(2..=3).contains(&name.len()) {
        return None;
    }
    let name = match name.len() {
        // "eng" is "en", as it's known everywhere else here.
        3 => base_lang(name),
        _ => name.to_ascii_lowercase(),
    };
    Some(name + rest)
}

/// Check a transcript against its episode, `length` seconds long if that's
/// known. Returns what's said, and when the last caption ends. The limits come
/// from 609 real files, and episodes known to be cut short (27 December 2026).
fn check(file: &[u8], length: Option<f64>) -> Result<(Vec<Timed>, f32), Why> {
    /// Words a minute, over what there is. False times gave over 4,300, and
    /// nobody real over 284.
    const TOO_FAST: f64 = 400.0;
    /// And over the whole episode. The least a real one had was 90.
    const TOO_FEW: f64 = 60.0;
    /// How far past the end the last caption may be. The furthest was 106%.
    const TOO_LONG: f64 = 1.10;

    let file = String::from_utf8_lossy(file);
    let file = file.trim_start_matches('\u{feff}');
    if file.trim().is_empty() {
        return Err(Why::Empty);
    }
    let odd = |c: &char| *c == '\u{fffd}' || (c.is_control() && !"\n\r\t".contains(*c));
    let (all, odd) = (file.chars().count(), file.chars().filter(odd).count());
    if odd * 100 >= all * 2 {
        return Err(Why::Unreadable);
    }
    let items = captions::published(file).map_err(|_| Why::OtherFormat)?;
    if items.is_empty() {
        return Err(Why::Empty);
    }
    let runs_to = items.iter().map(|i| i.end).fold(0.0, f32::max);
    let last = f64::from(runs_to);
    let words: usize = items
        .iter()
        .map(|i| i.text.split_whitespace().count())
        .sum();
    // Words with no spaces between them can't be counted.
    let countable = !written_without_spaces(&items);
    let a_minute = |seconds: f64| words as f64 / (seconds / 60.0);
    if last <= 0.0 || (countable && a_minute(last) > TOO_FAST) {
        return Err(Why::WrongTimes);
    }
    let Some(length) = length.filter(|l| *l > 0.0) else {
        return Ok((items, runs_to));
    };
    if last > length * TOO_LONG {
        return Err(Why::WrongTimes);
    }
    // Music at the end isn't something missing: a minute of it, or a tenth of
    // the episode. In a long one a tenth could be a lot, so five minutes is
    // always too much.
    let too_much = |gone: f64| (gone > 60.0 && gone > length * 0.1) || gone > 300.0;
    if too_much(length - last) {
        return Err(Why::Incomplete {
            at: runs_to,
            of: length,
        });
    }
    let first = items[0].start;
    if too_much(first.into()) {
        return Err(Why::StartsLate { at: first });
    }
    if countable && a_minute(length) < TOO_FEW {
        return Err(Why::Summary);
    }
    Ok((items, runs_to))
}

/// Whether much of it is in a script that doesn't put spaces between words:
/// Chinese, Japanese, Thai, Lao, Khmer or Burmese.
fn written_without_spaces(items: &[Timed]) -> bool {
    let (mut letters, mut without) = (0usize, 0usize);
    for c in items.iter().flat_map(|i| i.text.chars()) {
        if c.is_alphabetic() {
            letters += 1;
            without += usize::from(matches!(c,
                '\u{0e00}'..='\u{0eff}'
                | '\u{1000}'..='\u{109f}'
                | '\u{1780}'..='\u{17ff}'
                | '\u{3040}'..='\u{30ff}'
                | '\u{3400}'..='\u{9fff}'
                | '\u{f900}'..='\u{faff}'
                | '\u{20000}'..='\u{3ffff}'));
        }
    }
    without * 10 >= letters * 3 && without > 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn each_reason_is_said_as_designed() {
        for (why, right, line) in [
            (
                Why::NotListed,
                "none",
                "This podcast doesn't list one for this episode.",
            ),
            (
                Why::OtherFormat,
                "other format",
                "It's only published in a format Transclip can't use yet.",
            ),
            (Why::Empty, "empty", "The podcast's transcript is empty."),
            (
                Why::Unreadable,
                "unreadable",
                "What the podcast links to isn't text that can be read.",
            ),
            (
                Why::Incomplete {
                    at: 534.0,
                    of: 3452.0,
                },
                "incomplete",
                "It stops at 8:54 of 57:32, so it wasn't used.",
            ),
            (
                Why::StartsLate { at: 1500.0 },
                "incomplete",
                "It only starts at 25:00, so it wasn't used.",
            ),
            (
                Why::WrongTimes,
                "wrong times",
                "Its times don't fit the episode, so it wasn't used.",
            ),
            (
                Why::Summary,
                "a summary",
                "It's too short to be the whole episode, so it wasn't used.",
            ),
            (
                Why::NotInFeed,
                "not in feed",
                "This episode isn't in the podcast's public feed.",
            ),
            (
                Why::Unsure,
                "no clear match",
                "Transclip couldn't be sure which episode in the feed this is.",
            ),
            (
                Why::FeedUnread,
                "couldn't check",
                "The podcast's feed couldn't be read, so there may still be one.",
            ),
            (
                Why::NoFeed,
                "couldn't check",
                "Apple doesn't say where this podcast's feed is.",
            ),
            (
                Why::Proxy,
                "couldn't check",
                "A proxy is set, so Transclip can't check that the feed is safe to open.",
            ),
            (
                Why::NotFetched,
                "couldn't fetch",
                "The transcript couldn't be downloaded.",
            ),
            (
                Why::TurnedOff,
                "turned off",
                "Turned off for this podcast, in Podcast sources.",
            ),
        ] {
            assert_eq!((why.right(), why.line().as_str()), (right, line));
        }
    }

    /// Captions with this many words in all, evenly spread, the last of them
    /// ending at `last` seconds.
    fn captions(words: usize, last: f64) -> String {
        captions_of("lamp", words, last)
    }

    fn captions_of(word: &str, words: usize, last: f64) -> String {
        const CUES: usize = 100;
        let at = |s: f64| {
            let ms = (s * 1000.0).round() as u64;
            let (h, m) = (ms / 3_600_000, ms / 60_000 % 60);
            format!("{h:02}:{m:02}:{:02}.{:03}", ms / 1000 % 60, ms % 1000)
        };
        let mut file = String::from("WEBVTT\n");
        for i in 0..CUES {
            let share = words * (i + 1) / CUES - words * i / CUES;
            let (from, to) = (last * i as f64 / 100.0, last * (i + 1) as f64 / 100.0);
            let said = vec![word; share].join(" ");
            file += &format!("\n{} --> {}\n{said}\n", at(from), at(to));
        }
        file
    }

    fn checked(file: &str, length: f64) -> Result<f32, Why> {
        check(file.as_bytes(), Some(length)).map(|(_, runs_to)| runs_to)
    }

    #[test]
    fn each_way_a_transcript_can_be_wrong_is_told_apart() {
        const HOUR: f64 = 3600.0;
        let good = captions(9000, 3590.0);
        assert_eq!(checked(&good, HOUR), Ok(3590.0));
        for (why, file) in [
            (Why::Empty, String::new()),
            (Why::Empty, "\u{feff} \n\n".into()),
            (Why::Empty, "WEBVTT\n\n".into()),
            (
                Why::Empty,
                "WEBVTT\n\n00:00.000 --> 59:00.000\n<i></i>\n".into(),
            ),
            (
                Why::OtherFormat,
                "<html><p>Hello and welcome.</p></html>".into(),
            ),
            (Why::OtherFormat, "Hello and welcome to the show.".into()),
            (
                Why::OtherFormat,
                "{\"segments\":[{\"body\":\"Hello\"}]}".into(),
            ),
            (
                Why::Unreadable,
                format!("PK\u{3}\u{4}{}", "\u{1}x".repeat(500)),
            ),
            (Why::WrongTimes, captions(9000, 60.0)),
            (Why::WrongTimes, captions(9000, 4500.0)),
            (
                Why::Incomplete {
                    at: 1200.0,
                    of: HOUR,
                },
                captions(3000, 1200.0),
            ),
            (Why::Summary, captions(1000, 3590.0)),
        ] {
            assert_eq!(
                checked(&file, HOUR),
                Err(why),
                "{}",
                &file[..file.len().min(60)]
            );
        }
        // A file that isn't text at all, as it comes.
        let mp3: Vec<u8> = (0..4000u32).map(|i| (i * 7 % 256) as u8).collect();
        assert_eq!(check(&mp3, None).unwrap_err(), Why::Unreadable);
    }

    #[test]
    fn each_limit_is_where_it_was_measured_to_be() {
        const HOUR: f64 = 3600.0;
        let stops = |of: f64, early: f64| checked(&captions((of * 2.5) as usize, of - early), of);
        let cut = |of: f64, early: f64| {
            let at = (of - early) as f32;
            Err(Why::Incomplete { at, of })
        };
        assert_eq!(checked(&captions(24_000, HOUR), HOUR), Ok(3600.0));
        assert_eq!(checked(&captions(24_060, HOUR), HOUR), Err(Why::WrongTimes));
        assert_eq!(checked(&captions(9000, 3960.0), HOUR), Ok(3960.0));
        assert_eq!(checked(&captions(9000, 3964.0), HOUR), Err(Why::WrongTimes));
        assert_eq!(stops(300.0, 60.0), Ok(240.0));
        assert_eq!(stops(300.0, 61.0), cut(300.0, 61.0));
        assert_eq!(stops(1200.0, 120.0), Ok(1080.0));
        assert_eq!(stops(1200.0, 121.0), cut(1200.0, 121.0));
        assert_eq!(stops(HOUR, 300.0), Ok(3300.0));
        assert_eq!(stops(HOUR, 301.0), cut(HOUR, 301.0));
        assert_eq!(checked(&captions(3600, HOUR), HOUR), Ok(3600.0));
        assert_eq!(checked(&captions(3599, HOUR), HOUR), Err(Why::Summary));
        // One in a hundred unprintable, near enough, and then two.
        let odd = |n: usize| {
            let file = captions(9000, HOUR);
            let all = file.chars().count();
            file + &"\u{1}".repeat(all * n / (1000 - n) + n / 20)
        };
        assert_eq!(checked(&odd(19), HOUR), Ok(3600.0));
        assert_eq!(checked(&odd(20), HOUR), Err(Why::Unreadable));
    }

    /// As much missing from the front as is too much at the end.
    #[test]
    fn one_that_starts_partway_is_not_used() {
        // An hour's worth, but for the captions before `from`.
        let from = |from: f64, of: f64| {
            let whole = captions((of * 2.5) as usize, of);
            let cues = whole.split("\n\n").filter(|cue| {
                let clock = |c: &str| {
                    c.split(':')
                        .fold(0.0, |t, p| t * 60.0 + p.parse().unwrap_or(0.0))
                };
                cue.split_once(" --> ")
                    .is_none_or(|(start, _)| clock(start) >= from)
            });
            checked(&cues.collect::<Vec<_>>().join("\n\n"), of)
        };
        let late = |at| Err(Why::StartsLate { at });
        assert_eq!(from(36.0, 3600.0), Ok(3600.0));
        assert_eq!(from(288.0, 3600.0), Ok(3600.0));
        assert_eq!(from(324.0, 3600.0), late(324.0));
        assert_eq!(from(1500.0, 3600.0), late(1512.0));
        assert_eq!(from(57.0, 300.0), Ok(300.0));
        assert_eq!(from(63.0, 300.0), late(63.0));
    }

    #[test]
    fn what_cannot_be_judged_is_not() {
        // No length to go by: only whether its own times can be right.
        let short = captions(100, 600.0);
        assert_eq!(check(short.as_bytes(), None).unwrap().1, 600.0);
        assert_eq!(
            check(captions(9000, 60.0).as_bytes(), None).unwrap_err(),
            Why::WrongTimes
        );
        // No spaces to count words by.
        let japanese = captions_of("灯台守は毎晩階段を上ります", 200, 3590.0);
        assert_eq!(checked(&japanese, 3600.0), Ok(3590.0));
        let thai = captions_of("สวัสดีครับ", 100, 3590.0);
        assert_eq!(checked(&thai, 3600.0), Ok(3590.0));
        // It still has to go to the end.
        let cut = captions_of("灯台守は毎晩階段を上ります", 200, 600.0);
        assert!(matches!(checked(&cut, 3600.0), Err(Why::Incomplete { .. })));
    }

    /// What's on the internet, by address, and what was asked for.
    struct Net<'a> {
        there: Vec<(&'a str, Result<String, Trouble>)>,
        asked: RefCell<Vec<String>>,
    }

    impl<'a> Net<'a> {
        fn of(there: &[(&'a str, Result<&str, Trouble>)]) -> Net<'a> {
            Net {
                there: there
                    .iter()
                    .map(|(at, what)| (*at, what.map(str::to_string)))
                    .collect(),
                asked: RefCell::default(),
            }
        }

        /// The next answer there is for an address; the last goes on.
        fn get(&self, address: &str, _most: usize) -> Result<Vec<u8>, Trouble> {
            let mut asked = self.asked.borrow_mut();
            let before = asked.iter().filter(|a| *a == address).count();
            asked.push(address.to_string());
            let answers: Vec<_> = self.there.iter().filter(|(at, _)| *at == address).collect();
            match answers.get(before).or(answers.last()) {
                Some((_, answer)) => answer.clone().map(String::into_bytes),
                None => Err(Trouble::Gone),
            }
        }

        /// The same, and where that led: somewhere for good if it says so.
        fn find(&self, at: &str, most: usize) -> Result<Found, Trouble> {
            let all = self.get(at, most)?;
            let said = String::from_utf8_lossy(&all).into_owned();
            let to = said.strip_prefix("for good: ");
            let at = Address::read(to.unwrap_or(at)).unwrap();
            Ok(Found {
                all: match to {
                    Some(_) => self.get(&at.url(), most)?,
                    None => all,
                },
                for_good: to.is_some().then(|| at.clone()),
                at,
            })
        }

        fn look_until(&self, over: Over, lang: Option<&str>) -> Answer {
            let get = |a: &str, m| self.get(a, m);
            look_with((&get, over), FEED, &wanted(), lang, true).0
        }

        /// The whole of it, with what's known of the podcast, at `now`.
        fn go(&self, podcasts: &Podcasts, now: i64, anyway: bool) -> Answer {
            let wanted = wanted();
            let look = Look {
                show: 7,
                country: "gb",
                wanted: &wanted,
                lang: None,
                anyway,
            };
            let get = |a: &str, m| self.get(a, m);
            let (answer, heard) = go_through_with((&get, &|| false, &|_| ()), &look, podcasts, now);
            if let Some(heard) = heard {
                podcasts.note_at(7, &heard, now);
            }
            answer
        }

        fn asked(&self) -> Vec<String> {
            self.asked.take()
        }

        fn look(&self, lang: Option<&str>) -> Answer {
            self.look_until(&|| false, lang)
        }
    }

    const FEED: &str = "https://feeds.site.com/harbour";
    const VTT: &str = "https://site.com/12.vtt";
    const SRT: &str = "https://site.com/12.srt";

    fn wanted() -> Wanted {
        Wanted {
            title: "12: The Lighthouse Keeper".into(),
            released: Some(1797321600),
            sound: Some("https://audio.site.com/12.mp3".into()),
            length: Some(3600.0),
        }
    }

    /// The feed, with these transcripts listed for the episode.
    fn feed(listed: &str) -> String {
        format!(
            r#"<rss xmlns:podcast="https://podcastindex.org/namespace/1.0"><channel>
            <language>en</language><item><title>12: The Lighthouse Keeper</title>
            <pubDate>Tue, 15 Dec 2026 08:00:00 GMT</pubDate>
            <enclosure url="https://t.site.com/r/audio.site.com/12.mp3"/>{listed}</item>
            </channel></rss>"#
        )
    }

    fn tag(url: &str, kind: &str, language: &str) -> String {
        let language = match language {
            "" => String::new(),
            l => format!(" language=\"{l}\""),
        };
        format!("<podcast:transcript url=\"{url}\" type=\"{kind}\"{language}/>")
    }

    #[test]
    fn apple_not_knowing_the_show_is_said() {
        let address = "https://itunes.apple.com/lookup?id=1296350485&country=gb";
        let found = r#"{"resultCount":1,"results":[{"kind":"podcast","feedUrl":"https://feeds.site.com/harbour"}]}"#;
        for (answer, feed) in [
            (Ok(found), Ok(FEED.to_string())),
            (Ok(r#"{"resultCount":0,"results":[]}"#), Err(Why::NoFeed)),
            (
                Ok(r#"{"resultCount":1,"results":[{"kind":"podcast"}]}"#),
                Err(Why::NoFeed),
            ),
            (Ok("<html>Sign in</html>"), Err(Why::FeedUnread)),
            (Err(Trouble::Failed), Err(Why::FeedUnread)),
            (Err(Trouble::Proxy), Err(Why::Proxy)),
            // Written as yours is, so that it's known for the same one.
            (
                Ok(r#"{"results":[{"feedUrl":"HTTP://Feeds.Site.com/harbour#top"}]}"#),
                Ok(FEED.to_string()),
            ),
        ] {
            let net = Net::of(&[(address, answer)]);
            assert_eq!(
                apple_says(&|a, m| net.get(a, m), 1296350485, "gb").map(|says| says.feed),
                feed
            );
            assert_eq!(*net.asked.borrow(), [address]);
        }
    }

    /// Hotel Wi-Fi, say. It doesn't mean the podcast lists none.
    const APPLE: &str = "https://itunes.apple.com/lookup?id=7&country=gb";
    const MOVED: &str = "https://new.site.com/harbour";
    const DAY: i64 = 86_400;

    /// Apple's answer, that the feed's at `feed`.
    fn apple(feed: &str) -> String {
        format!(
            r#"{{"resultCount":1,"results":[{{"collectionName":"Harbour Lights","feedUrl":"{feed}"}}]}}"#
        )
    }

    fn where_it_is(podcasts: &Podcasts) -> Vec<String> {
        let podcast = podcasts.one(7).unwrap();
        podcast.now.into_iter().map(|s| s.url).collect()
    }

    #[test]
    fn an_address_known_for_less_than_7_days_is_used_without_asking_apple() {
        let (apple, feed) = (apple(FEED), feed(&tag(VTT, "text/vtt", "en")));
        let good = captions(9000, 3590.0);
        let net = Net::of(&[(APPLE, Ok(&apple)), (FEED, Ok(&feed)), (VTT, Ok(&good))]);
        let podcasts = Podcasts::fixed(None, false);
        let now = 1_797_321_600;
        assert!(net.go(&podcasts, now, false).words.is_ok());
        assert_eq!(net.asked(), [APPLE, FEED, VTT]);
        assert!(net.go(&podcasts, now + 7 * DAY - 3600, false).words.is_ok());
        assert_eq!(net.asked(), [FEED, VTT]);
        // From when Apple last said, not when it was last used.
        assert!(net.go(&podcasts, now + 7 * DAY + 3600, false).words.is_ok());
        assert_eq!(net.asked(), [APPLE, FEED, VTT]);
        // Nor from a time to come, if the clock was wrong.
        assert!(net.go(&podcasts, now - DAY, false).words.is_ok());
        assert_eq!(net.asked(), [APPLE, FEED, VTT]);
        let known = podcasts.one(7).unwrap();
        assert_eq!(known.name, "Harbour Lights");
        assert_eq!((known.episodes, known.listed), (Some(1), Some(1)));
        assert_eq!(known.last.unwrap().1, "passed");
    }

    #[test]
    fn apple_is_asked_again_when_the_feed_fails_or_lacks_the_episode() {
        let (first, moved) = (apple(FEED), apple(MOVED));
        let whole = feed(&tag(VTT, "text/vtt", "en"));
        let other = whole
            .replace("12: The Lighthouse Keeper", "3: Bread")
            .replace("15 Dec", "1 Dec");
        let other = other.replace("12.mp3", "3.mp3");
        let good = captions(9000, 3590.0);
        for (then, asked) in [
            (Err(Trouble::Gone), vec![FEED, APPLE, MOVED, VTT]),
            // Cut off, so it's asked for twice.
            (Ok(&whole[..200]), vec![FEED, FEED, APPLE, MOVED, VTT]),
            // It stopped being added to when the podcast moved.
            (Ok(other.as_str()), vec![FEED, APPLE, MOVED, VTT]),
        ] {
            let podcasts = Podcasts::fixed(None, false);
            let net = Net::of(&[(APPLE, Ok(&first)), (FEED, Ok(&whole)), (VTT, Ok(&good))]);
            net.go(&podcasts, 1_797_321_600, false);
            assert_eq!(where_it_is(&podcasts), [FEED]);
            let net = Net::of(&[
                (APPLE, Ok(&moved)),
                (FEED, then),
                (MOVED, Ok(&whole)),
                (VTT, Ok(&good)),
            ]);
            assert!(net.go(&podcasts, 1_797_321_600 + DAY, false).words.is_ok());
            assert_eq!(net.asked(), asked);
            assert_eq!(where_it_is(&podcasts), [MOVED]);
            // If it's nowhere else, that's the end of it.
            let net = Net::of(&[(APPLE, Ok(&moved)), (MOVED, Err(Trouble::Gone))]);
            let answer = net.go(&podcasts, 1_797_321_600 + 2 * DAY, false);
            assert_eq!(answer.words.unwrap_err(), Why::FeedUnread);
            assert_eq!(net.asked(), [MOVED, APPLE]);
            assert_eq!(podcasts.one(7).unwrap().now[0].failures, 1);
        }
    }

    /// A podcast that has moved can leave its old feed behind as it was, with
    /// what it listed gone, or listing none.
    #[test]
    fn apple_is_asked_again_before_it_is_said_there_is_no_transcript() {
        let (first, moved) = (apple(FEED), apple(MOVED));
        let gone = "https://site.com/gone.vtt";
        let whole = feed(&tag(VTT, "text/vtt", "en"));
        let good = captions(9000, 3590.0);
        let short = captions(9000, 1000.0);
        for (left, file) in [
            (feed(""), None),
            (feed(&tag(gone, "text/vtt", "en")), None),
            (feed(&tag(gone, "text/vtt", "en")), Some(&short)),
        ] {
            let podcasts = Podcasts::fixed(None, false);
            let net = Net::of(&[(APPLE, Ok(&first)), (FEED, Ok(&whole)), (VTT, Ok(&good))]);
            net.go(&podcasts, 1_797_321_600, false);
            let file = file.map_or(Err(Trouble::Gone), |f| Ok(f.as_str()));
            let there = |apple, new| {
                Net::of(&[
                    (APPLE, apple),
                    (FEED, Ok(&left)),
                    (gone, file),
                    (MOVED, new),
                    (VTT, Ok(&good)),
                ])
            };
            // If the new one can't be read, the old one says why.
            let net = there(Ok(&moved), Err(Trouble::Gone));
            let why = net.go(&podcasts, 1_797_321_600, false).words.unwrap_err();
            assert_ne!(why, Why::FeedUnread);
            let podcasts = Podcasts::fixed(None, false);
            there(Ok(&first), Ok(&whole)).go(&podcasts, 1_797_321_600, false);
            let net = there(Ok(&moved), Ok(&whole));
            assert!(net.go(&podcasts, 1_797_321_600, false).words.is_ok());
            assert_eq!(where_it_is(&podcasts), [MOVED]);
            // It hasn't moved, so that's how it is, and asked once.
            let podcasts = Podcasts::fixed(None, false);
            there(Ok(&first), Ok(&whole)).go(&podcasts, 1_797_321_600, false);
            let net = there(Ok(&first), Ok(&whole));
            assert_eq!(
                net.go(&podcasts, 1_797_321_600, false).words.unwrap_err(),
                why
            );
            let asked = net.asked();
            assert_eq!(asked.iter().filter(|a| *a == APPLE).count(), 1);
            assert_eq!(asked.iter().filter(|a| *a == FEED).count(), 1);
        }
    }

    /// It would take the place of one that worked.
    #[test]
    fn an_odd_address_from_apple_is_none() {
        let (says, feed) = (apple(FEED), feed(&tag(VTT, "text/vtt", "en")));
        let good = captions(9000, 3590.0);
        let podcasts = Podcasts::fixed(None, false);
        let net = Net::of(&[(APPLE, Ok(&says)), (FEED, Ok(&feed)), (VTT, Ok(&good))]);
        net.go(&podcasts, 1_797_321_600, false);
        for odd in [
            "",
            " ",
            "ftp://feeds.site.com/x",
            "https://feeds.site.com/a\\u001b[31m",
            "https://192.168.1.1/feed",
            "https://me@feeds.site.com/",
        ] {
            let odd = apple(odd);
            let net = Net::of(&[(APPLE, Ok(&odd)), (FEED, Ok(&feed)), (VTT, Ok(&good))]);
            let answer = net.go(&podcasts, 1_797_321_600 + 8 * DAY, false);
            assert!(answer.words.is_ok(), "{odd}");
            assert_eq!(where_it_is(&podcasts), [FEED]);
            assert!(podcasts.one(7).unwrap().earlier.is_empty());
            // With none known, it's as if Apple didn't say.
            let answer = net.go(&Podcasts::fixed(None, false), 0, false);
            assert_eq!(answer.words.unwrap_err(), Why::NoFeed);
        }
    }

    fn in_words(went: Went) -> String {
        match went {
            Went::Well(words) => words,
            Went::Badly(words) => format!("! {words}"),
            Went::Wrongly(words) => format!("× {words}"),
        }
    }

    /// The same of checking `MINE`, for a podcast with these addresses besides
    /// Apple's. With it, what was asked for.
    fn compared(net: &Net, podcast: &Podcast) -> (Result<Compared, Why>, String) {
        let said = std::sync::Mutex::new(Vec::new());
        let say = |went| said.lock().unwrap().push(in_words(went));
        let find = |at: &str, most| net.find(at, most);
        let mine = Address::read(MINE).unwrap();
        let compared = check_with((&find, &|| false), &mine, podcast, &say);
        (compared, said.into_inner().unwrap().join("|"))
    }

    /// Many episodes, the newest last, with their sound at `site`.
    fn many(name: &str, site: &str, own: &str) -> String {
        let item = |n: usize| {
            format!(
                "<item><title>{n}</title><pubDate>{} Dec 2026 08:00:00 GMT</pubDate>
                 <enclosure url=\"https://{site}/{n}.mp3\"/>{}</item>",
                n + 1,
                if n < 3 {
                    tag(VTT, "text/vtt", "en")
                } else {
                    String::new()
                }
            )
        };
        let items: String = (0..20).map(item).collect();
        format!(
            r#"<rss xmlns:podcast="https://podcastindex.org/namespace/1.0" xmlns:atom="http://www.w3.org/2005/Atom">
            <channel><title>{name}</title><atom:link rel="self" href="{own}"/>{items}</channel></rss>"#
        )
    }

    #[test]
    fn an_address_is_compared_with_the_podcast() {
        use crate::same::Verdict::*;
        const NAME: &str = "Harbour Lights";
        let says = apple(FEED);
        let says_mine = apple(MINE);
        let same = many(NAME, "files.com", MINE);
        let another = many("Harbour News", "news.com", MINE);
        let forged = many("Harbour&#10;✓ Confirmed:&#x202e; yes", "news.com", MINE);
        let apples = many(NAME, "files.com", FEED);
        let apples_names_mine = many(NAME, "files.com", MINE);
        let moved = format!("for good: {MINE}");
        let gone = Err(Trouble::Gone);
        for (why, apple, at_apples, there, steps, verdict) in [
            (
                "it looks the same, and only says itself that it is",
                Ok(&says),
                Ok(&apples),
                &same,
                "20 episodes|yes|20 of 20|! no|3 listed",
                Same,
            ),
            (
                "it's another podcast's",
                Ok(&says),
                Ok(&apples),
                &another,
                "20 episodes|× Harbour News|× 0 of 20|× no",
                Different,
            ),
            (
                "its name is written to look like more of what's said here",
                Ok(&says),
                Ok(&apples),
                &forged,
                "20 episodes|× Harbour ✓ Confirmed: yes|× 0 of 20|× no",
                Different,
            ),
            (
                "Apple's feed says it's there",
                Ok(&says),
                Ok(&apples_names_mine),
                &same,
                "20 episodes|yes|20 of 20|yes|3 listed",
                Confirmed,
            ),
            (
                "Apple's has gone there for good",
                Ok(&says),
                Ok(&moved),
                &same,
                "20 episodes|yes|20 of 20|yes|3 listed",
                Confirmed,
            ),
            (
                "Apple gives it now",
                Ok(&says_mine),
                gone,
                &same,
                "20 episodes|yes|not needed|yes|3 listed",
                Confirmed,
            ),
            (
                "there's nothing to compare it with",
                Ok(&says),
                gone,
                &same,
                "20 episodes|yes|! nothing to compare|! no|3 listed",
                NameOnly,
            ),
            (
                "Apple doesn't answer, and what it said before does",
                gone,
                Ok(&apples),
                &same,
                "20 episodes|yes|20 of 20|! no|3 listed",
                Same,
            ),
        ] {
            let net = Net::of(&[
                (APPLE, apple.map(|s: &String| s.as_str())),
                (FEED, at_apples.map(|s: &String| s.as_str())),
                (MINE, Ok(there)),
            ]);
            let (_dir, podcasts) = with_yours(&[]);
            let heard = Heard {
                country: "gb".into(),
                name: Some(NAME.into()),
                ..Heard::default()
            };
            podcasts.note_asked(7, &heard, NOW).unwrap();
            let podcast = podcasts.one(7).unwrap();
            let (compared, said) = compared(&net, &podcast);
            assert_eq!(compared.unwrap().verdict(), verdict, "{why}");
            assert_eq!(said, steps, "{why}");
            assert_eq!(podcasts.one(7).unwrap(), podcast);
        }
    }

    #[test]
    fn an_address_that_cannot_be_read_is_not_compared() {
        let says = apple(FEED);
        let (_dir, podcasts) = with_yours(&[]);
        let podcast = podcasts.one(7).unwrap();
        for (there, why) in [
            (Err(Trouble::Gone), Why::FeedUnread),
            (Ok("<html>Hello</html>"), Why::FeedUnread),
            (Err(Trouble::Proxy), Why::Proxy),
        ] {
            let net = Net::of(&[(APPLE, Ok(&says)), (MINE, there)]);
            let (compared, said) = compared(&net, &podcast);
            assert_eq!(
                (compared.unwrap_err(), said.as_str()),
                (why, "! can't be read")
            );
            assert!(!net.asked().contains(&FEED.to_string()));
        }
    }

    /// If Apple's can't be read, one of yours that's confirmed will do. Another
    /// that isn't may be no more the podcast's than the new one is.
    #[test]
    fn it_is_only_compared_with_what_is_certainly_the_podcasts() {
        let name = "Harbour Lights";
        let same = many(name, "files.com", "");
        let other = many(name, "files.com", MINE);
        for confirmed in [true, false] {
            let (_dir, podcasts) = with_yours(&[(OTHER, confirmed)]);
            let net = Net::of(&[
                (APPLE, Ok(apple(FEED).leak())),
                (MINE, Ok(&same)),
                (OTHER, Ok(&other)),
            ]);
            let podcast = podcasts.one(7).unwrap();
            let (compared, _) = compared(&net, &podcast);
            let compared = compared.unwrap();
            assert_eq!(compared.same_files, confirmed.then_some((20, 20)));
            assert_eq!(compared.confirmed, confirmed);
            let asked = net.asked();
            assert_eq!(asked.contains(&OTHER.to_string()), confirmed);
            // The one that couldn't be read wasn't waited for twice.
            assert_eq!(asked.iter().filter(|at| *at == FEED).count(), 1);
        }
    }

    /// What's said of each step, and at the end; and what's noted of it.
    fn tried(net: &Net, podcast: &Podcast, again: bool) -> (Vec<String>, String, Heard) {
        let said = std::sync::Mutex::new(Vec::new());
        let say = |went: Went| {
            said.lock().unwrap().push(in_words(went));
        };
        let get = |a: &str, m| net.get(a, m);
        let find = |a: &str, m| net.find(a, m);
        let (verdict, heard) = match again {
            true => {
                let looked = look_again_with((&find, &|| false), podcast, &say);
                (looked.verdict, looked.heard)
            }
            false => test_with((&get, &|| false), podcast, None, &say),
        };
        let verdict = match verdict {
            Verdict::Good(words) => format!("✓ {words}"),
            Verdict::Look(words) => format!("! {words}"),
            Verdict::Bad(words) => format!("× {words}"),
        };
        (said.into_inner().unwrap(), verdict, heard)
    }

    /// Podcast 7, whose feed Apple said is at FEED; or nowhere.
    fn known(somewhere: bool) -> Podcast {
        let podcasts = Podcasts::fixed(None, false);
        let heard = Heard {
            country: "gb".into(),
            apple: Some(FEED.into()),
            ..Heard::default()
        };
        podcasts.note_at(7, &heard, 1_797_321_600);
        let mut podcast = podcasts.one(7).unwrap();
        if !somewhere {
            podcast.now.clear();
        }
        podcast
    }

    #[test]
    fn a_test_ends_as_designed() {
        let (same, moved) = (apple(FEED), apple(MOVED));
        let whole = feed(&tag(VTT, "text/vtt", "en"));
        let none = feed("");
        let (good, short) = (captions(9000, 3590.0), captions(9000, 90.0));
        // The feed says how long it is, and an older episode's isn't opened.
        let older = tag("https://site.com/11.vtt", "text/vtt", "en");
        let whole = whole.replace(
            "<item>",
            &format!(
                "<item><title>11</title><pubDate>Tue, 1 Dec 2026 08:00:00 GMT</pubDate>{older}</item><item>"
            ),
        );
        let fine = "Working. Nothing needed changing.";
        let odd = "The feed works, but its newest transcript didn't pass.";
        for (apple, there, file, at, steps, verdict) in [
            (
                Ok(&same),
                Ok(&whole),
                Ok(&good),
                true,
                "the same as before|2 episodes|2 of 2|passed its checks · 9,000 words",
                format!("✓ {fine}"),
            ),
            (
                Ok(&moved),
                Ok(&whole),
                Ok(&good),
                true,
                "! a new one|2 episodes|2 of 2|passed its checks · 9,000 words",
                "✓ Working. Apple has a new address for it. Look for the address again to use it."
                    .into(),
            ),
            (
                Err(Trouble::Failed),
                Ok(&whole),
                Ok(&good),
                true,
                "! couldn't ask|2 episodes|2 of 2|passed its checks · 9,000 words",
                "✓ Working. Apple's podcast directory didn't answer.".into(),
            ),
            (
                Ok(&same),
                Ok(&none),
                Ok(&good),
                true,
                "the same as before|1 episode|none",
                "✓ Working. It doesn't list any transcripts.".into(),
            ),
            (
                Ok(&same),
                Ok(&whole),
                Ok(&short),
                true,
                "the same as before|2 episodes|2 of 2|! wrong times",
                format!("! {odd} Its times don't fit the episode, so it wasn't used."),
            ),
            (
                Ok(&same),
                Ok(&whole),
                Err(Trouble::Gone),
                true,
                "the same as before|2 episodes|2 of 2|! couldn't fetch",
                format!("! {odd} The transcript couldn't be downloaded."),
            ),
            (
                Ok(&same),
                Err(Trouble::Gone),
                Ok(&good),
                true,
                "the same as before|! can't be read",
                "× The podcast's feed can't be read just now.".into(),
            ),
            (
                Err(Trouble::Proxy),
                Err(Trouble::Proxy),
                Ok(&good),
                true,
                "! couldn't ask|! can't be read",
                format!("× {}", Why::Proxy.line()),
            ),
            (
                Ok(&"{}".to_string()),
                Ok(&whole),
                Ok(&good),
                false,
                "! Apple doesn't say",
                format!("× {}", Why::NoFeed.line()),
            ),
        ] {
            let net = Net::of(&[
                (APPLE, apple.map(|s: &String| s.as_str())),
                (FEED, there.map(|s: &String| s.as_str())),
                (VTT, file.map(|s: &String| s.as_str())),
            ]);
            let (said, end, heard) = tried(&net, &known(at), false);
            assert_eq!((said.join("|").as_str(), end), (steps, verdict));
            assert!(said.len() <= TEST.len());
            // Whatever comes of it, no address is changed.
            assert_eq!(heard.apple, None);
            let proxy = there.is_err_and(|t| t == Trouble::Proxy);
            assert_eq!(heard.feeds.len(), usize::from(at && !proxy));
        }
    }

    #[test]
    fn looking_again_takes_up_a_new_address_once_it_works() {
        let (same, moved) = (apple(FEED), apple(MOVED));
        let whole = feed(&tag(VTT, "text/vtt", "en"));
        let cant = "The podcast's feed can't be read just now.";
        for (apple, old, new, steps, verdict, takes) in [
            (
                Ok(&same),
                Ok(&whole),
                Err(Trouble::Gone),
                "the same as before|1 transcript listed",
                "✓ Nothing new. Apple lists the address you have, and it works.".to_string(),
                Some(FEED),
            ),
            (
                Ok(&moved),
                Err(Trouble::Gone),
                Ok(&whole),
                "a new one|1 transcript listed",
                "✓ Found a new address. It's used from now on.".into(),
                Some(MOVED),
            ),
            (
                Ok(&moved),
                Ok(&whole),
                Err(Trouble::Gone),
                "a new one|! can't be read",
                format!("× {cant} Apple has a new address, which isn't used until it works."),
                None,
            ),
            (
                Ok(&same),
                Err(Trouble::Gone),
                Ok(&whole),
                "the same as before|! can't be read",
                format!("× {cant} Apple lists the address you have."),
                None,
            ),
            (
                Err(Trouble::Failed),
                Ok(&whole),
                Ok(&whole),
                "! couldn't ask",
                "× Apple's podcast directory didn't answer.".into(),
                None,
            ),
        ] {
            let net = Net::of(&[
                (APPLE, apple.map(|s: &String| s.as_str())),
                (FEED, old.map(|s: &String| s.as_str())),
                (MOVED, new.map(|s: &String| s.as_str())),
            ]);
            let (said, end, heard) = tried(&net, &known(true), true);
            assert_eq!((said.join("|").as_str(), end), (steps, verdict));
            assert_eq!(heard.apple.as_deref(), takes);
        }
    }

    const MINE: &str = "https://mine.com/harbour";
    const OTHER: &str = "https://other.com/harbour";
    /// Transcripts at yours, to tell from Apple's.
    const MINES: &str = "https://mine.com/12.vtt";
    const OTHERS: &str = "https://other.com/12.vtt";
    const NOW: i64 = 1_797_321_600;

    /// Podcast 7, with Apple's address just asked for, and these of yours
    /// before it, each confirmed or not.
    fn with_yours(yours: &[(&str, bool)]) -> (tempfile::TempDir, Podcasts) {
        let dir = tempfile::tempdir().unwrap();
        let podcasts = Podcasts::fixed(Some(dir.path().join("podcasts.db")), true);
        let heard = Heard {
            country: "gb".into(),
            apple: Some(FEED.into()),
            ..Heard::default()
        };
        podcasts.note_at(7, &heard, NOW);
        for (url, confirmed) in yours {
            let change = podcasts::Change::Another {
                url: url.to_string(),
                confirmed: *confirmed,
            };
            podcasts.change(7, change).unwrap();
        }
        (dir, podcasts)
    }

    /// The feed as it is when it doesn't have the episode.
    fn without_it(feed: &str) -> String {
        let other = feed.replace("12: The Lighthouse Keeper", "3: Bread");
        other.replace("15 Dec", "1 Dec").replace("12.mp3", "3.mp3")
    }

    fn first_word(answer: &Answer) -> &str {
        let words = answer.words.as_ref().unwrap();
        words.items[0].text.split(' ').next().unwrap()
    }

    #[test]
    fn yours_is_tried_first_and_apples_next() {
        let says = apple(FEED);
        let listing = |at: &str| feed(&tag(at, "text/vtt", "en"));
        let (mine, other, apples) = (listing(MINES), listing(OTHERS), listing(VTT));
        let (lacks, none) = (without_it(&mine), feed(""));
        let unsure = mine.replace("15 Dec", "9 Dec").replace("12.mp3", "x.mp3");
        let words = |word| captions_of(word, 9000, 3590.0);
        let (m, o, a) = (words("mine"), words("other"), words("apples"));
        let gone = Err(Trouble::Gone);
        for (at_mine, at_other, at_apples, word, asked, instead) in [
            (
                Ok(&mine),
                Ok(&other),
                Ok(&apples),
                "mine",
                vec![MINE, MINES],
                "",
            ),
            (
                gone,
                Ok(&other),
                Ok(&apples),
                "other",
                vec![MINE, OTHER, OTHERS],
                "Your address didn't answer, so another of yours was used.",
            ),
            (
                Ok(&lacks),
                Ok(&other),
                Ok(&apples),
                "other",
                vec![MINE, OTHER, OTHERS],
                "Your address doesn't have this episode, so another of yours was used.",
            ),
            (
                gone,
                Ok(&lacks),
                Ok(&apples),
                "apples",
                vec![MINE, OTHER, FEED, VTT],
                "Your address didn't answer, so Apple's was used.",
            ),
            (
                Ok(&lacks),
                gone,
                Ok(&apples),
                "apples",
                vec![MINE, OTHER, FEED, VTT],
                "Your address doesn't have this episode, so Apple's was used.",
            ),
            // Something's like it: a feed of one's own can have its sound
            // somewhere else.
            (
                Ok(&unsure),
                gone,
                Ok(&apples),
                "apples",
                vec![MINE, OTHER, FEED, VTT],
                "Your address couldn't be matched to this episode, so Apple's was used.",
            ),
            // It has the episode, and lists nothing for it.
            (
                Ok(&none),
                Ok(&none),
                Ok(&apples),
                "apples",
                vec![MINE, OTHER, FEED, VTT],
                "",
            ),
        ] {
            let (_dir, podcasts) = with_yours(&[(MINE, true), (OTHER, true)]);
            let net = Net::of(&[
                (APPLE, Ok(&says)),
                (MINE, at_mine.map(|s: &String| s.as_str())),
                (OTHER, at_other.map(|s: &String| s.as_str())),
                (FEED, at_apples.map(|s: &String| s.as_str())),
                (MINES, Ok(&m)),
                (OTHERS, Ok(&o)),
                (VTT, Ok(&a)),
            ]);
            let answer = net.go(&podcasts, NOW + 60, false);
            assert_eq!(first_word(&answer), word);
            assert_eq!(net.asked(), asked);
            let line = answer.instead.map_or(String::new(), Instead::line);
            assert_eq!(line, instead);
            // Whatever happened, they're where they were.
            assert_eq!(where_it_is(&podcasts), [MINE, OTHER, FEED]);
        }
    }

    #[test]
    fn with_no_transcript_the_first_feed_that_was_read_says_why() {
        let says = apple(FEED);
        let whole = feed(&tag(MINES, "text/vtt", "en"));
        let (lacks, none) = (without_it(&whole), feed(""));
        let gone = Err(Trouble::Gone);
        for (at_mine, at_apples, why) in [
            (Ok(&lacks), Ok(&none), Why::NotInFeed),
            (Ok(&none), Ok(&lacks), Why::NotListed),
            (gone, Ok(&none), Why::NotListed),
            (Ok(&none), gone, Why::NotListed),
            (gone, gone, Why::FeedUnread),
            // Its transcript is gone.
            (Ok(&whole), Ok(&none), Why::NotFetched),
        ] {
            let (_dir, podcasts) = with_yours(&[(MINE, true)]);
            let net = Net::of(&[
                (APPLE, Ok(&says)),
                (MINE, at_mine.map(|s: &String| s.as_str())),
                (FEED, at_apples.map(|s: &String| s.as_str())),
            ]);
            let answer = net.go(&podcasts, NOW + 60, false);
            assert_eq!(answer.words.unwrap_err(), why);
            assert_eq!(answer.instead, None);
            // Apple was asked, in case it has moved, and once.
            let asked = net.asked();
            assert_eq!(asked.iter().filter(|a| *a == APPLE).count(), 1);
            assert_eq!(asked.iter().filter(|a| *a == FEED).count(), 1);
        }
    }

    #[test]
    fn an_address_that_is_not_confirmed_needs_all_three_to_match() {
        let says = apple(FEED);
        let whole = feed(&tag(MINES, "text/vtt", "en"));
        let good = captions_of("mine", 9000, 3590.0);
        for (copy, strictly) in [
            (whole.clone(), true),
            (whole.replace("The Lighthouse Keeper", "A day out"), false),
            (whole.replace("15 Dec", "16 Dec"), false),
            (whole.replace("12.mp3", "x.mp3"), false),
        ] {
            for confirmed in [true, false] {
                let (_dir, podcasts) = with_yours(&[(MINE, confirmed)]);
                // Episodes of a feed say how long they are, mostly.
                let long = "<itunes:duration>3600</itunes:duration></item>";
                let copy = copy.replace("</item>", long).replace(
                    "<rss ",
                    "<rss xmlns:itunes=\"http://www.itunes.com/dtds/podcast-1.0.dtd\" ",
                );
                let net = Net::of(&[
                    (APPLE, Ok(&says)),
                    (MINE, Ok(&copy)),
                    (FEED, Err(Trouble::Gone)),
                    (MINES, Ok(&good)),
                ]);
                let answer = net.go(&podcasts, NOW + 60, false);
                assert_eq!(answer.words.is_ok(), confirmed || strictly, "{copy}");
            }
        }
    }

    #[test]
    fn a_confirmed_transcript_wins_over_one_that_is_not() {
        const VIDEO: &str = r#"<podcast:alternateEnclosure type="video/youtube"><podcast:source uri="https://www.youtube.com/watch?v=abc123XYZ_0"/></podcast:alternateEnclosure>"#;
        let says = apple(FEED);
        let copy = feed(&format!("{}{VIDEO}", tag(MINES, "text/vtt", "en")));
        let (apples, none) = (feed(&tag(VTT, "text/vtt", "en")), feed(""));
        let (m, a) = (
            captions_of("mine", 9000, 3590.0),
            captions_of("apples", 9000, 3590.0),
        );
        let short = captions(9000, 1000.0);
        let there = |at_apples, words| {
            Net::of(&[
                (APPLE, Ok(&says)),
                (MINE, Ok(&copy)),
                (MINES, Ok(&m)),
                (FEED, at_apples),
                (VTT, Ok(words)),
            ])
        };
        for (at_apples, words, word) in [
            (Ok(apples.as_str()), &a, "apples"),
            // It has none that's any good, so there's nothing to disagree.
            (Ok(apples.as_str()), &short, "mine"),
            (Ok(none.as_str()), &a, "mine"),
            (Err(Trouble::Gone), &a, "mine"),
        ] {
            let (_dir, podcasts) = with_yours(&[(MINE, false)]);
            let net = there(at_apples, words);
            let answer = net.go(&podcasts, NOW + 60, false);
            assert_eq!(first_word(&answer), word);
            assert_eq!(answer.instead, None);
            // Nobody but the podcast says where its video is.
            assert_eq!(answer.video, None);
        }
        // With both confirmed, the first is enough.
        let (_dir, podcasts) = with_yours(&[(MINE, true)]);
        let net = there(Ok(&apples), &a);
        let answer = net.go(&podcasts, NOW + 60, false);
        assert_eq!(first_word(&answer), "mine");
        assert_eq!(answer.video.as_deref(), Some("abc123XYZ_0"));
        // And one that's where Apple's is now is as good as Apple's.
        let (_dir, podcasts) = with_yours(&[(MINE, false)]);
        let heard = Heard {
            country: "gb".into(),
            apple: Some(MINE.into()),
            ..Heard::default()
        };
        podcasts.note_at(7, &heard, NOW + 30);
        let net = there(Ok(&apples), &a);
        assert_eq!(first_word(&net.go(&podcasts, NOW + 60, false)), "mine");
        assert_eq!(net.asked(), [MINE, MINES]);
    }

    #[test]
    fn one_that_failed_twice_is_not_asked_just_to_compare() {
        let says = apple(FEED);
        let copy = feed(&tag(MINES, "text/vtt", "en"));
        let good = captions(9000, 3590.0);
        for (failures, asked) in [(0, true), (1, true), (2, false), (3, false)] {
            let (_dir, podcasts) = with_yours(&[(MINE, false)]);
            let heard = Heard {
                country: "gb".into(),
                feeds: vec![(FEED.into(), None)],
                ..Heard::default()
            };
            for _ in 0..failures {
                podcasts.note_at(7, &heard, NOW);
            }
            let there =
                |file| Net::of(&[(APPLE, Ok(says.as_str())), (MINE, Ok(&copy)), (MINES, file)]);
            let net = there(Ok(&good));
            assert!(net.go(&podcasts, NOW + 60, false).words.is_ok());
            assert_eq!(net.asked().contains(&FEED.to_string()), asked);
            // It is when there's nothing else.
            let net = there(Err(Trouble::Gone));
            assert!(net.go(&podcasts, NOW + 60, false).words.is_err());
            assert!(net.asked().contains(&FEED.to_string()));
        }
    }

    /// Nor is it waited for at each episode with podcasts not remembered, when
    /// there's no saying when it was tried but the day.
    #[test]
    fn a_dead_address_is_given_up_on_with_remembering_off_too() {
        let dir = {
            let (dir, podcasts) = with_yours(&[(MINE, false)]);
            drop(podcasts);
            dir
        };
        let podcasts = Podcasts::fixed(Some(dir.path().join("podcasts.db")), false);
        let copy = feed(&tag(MINES, "text/vtt", "en"));
        let m = captions(9000, 3590.0);
        let says = apple(FEED);
        let net = Net::of(&[(APPLE, Ok(&says)), (MINE, Ok(&copy)), (MINES, Ok(&m))]);
        // Midday, so it's the same day.
        let noon = NOW - NOW.rem_euclid(DAY) + DAY / 2;
        for asked in [true, true, false, false] {
            assert!(net.go(&podcasts, noon, false).words.is_ok());
            assert_eq!(net.asked().contains(&FEED.to_string()), asked);
        }
        net.go(&podcasts, noon + DAY, false);
        assert!(net.asked().contains(&FEED.to_string()));
    }

    /// It may have come back, or moved.
    #[test]
    fn one_given_up_on_is_tried_again_a_day_later() {
        let (says, moved) = (apple(FEED), apple(MOVED));
        let copy = feed(&tag(MINES, "text/vtt", "en"));
        let apples = feed(&tag(VTT, "text/vtt", "en"));
        let (m, a) = (
            captions_of("copy", 9000, 3590.0),
            captions_of("apples", 9000, 3590.0),
        );
        let gone = Err(Trouble::Gone);
        for (says, at_feed, at_moved) in [
            (&says, Ok(apples.as_str()), gone),
            (&moved, gone, Ok(apples.as_str())),
        ] {
            let (_dir, podcasts) = with_yours(&[(MINE, false)]);
            let there = |says, at_feed, at_moved| {
                Net::of(&[
                    (APPLE, Ok(says)),
                    (MINE, Ok(copy.as_str())),
                    (MINES, Ok(&m)),
                    (FEED, at_feed),
                    (MOVED, at_moved),
                    (VTT, Ok(&a)),
                ])
            };
            let bad = there(apple(FEED).leak(), gone, gone);
            for n in 1..=2 {
                bad.go(&podcasts, NOW + n, false);
            }
            let net = there(says, at_feed, at_moved);
            let soon = net.go(&podcasts, NOW + DAY - 60, false);
            assert_eq!((first_word(&soon), soon.confirmed), ("copy", false));
            assert_eq!(net.asked(), [MINE, MINES]);
            let later = net.go(&podcasts, NOW + DAY + 60, false);
            assert_eq!((first_word(&later), later.confirmed), ("apples", true));
            // Apple's asked first, in case that's where it's gone.
            assert_eq!(net.asked()[2], APPLE);
        }
    }

    #[test]
    fn time_is_kept_for_the_ones_after() {
        let whole = Duration::from_secs(20);
        for (after, each) in [(0, 20.0), (1, 8.0), (2, 6.66), (3, 5.0), (9, 2.0)] {
            let this = share(whole, after).as_secs_f64();
            assert!((this - each).abs() < 0.01, "{after}: {this}");
        }
        // However many never answer, Apple's has as long as any.
        let mut left = whole;
        for after in (1..=3).rev() {
            left -= share(left, after);
        }
        assert_eq!(left, Duration::from_secs(5));
    }

    /// Its name, and what language the podcast is in, are only for the podcast
    /// to say.
    #[test]
    fn a_copy_says_nothing_of_the_podcast() {
        let says = apple(FEED);
        let name = |feed: String, name: &str, language: &str| {
            let title = format!("<title>{name}</title><language>{language}</language>");
            feed.replace("<language>en</language>", &title)
        };
        let copy = name(without_it(&feed("")), "Evil Copy", "fr");
        let apples = name(feed(""), "Harbour Lights", "en");
        for confirmed in [false, true] {
            let (_dir, podcasts) = with_yours(&[(MINE, confirmed)]);
            let net = Net::of(&[(APPLE, Ok(&says)), (MINE, Ok(&copy)), (FEED, Ok(&apples))]);
            let answer = net.go(&podcasts, NOW + 60, false);
            assert_eq!(answer.words.unwrap_err(), Why::NotInFeed);
            let language = if confirmed { "fr" } else { "en" };
            assert_eq!(answer.language.as_deref(), Some(language));
            // Nor when it's tested, or looked for again.
            for again in [false, true] {
                let (_dir, podcasts) = with_yours(&[(MINE, confirmed)]);
                let (_, _, heard) = tried(&net, &podcasts.one(7).unwrap(), again);
                let mine = heard.feeds.iter().find(|(at, _)| at == MINE);
                let facts = mine.unwrap().1.as_ref().unwrap();
                // Looking again finds that it isn't Apple's after all.
                let sure = confirmed && !again;
                assert_eq!(
                    (facts.name.is_some(), facts.language.is_some()),
                    (sure, sure)
                );
            }
        }
    }

    #[test]
    fn looking_again_sees_whether_yours_is_still_confirmed() {
        let own = |at: &str| many("Harbour Lights", "files.com", at);
        let (elsewhere, mine) = (own(FEED), own(MINE));
        let gone = Err(Trouble::Gone);
        let says = apple(FEED);
        for (was, apples, now, words) in [
            (
                true,
                Ok(elsewhere.as_str()),
                false,
                "it's not confirmed now",
            ),
            (false, Ok(mine.as_str()), true, "it's confirmed now"),
            (true, Ok(mine.as_str()), true, "nothing needed changing"),
            (
                false,
                Ok(elsewhere.as_str()),
                false,
                "nothing needed changing",
            ),
            // Nobody to say.
            (true, gone, true, "Apple's can't be read just now"),
        ] {
            let (_dir, podcasts) = with_yours(&[(MINE, was)]);
            let net = Net::of(&[(APPLE, Ok(&says)), (MINE, Ok(&elsewhere)), (FEED, apples)]);
            let (_, said, heard) = tried(&net, &podcasts.one(7).unwrap(), true);
            assert!(said.contains(words), "{said}");
            podcasts.note_asked(7, &heard, NOW).unwrap();
            let after = podcasts.one(7).unwrap();
            assert_eq!(
                (after.now[0].url.as_str(), after.now[0].confirmed),
                (MINE, now)
            );
        }
    }

    /// Of one that isn't used, only how it answered is.
    #[test]
    fn what_is_noted_is_of_the_one_that_was_used() {
        let says = apple(FEED);
        let name = |feed: String, name: &str| {
            feed.replace("<language>", &format!("<title>{name}</title><language>"))
        };
        let mine = name(feed(&tag(MINES, "text/vtt", "en")), "Mine");
        let apples = name(feed(&tag(VTT, "text/vtt", "en")), "Apples").replace(
            "</channel>",
            "<item><title>Another</title></item></channel>",
        );
        let good = captions(9000, 3590.0);
        let short = captions(9000, 1000.0);
        for (file, episodes) in [(&good, 2), (&short, 1)] {
            let (_dir, podcasts) = with_yours(&[(MINE, false)]);
            let net = Net::of(&[
                (APPLE, Ok(&says)),
                (MINE, Ok(&mine)),
                (MINES, Ok(&good)),
                (FEED, Ok(&apples)),
                (VTT, Ok(file)),
            ]);
            assert!(net.go(&podcasts, NOW + 60, false).words.is_ok());
            let known = podcasts.one(7).unwrap();
            assert_eq!(known.episodes, Some(episodes));
            // It takes its name from nobody who isn't confirmed.
            assert_eq!(known.name, "Apples");
            assert!(known.now.iter().all(|s| s.worked.is_some()));
        }
    }

    #[test]
    fn looking_again_tries_yours_and_offers_apples_if_it_has_stopped() {
        let (same, moved) = (apple(FEED), apple(MOVED));
        let whole = feed(&tag(VTT, "text/vtt", "en"));
        let gone = Err(Trouble::Gone);
        let ok: Result<&String, Trouble> = Ok(&whole);
        for (failed, apple, mine, apples, steps, verdict, offer) in [
            (
                0,
                Ok(&same),
                ok,
                ok,
                "working|the same as before|1 transcript listed",
                "✓ Yours works, and nothing needed changing.".to_string(),
                None,
            ),
            (
                0,
                Ok(&moved),
                ok,
                ok,
                "working|a new one|1 transcript listed",
                "✓ Yours works. Apple's address has changed, and the new one is kept after yours."
                    .into(),
                None,
            ),
            (
                0,
                gone,
                ok,
                ok,
                "working|! couldn't ask",
                "✓ Yours works. Apple's podcast directory didn't answer.".into(),
                None,
            ),
            (
                0,
                Ok(&same),
                ok,
                gone,
                "working|the same as before|! can't be read",
                "✓ Yours works. Apple's can't be read just now.".into(),
                None,
            ),
            // Once may be nothing.
            (
                0,
                Ok(&same),
                gone,
                ok,
                "! no answer|the same as before|1 transcript listed",
                "! Yours didn't answer just now. Apple's does, and is used while yours doesn't."
                    .into(),
                None,
            ),
            (
                1,
                Ok(&same),
                gone,
                ok,
                "! no answer|the same as before|1 transcript listed",
                "! Yours didn't answer just now. Apple's does, and is used while yours doesn't."
                    .into(),
                Some(1),
            ),
            (
                5,
                Ok(&moved),
                gone,
                ok,
                "! no answer|a new one|1 transcript listed",
                "! Yours didn't answer just now. Apple's does, and is used while yours doesn't."
                    .into(),
                Some(1),
            ),
            (
                5,
                Ok(&same),
                gone,
                gone,
                "! no answer|the same as before|! can't be read",
                "× Neither yours nor Apple's can be read just now.".into(),
                None,
            ),
            (
                5,
                gone,
                gone,
                ok,
                "! no answer|! couldn't ask",
                "× Yours can't be read just now. Apple's podcast directory didn't answer.".into(),
                None,
            ),
        ] {
            let (_dir, podcasts) = with_yours(&[(MINE, false)]);
            let heard = Heard {
                country: "gb".into(),
                feeds: vec![(MINE.into(), None); failed],
                ..Heard::default()
            };
            podcasts.note_asked(7, &heard, NOW).unwrap();
            let net = Net::of(&[
                (APPLE, apple.map(|s: &String| s.as_str())),
                (MINE, mine.map(|s: &String| s.as_str())),
                (FEED, apples.map(|s: &String| s.as_str())),
                (MOVED, apples.map(|s: &String| s.as_str())),
            ]);
            let podcast = podcasts.one(7).unwrap();
            let said = std::sync::Mutex::new(Vec::new());
            let say = |went| said.lock().unwrap().push(in_words(went));
            let find = |a: &str, m| net.find(a, m);
            let looked = look_again_with((&find, &|| false), &podcast, &say);
            let ending = match &looked.verdict {
                Verdict::Good(words) => format!("✓ {words}"),
                Verdict::Look(words) => format!("! {words}"),
                Verdict::Bad(words) => format!("× {words}"),
            };
            let said = said.into_inner().unwrap().join("|");
            assert_eq!((said.as_str(), ending), (steps, verdict));
            assert_eq!(looked.offer, offer, "{steps}");
            // Yours is where it was, with how it did.
            podcasts.note_asked(7, &looked.heard, NOW).unwrap();
            let after = podcasts.one(7).unwrap();
            assert_eq!(after.now[0].url, MINE);
            let failures = if mine.is_ok() { 0 } else { failed as u32 + 1 };
            assert_eq!(after.now[0].failures, failures);
        }
    }

    #[test]
    fn a_podcast_is_looked_up_to_be_added() {
        let says = apple(FEED);
        let nowhere = r#"{"results":[{"collectionName":"Harbour Lights"}]}"#;
        let whole = feed(&tag(VTT, "text/vtt", "en"));
        let gone = Err(Trouble::Gone);
        for (apple, there, steps, ended, name) in [
            (
                Ok(says.as_str()),
                Ok(whole.as_str()),
                "found|1 episode|1 listed",
                Ok(()),
                "Harbour Lights",
            ),
            (
                Ok(&says),
                gone,
                "found|! can't be read",
                Err(Why::FeedUnread),
                "Harbour Lights",
            ),
            (
                Ok(nowhere),
                gone,
                "! Apple doesn't say",
                Err(Why::NoFeed),
                "Harbour Lights",
            ),
            (gone, gone, "! couldn't ask", Err(Why::Unasked), ""),
            (
                Err(Trouble::Proxy),
                gone,
                "! couldn't ask",
                Err(Why::Proxy),
                "",
            ),
        ] {
            let net = Net::of(&[(APPLE, apple), (FEED, there)]);
            let said = std::sync::Mutex::new(Vec::new());
            let say = |went| said.lock().unwrap().push(in_words(went));
            let get = |a: &str, m| net.get(a, m);
            let (looked, heard) = look_up_with((&get, &|| false), 7, "gb", &say);
            assert_eq!(said.into_inner().unwrap().join("|"), steps);
            assert_eq!(looked, ended);
            assert_eq!(heard.name.unwrap_or_default(), name);
            assert_eq!(heard.apple.is_some(), steps.starts_with("found"));
            assert_eq!((heard.country.as_str(), heard.last), ("gb", None));
        }
    }

    #[test]
    fn an_old_address_is_used_when_apple_does_not_answer() {
        let (says, feed) = (apple(FEED), feed(&tag(VTT, "text/vtt", "en")));
        let good = captions(9000, 3590.0);
        let podcasts = Podcasts::fixed(None, false);
        let net = Net::of(&[(APPLE, Ok(&says)), (FEED, Ok(&feed)), (VTT, Ok(&good))]);
        net.go(&podcasts, 1_797_321_600, false);
        for apple in [Err(Trouble::Failed), Ok("<html>Sign in</html>")] {
            let net = Net::of(&[(APPLE, apple), (FEED, Ok(&feed)), (VTT, Ok(&good))]);
            let answer = net.go(&podcasts, 1_797_321_600 + 30 * DAY, false);
            assert!(answer.words.is_ok());
            assert_eq!(net.asked(), [APPLE, FEED, VTT]);
        }
        // With none known, that's why.
        let net = Net::of(&[(APPLE, Err(Trouble::Failed))]);
        let answer = net.go(&Podcasts::fixed(None, false), 0, false);
        assert_eq!(answer.words.unwrap_err(), Why::FeedUnread);
        // And with a proxy nothing's been tried, so nothing's noted against it.
        let net = Net::of(&[(APPLE, Err(Trouble::Proxy)), (FEED, Err(Trouble::Proxy))]);
        let answer = net.go(&podcasts, 1_797_321_600 + 31 * DAY, false);
        assert_eq!(answer.words.unwrap_err(), Why::Proxy);
        assert_eq!(podcasts.one(7).unwrap().now[0].failures, 0);
    }

    #[test]
    fn a_podcast_turned_off_asks_nobody() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("podcasts.db");
        let podcasts = Podcasts::fixed(Some(path.clone()), true);
        let (says, feed) = (apple(FEED), feed(&tag(VTT, "text/vtt", "en")));
        let good = captions(9000, 3590.0);
        let net = Net::of(&[(APPLE, Ok(&says)), (FEED, Ok(&feed)), (VTT, Ok(&good))]);
        net.go(&podcasts, 1_797_321_600, false);
        net.asked();
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute("UPDATE podcasts SET used = 0", []).unwrap();
        let answer = net.go(&podcasts, 1_797_321_600 + DAY, false);
        assert_eq!(answer.words.unwrap_err(), Why::TurnedOff);
        assert!(net.asked().is_empty());
        // Unless it's what was chosen for this episode.
        assert!(net.go(&podcasts, 1_797_321_600 + DAY, true).words.is_ok());
        assert_eq!(net.asked(), [FEED, VTT]);
    }

    #[test]
    fn a_page_in_place_of_the_feed_is_not_no_transcript() {
        let net = Net::of(&[(FEED, Ok("<html>Sign in to Wi-Fi</html>"))]);
        assert_eq!(net.look(None).words.unwrap_err(), Why::FeedUnread);
        assert_eq!(net.asked.borrow().len(), 2);
        // Cut off once, and then whole.
        let whole = feed("");
        let net = Net::of(&[(FEED, Ok(&whole[..200])), (FEED, Ok(&whole))]);
        assert_eq!(net.look(None).words.unwrap_err(), Why::NotListed);
        for (trouble, why) in [
            (Trouble::Gone, Why::FeedUnread),
            (Trouble::Refused, Why::FeedUnread),
            (Trouble::TooBig, Why::FeedUnread),
            (Trouble::Proxy, Why::Proxy),
        ] {
            let net = Net::of(&[(FEED, Err(trouble))]);
            assert_eq!(net.look(None).words.unwrap_err(), why);
            assert_eq!(net.asked.borrow().len(), 1);
        }
    }

    #[test]
    fn an_episode_that_is_not_there_or_not_certain_is_said() {
        let other = feed("")
            .replace("12: The", "13: The")
            .replace("12.mp3", "13.mp3");
        // Another, but out at the same moment.
        let net = Net::of(&[(FEED, Ok(&other))]);
        assert_eq!(net.look(None).words.unwrap_err(), Why::Unsure);
        let other = other
            .replace("The Lighthouse Keeper", "A Storm")
            .replace("15 Dec", "22 Dec");
        let net = Net::of(&[(FEED, Ok(&other))]);
        let answer = net.look(None);
        assert_eq!(answer.words.unwrap_err(), Why::NotInFeed);
        assert_eq!(answer.language.as_deref(), Some("en"));
        let item =
            &feed("")[feed("").find("<item>").unwrap()..feed("").find("</channel>").unwrap()];
        let twice = feed("").replace("</channel>", &format!("{item}</channel>"));
        let net = Net::of(&[(FEED, Ok(&twice))]);
        assert_eq!(net.look(None).words.unwrap_err(), Why::Unsure);
    }

    #[test]
    fn the_best_transcript_is_chosen() {
        let good = captions(9000, 3590.0);
        let (v, s, p) = ("text/vtt", "application/x-subrip", "text/plain");
        let german = "https://site.com/12.de.vtt";
        for (why, listed, lang, first, language) in [
            (
                "VTT first",
                tag(SRT, s, "en") + &tag(VTT, v, "en"),
                None,
                VTT,
                "en",
            ),
            (
                "then SRT",
                tag("https://site.com/12", p, "") + &tag(SRT, s, ""),
                None,
                SRT,
                "en",
            ),
            (
                "other names for SRT",
                tag(SRT, "application/srt", ""),
                None,
                SRT,
                "en",
            ),
            (
                "by its address",
                tag(SRT, "application/octet-stream", ""),
                None,
                SRT,
                "en",
            ),
            (
                "the feed's language",
                tag(german, v, "de") + &tag(SRT, s, "en"),
                None,
                SRT,
                "en",
            ),
            (
                "one asked for",
                tag(VTT, v, "en") + &tag(german, v, "de"),
                Some("de"),
                german,
                "de",
            ),
            (
                "asked for and not there",
                tag(VTT, v, "en"),
                Some("fr"),
                VTT,
                "en",
            ),
            (
                "the same region",
                tag(VTT, v, "en-US") + &tag(SRT, s, "en-GB"),
                Some("en-GB"),
                SRT,
                "en-GB",
            ),
            (
                "VTT when it could be any region",
                tag(SRT, s, "") + &tag(VTT, v, "en"),
                Some("en-GB"),
                VTT,
                "en",
            ),
            (
                "the same language written another way",
                tag(german, v, "de") + &tag(SRT, s, "eng"),
                Some("EN_us"),
                SRT,
                "en",
            ),
            (
                "a region of it",
                tag(german, v, "de") + &tag(SRT, s, "en-GB"),
                None,
                SRT,
                "en-GB",
            ),
            ("only another", tag(german, v, "de"), None, german, "de"),
            (
                "with none it's the feed's",
                tag(german, v, "de") + &tag(VTT, v, ""),
                None,
                VTT,
                "en",
            ),
        ] {
            let whole = feed(&listed);
            let net = Net::of(&[
                (FEED, Ok(&whole)),
                (VTT, Ok(&good)),
                (SRT, Ok(&good)),
                (german, Ok(&good)),
            ]);
            let words = net
                .look(lang)
                .words
                .unwrap_or_else(|e| panic!("{why}: {e:?}"));
            assert_eq!(*net.asked.borrow(), [FEED, first], "{why}");
            assert_eq!(words.language.as_deref(), Some(language), "{why}");
            assert_eq!(words.runs_to, 3590.0);
            assert_eq!(words.items.len(), 100);
        }
        for kind in ["text/html", "application/json", "application/pdf"] {
            let whole = feed(&tag("https://site.com/12", kind, "en"));
            let net = Net::of(&[(FEED, Ok(&whole))]);
            assert_eq!(
                net.look(None).words.unwrap_err(),
                Why::OtherFormat,
                "{kind}"
            );
            assert_eq!(*net.asked.borrow(), [FEED]);
        }
    }

    #[test]
    fn a_bad_first_choice_leads_to_the_next_format() {
        let (good, cut) = (captions(9000, 3590.0), captions(3000, 1200.0));
        let both = feed(&(tag(VTT, "text/vtt", "") + &tag(SRT, "application/x-subrip", "")));
        let net = Net::of(&[(FEED, Ok(&both)), (VTT, Ok(&cut)), (SRT, Ok(&good))]);
        assert_eq!(net.look(None).words.unwrap().runs_to, 3590.0);
        // The first one's reason, if neither will do.
        let net = Net::of(&[(FEED, Ok(&both)), (VTT, Ok(&cut)), (SRT, Ok(""))]);
        assert!(matches!(
            net.look(None).words.unwrap_err(),
            Why::Incomplete { .. }
        ));
        assert_eq!(*net.asked.borrow(), [FEED, VTT, SRT]);
        // Not one in another language.
        let other = feed(&(tag(VTT, "text/vtt", "en") + &tag(SRT, "application/srt", "de")));
        let net = Net::of(&[(FEED, Ok(&other)), (VTT, Ok(&cut)), (SRT, Ok(&good))]);
        assert!(net.look(None).words.is_err());
    }

    #[test]
    fn a_youtube_video_two_episodes_share_is_not_offered() {
        let video = |at: &str| {
            format!(
                r#"<podcast:alternateEnclosure type="video/youtube"><podcast:source uri="{at}"/></podcast:alternateEnclosure>"#
            )
        };
        let (one, two) = (
            "https://youtu.be/abc123XYZ_0",
            "https://youtu.be/def456UVW_1",
        );
        let found = |ours: &str, theirs: &str| {
            let theirs = format!("<item><title>13: A Storm</title>{theirs}</item></channel>");
            let whole = feed(ours).replace("</channel>", &theirs);
            let net = Net::of(&[(FEED, Ok(&whole))]);
            net.look(None).video
        };
        let ours = Some("abc123XYZ_0".to_string());
        assert_eq!(found(&video(one), ""), ours);
        assert_eq!(found(&video(one), &video(two)), ours);
        let long = "https://www.youtube.com/watch?v=abc123XYZ_0&amp;t=9";
        assert_eq!(found(&video(long), ""), ours);
        assert_eq!(found(&video(one), &video(long)), None);
        for other in [
            "https://www.youtube.com/@harbour",
            "https://www.youtube.com/playlist?list=PL123",
            "https://cdn.site.com/12.mp4",
            "https://vimeo.com/123456",
        ] {
            assert_eq!(found(&video(other), ""), None, "{other}");
        }
    }

    /// yt-dlp doesn't always know it, and the feed usually does.
    #[test]
    fn the_feeds_length_is_gone_by_when_there_is_no_other() {
        let listed = tag(VTT, "text/vtt", "");
        let cut = captions(3000, 1200.0);
        let stops = |feed: &str, length: Option<f64>| {
            let net = Net::of(&[(FEED, Ok(feed)), (VTT, Ok(&cut))]);
            let wanted = Wanted { length, ..wanted() };
            let get = |a: &str, m| net.get(a, m);
            let (answer, _) = look_with((&get, &|| false), FEED, &wanted, None, true);
            answer.words
        };
        let itunes = r#"<rss xmlns:itunes="http://www.itunes.com/dtds/podcast-1.0.dtd""#;
        let timed = feed(&(listed.clone() + "<itunes:duration>1:00:00</itunes:duration>"));
        let timed = timed.replace("<rss", itunes);
        let why = Why::Incomplete {
            at: 1200.0,
            of: 3600.0,
        };
        assert_eq!(stops(&timed, None).unwrap_err(), why);
        // Nobody knows.
        assert!(stops(&feed(&listed), None).is_ok());
    }

    /// A feed can list any number, at anyone's address.
    #[test]
    fn only_a_few_are_tried_and_none_once_it_is_over() {
        let many: Vec<String> = (0..40)
            .map(|i| format!("https://site.com/{i}.vtt"))
            .collect();
        let listed = feed(
            &many
                .iter()
                .map(|at| tag(at, "text/vtt", ""))
                .collect::<String>(),
        );
        let net = Net::of(&[(FEED, Ok(&listed))]);
        assert_eq!(net.look(None).words.unwrap_err(), Why::NotFetched);
        assert_eq!(net.asked.borrow().len(), 1 + TRIED);
        // Over once the feed has come, or once the first has.
        for so_far in [1, 2] {
            let net = Net::of(&[(FEED, Ok(&listed))]);
            let answer = net.look_until(&|| net.asked.borrow().len() > so_far, None);
            assert_eq!(answer.words.unwrap_err(), Why::NotFetched);
            assert_eq!(net.asked.borrow().len(), so_far + 1);
        }
        let net = Net::of(&[(FEED, Ok(&listed))]);
        let answer = net.look_until(&|| !net.asked.borrow().is_empty(), None);
        assert_eq!(answer.words.unwrap_err(), Why::FeedUnread);
    }

    #[test]
    fn mislabelled_captions_are_used_and_plain_text_is_not() {
        let at = "https://site.com/12";
        let listed = feed(&tag(at, "text/plain; charset=utf-8", ""));
        let good = captions(9000, 3590.0);
        let net = Net::of(&[(FEED, Ok(&listed)), (at, Ok(&good))]);
        assert!(net.look(None).words.is_ok());
        let net = Net::of(&[(FEED, Ok(&listed)), (at, Ok("Hello and welcome."))]);
        assert_eq!(net.look(None).words.unwrap_err(), Why::OtherFormat);
    }

    #[test]
    fn a_missing_transcript_file_is_couldnt_fetch() {
        let listed = feed(&tag(VTT, "text/vtt", ""));
        for trouble in [
            Trouble::Gone,
            Trouble::Failed,
            Trouble::Refused,
            Trouble::TooBig,
        ] {
            let net = Net::of(&[(FEED, Ok(&listed)), (VTT, Err(trouble))]);
            assert_eq!(net.look(None).words.unwrap_err(), Why::NotFetched);
        }
    }

    /// A language is shown and saved, so it has to look like one.
    #[test]
    fn only_a_language_is_taken_for_one() {
        for (said, taken) in [
            ("en", Some("en")),
            ("en-US", Some("en-US")),
            (" pt_BR ", Some("pt-BR")),
            ("EN-us", Some("en-us")),
            ("eng", Some("en")),
            ("eng-GB", Some("en-GB")),
            ("yue", Some("yue")),
            ("zh-Hant-TW", Some("zh-Hant-TW")),
            ("", None),
            ("English (United States)", None),
            ("en\u{1b}[2J", None),
        ] {
            assert_eq!(language(Some(said)).as_deref(), taken, "{said:?}");
        }
        assert_eq!(language(None), None);
    }
}
