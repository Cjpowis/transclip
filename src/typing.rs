//! Telling a paste from typing. Most terminals mark a paste, and it arrives
//! whole. On Windows, and in terminals that don't, it arrives as a run of key
//! presses, each right behind the last, with its line breaks as Enter.

use std::cell::Cell;
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

/// In a paste the next key press follows this soon. A key held down repeats
/// more slowly, so it isn't taken for one.
const SOON: Duration = Duration::from_millis(5);
/// Longer after Enter, which would act on half of a paste if it was taken for
/// one pressed. No person types the next key so fast.
const SOON_AFTER_ENTER: Duration = Duration::from_millis(20);
/// This many at once is a paste, not typing that arrived in a bunch.
const A_PASTE: usize = 8;
/// More than this at once is a paste, whether there's a link in it or not.
const LONGEST: usize = 500;

/// How soon the next key press follows this one in a paste.
fn soon(after: char) -> Duration {
    if after == '\n' {
        SOON_AFTER_ENTER
    } else {
        SOON
    }
}

/// Whether Control or Alt is held with it. Esc and a key straight after it,
/// as a slow link delivers them together, arrive as Alt and that key.
pub fn held(k: &KeyEvent) -> bool {
    k.modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
}

/// The next event. Every page reads its keys here: see `meant`.
#[expect(clippy::disallowed_methods, reason = "this is what's used instead")]
pub fn read() -> std::io::Result<Event> {
    event::read().map(meant)
}

/// Esc then Return, as a slow link delivers them together, is Alt and Return.
/// That was going back, and Return is yes to a good many things, so it's made a
/// key that does nothing. It's still a key: what waits for a second press of
/// one, with nothing in between, waits no more.
fn meant(event: Event) -> Event {
    match event {
        Event::Key(k) if k.code == KeyCode::Enter && k.modifiers.contains(KeyModifiers::ALT) => {
            Event::Key(KeyEvent {
                code: KeyCode::Null,
                ..k
            })
        }
        event => event,
    }
}

/// What a key press types, with Enter as a line break; None for other keys.
pub fn typed(k: &KeyEvent) -> Option<char> {
    if k.kind != KeyEventKind::Press {
        return None;
    }
    // Control or Alt with a letter is a command, but the two together are
    // AltGr on Windows, which types.
    let both = KeyModifiers::CONTROL | KeyModifiers::ALT;
    let held = k.modifiers & both;
    if !held.is_empty() && held != both {
        return None;
    }
    match k.code {
        KeyCode::Char(c) => Some(c),
        KeyCode::Enter => Some('\n'),
        KeyCode::Tab => Some('\t'),
        _ => None,
    }
}

/// Key presses that came together: what they type, whether they end in Enter,
/// and what came behind them that isn't part of it.
pub struct Run {
    pub words: String,
    pub enter: bool,
    pub next: Option<Event>,
}

impl Run {
    /// A paste may come as a run of key presses, so an Enter with more right
    /// behind it is a line break, and only one at the end is Enter.
    pub fn from(first: char, behind: &mut impl FnMut(Duration) -> Option<Event>) -> Run {
        let mut words = String::from(first);
        let mut next = None;
        while let Some(event) = behind(soon(words.chars().next_back().unwrap_or(first))) {
            let more = match &event {
                Event::Key(k) => typed(k),
                _ => None,
            };
            match more {
                Some(c) => words.push(c),
                None => {
                    next = Some(event);
                    break;
                }
            }
        }
        let enter = words.ends_with('\n');
        words.truncate(words.trim_end_matches('\n').len());
        Run { words, enter, next }
    }

    /// Whether it's a link being pasted, not typing that arrived in a bunch.
    pub fn is_a_link(&self) -> bool {
        self.words.chars().count() >= A_PASTE && has_a_link(&self.words)
    }
}

/// How soon after a key another shows that it's being held down, or was pressed
/// by mistake. The first repeat can come long after the press (over half a
/// second), but each after it is this close.
pub const HELD: Duration = Duration::from_millis(200);

/// When a key was last pressed, for one that does something that can't be put
/// right, or not easily.
#[derive(Default)]
pub struct Last(Option<Instant>);

impl Last {
    /// Two presses closer together than this can be one key held down: its first
    /// repeat takes over half a second to come.
    pub const ONE_PRESS: Duration = Duration::from_millis(700);

    /// It's pressed now. Whether the last time was less than `gap` ago.
    pub fn within(&mut self, gap: Duration) -> bool {
        let last = self.0.replace(Instant::now());
        last.is_some_and(|at| at.elapsed() < gap)
    }

    /// As if it had been pressed that much sooner.
    #[cfg(test)]
    pub fn sooner(&mut self, by: Duration) {
        self.0 = self.0.map(|at| at.checked_sub(by).unwrap());
    }
}

thread_local! {
    static LAST_KEY: Cell<Option<(KeyCode, Instant)>> = const { Cell::new(None) };
}

/// What's said when a key that deletes is held down.
pub const LET_GO: &str = "Let go, then again for the next.";

/// Whether this is the key before it, still held down. Asked of each key on the
/// pages where one deletes, as what's chosen by then is something else. It's the
/// same for all of them, as deleting can lead from one to another.
pub fn repeats(k: &KeyEvent) -> bool {
    let last = LAST_KEY.replace(Some((k.code, Instant::now())));
    last.is_some_and(|(code, at)| code == k.code && at.elapsed() < Last::ONE_PRESS)
}

/// As if the last key had been pressed that much sooner.
#[cfg(test)]
pub fn pressed_sooner(by: Duration) {
    LAST_KEY.set(
        LAST_KEY
            .get()
            .map(|(code, at)| (code, at.checked_sub(by).unwrap())),
    );
}

/// The key press or paste that follows within `time`, if one does. The mouse
/// moving, and keys being let go, don't count.
pub fn right_behind(time: Duration) -> Option<Event> {
    let until = Instant::now() + time;
    loop {
        let left = until.saturating_duration_since(Instant::now());
        if !event::poll(left).ok()? {
            return None;
        }
        match read().ok()? {
            Event::Key(k) if k.kind != KeyEventKind::Press => {}
            event @ (Event::Key(_) | Event::Paste(_)) => return Some(event),
            _ => {}
        }
    }
}

/// The same, saying whether each came on its own, as a key that's pressed
/// does. Text that's pasted can come as so many keys (see the top), and some
/// things aren't to be done by what happens to be in it.
pub fn arrived_alone(
    first: Event,
    behind: &mut impl FnMut(Duration) -> Option<Event>,
) -> impl Iterator<Item = (Event, bool)> {
    let events = arrived(first, behind);
    let keys = events
        .iter()
        .filter(|e| matches!(e, Event::Key(k) if typed(k).is_some()))
        .count();
    events.into_iter().map(move |e| (e, keys <= 1))
}

/// On a screen where keys do things: an event, with any key presses right
/// behind it. A link among them is a paste, meant for the box on the home
/// screen, so it's left out: its letters would save, copy and quit. So is one
/// too long to be anything else.
pub fn arrived(first: Event, behind: &mut impl FnMut(Duration) -> Option<Event>) -> Vec<Event> {
    let mut events = vec![first];
    let mut words = String::new();
    while let Some(Event::Key(k)) = events.last()
        && let Some(c) = typed(k)
    {
        words.push(c);
        if events.len() == LONGEST {
            // The rest of it is only looked at to find where it ends.
            let ends = std::iter::from_fn(|| behind(SOON_AFTER_ENTER))
                .find(|e| !matches!(e, Event::Key(k) if typed(k).is_some()));
            return ends.into_iter().collect();
        }
        match behind(soon(c)) {
            Some(event) => events.push(event),
            None => break,
        }
    }
    let keys = words.chars().count();
    if keys >= A_PASTE && has_a_link(&words) {
        events.drain(..keys);
    }
    events
}

fn has_a_link(words: &str) -> bool {
    words.contains("://") || crate::links::has_a_link(words)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(s: &str) -> std::collections::VecDeque<Event> {
        s.chars()
            .map(|c| match c {
                '\n' => KeyCode::Enter,
                c => KeyCode::Char(c),
            })
            .map(|code| Event::Key(KeyEvent::new(code, KeyModifiers::NONE)))
            .collect()
    }

    fn all_arrive(s: &str, then: Option<KeyCode>) -> Vec<Event> {
        let mut events = keys(s);
        events.extend(then.map(|code| Event::Key(KeyEvent::new(code, KeyModifiers::NONE))));
        let first = events.pop_front().unwrap();
        arrived(first, &mut |_| events.pop_front())
    }

    /// The first repeat of a key takes about half a second to come, and then
    /// they're quick.
    #[test]
    fn a_key_held_down_is_told_from_one_pressed_again() {
        let key = |code: KeyCode| repeats(&code.into());
        assert!(!key(KeyCode::Delete));
        for later in [500, 90, 30] {
            pressed_sooner(Duration::from_millis(later));
            assert!(key(KeyCode::Delete), "{later}");
        }
        pressed_sooner(Last::ONE_PRESS);
        assert!(!key(KeyCode::Delete));
        // With another in between, or if it's another, it was let go.
        assert!(!key(KeyCode::Down) && !key(KeyCode::Delete));
        assert!(!key(KeyCode::Backspace));
    }

    /// Only Return: Alt and Backspace is a way to take out what's typed.
    #[test]
    fn a_return_that_came_with_esc_is_no_key() {
        let key = |code, held| Event::Key(KeyEvent::new(code, held));
        let (alt, none) = (KeyModifiers::ALT, KeyModifiers::NONE);
        assert_eq!(meant(key(KeyCode::Enter, alt)), key(KeyCode::Null, alt));
        for same in [
            key(KeyCode::Enter, none),
            key(KeyCode::Enter, KeyModifiers::SHIFT),
            key(KeyCode::Backspace, alt),
            key(KeyCode::Char('b'), alt),
            Event::Paste("\r".into()),
        ] {
            assert_eq!(meant(same.clone()), same);
        }
    }

    #[test]
    fn a_link_pasted_as_keys_does_nothing() {
        for link in [
            "https://www.youtube.com/watch?v=quickvideo_",
            "youtu.be/abc123XYZ_0",
            "Look at this\nhttps://youtu.be/abc123XYZ_0\n",
        ] {
            assert_eq!(all_arrive(link, None), []);
            // But a key after it counts.
            assert_eq!(all_arrive(link, Some(KeyCode::Esc)).len(), 1);
            // However much comes with it.
            let long = format!("{link}&{}", "qs ".repeat(LONGEST));
            assert_eq!(all_arrive(&long, None), []);
            assert_eq!(all_arrive(&long, Some(KeyCode::Esc)).len(), 1);
        }
    }

    #[test]
    fn keys_pressed_in_a_bunch_all_count() {
        for bunch in ["q", "cs", "jjjjjfffkkkbb"] {
            assert_eq!(all_arrive(bunch, None).len(), bunch.len());
            assert_eq!(
                all_arrive(bunch, Some(KeyCode::Down)).len(),
                bunch.len() + 1
            );
        }
    }

    /// As long after Enter as a paste can take, so that it isn't acted on.
    #[test]
    fn enter_is_waited_behind_for_longer() {
        let mut waits = Vec::new();
        let mut events = keys("a\nb\n");
        let first = events.pop_front().unwrap();
        let got = arrived(first, &mut |time| {
            waits.push(time);
            events.pop_front()
        });
        assert_eq!(got.len(), 4);
        assert_eq!(waits, [SOON, SOON_AFTER_ENTER, SOON, SOON_AFTER_ENTER]);
    }

    #[test]
    fn only_a_key_on_its_own_is_said_to_be() {
        let alone = |s: &str, then: Option<KeyCode>| -> Vec<bool> {
            let mut events = keys(s);
            events.extend(then.map(|code| Event::Key(KeyEvent::new(code, KeyModifiers::NONE))));
            let first = events.pop_front().unwrap();
            arrived_alone(first, &mut |_| events.pop_front())
                .map(|(_, alone)| alone)
                .collect()
        };
        assert_eq!(alone("d", None), [true]);
        assert_eq!(alone("\n", None), [true]);
        assert_eq!(alone("d\n", None), [false, false]);
        // A key that types nothing isn't part of a paste.
        assert_eq!(alone("2", Some(KeyCode::Esc)), [true, true]);
    }

    /// Too many to be anything else, whether there's a link in it or not.
    #[test]
    fn a_very_long_paste_does_nothing_wherever_its_link_is() {
        let words = "qs ".repeat(LONGEST);
        for long in [
            words.clone(),
            format!("{words}https://youtu.be/abc123XYZ_0"),
            format!("{words}https://youtu.be/abc123XYZ_0 {words}"),
        ] {
            assert_eq!(all_arrive(&long, None), []);
            // But a key after it counts.
            assert_eq!(all_arrive(&long, Some(KeyCode::Esc)).len(), 1);
        }
    }

    #[test]
    fn other_events_are_passed_straight_on() {
        let esc = Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        let got = arrived(esc.clone(), &mut |_| panic!("looked behind Esc"));
        assert_eq!(got, [esc]);
    }
}
