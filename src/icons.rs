//! What goes beside the home screen's heading to say which sites Transclip
//! gets the words from, and the choice of it, kept on this computer.

use std::path::{Path, PathBuf};

#[cfg(test)]
use anyhow::Result;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;

use crate::look::Strand;
use crate::platform::{Platform, Site};
use crate::transcribe;

/// YouTube's red, Facebook's blue and Apple Podcasts' purple.
const YOUTUBE: Color = Color::Rgb(255, 0, 51);
const FACEBOOK: Color = Color::Rgb(8, 102, 255);
const PODCASTS: Color = Color::Rgb(155, 77, 224);
const WHITE: Color = Color::Rgb(255, 255, 255);
/// The sites' logos in a Nerd Font (nf-md-youtube, nf-md-facebook and, as it
/// has none for Apple Podcasts, nf-md-podcast).
const YOUTUBE_LOGO: &str = "\u{f05c3}";
const FACEBOOK_LOGO: &str = "\u{f020c}";
const PODCASTS_LOGO: &str = "\u{f0994}";
/// A play button. Windows 10's console font has ► but not ▶.
pub const PLAY: &str = if cfg!(windows) { "►" } else { "▶" };
/// For Apple Podcasts, which is sound alone.
const NOTE: &str = "♪";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Icons {
    Off,
    /// The logos side by side.
    Small,
    /// The logos with room between.
    Spaced,
    /// A play button on red, an f on blue and a ♪ on purple, in any font.
    #[default]
    Badges,
}

impl Icons {
    /// As the Options screen lists them, smallest first.
    pub const ALL: [Icons; 4] = [Icons::Off, Icons::Small, Icons::Spaced, Icons::Badges];

    /// How it's written down.
    pub fn word(self) -> &'static str {
        match self {
            Icons::Off => "off",
            Icons::Small => "small",
            Icons::Spaced => "spaced",
            Icons::Badges => "badges",
        }
    }

    pub fn from_word(word: &str) -> Option<Icons> {
        Icons::ALL.into_iter().find(|i| i.word() == word)
    }

    /// What's drawn, ending at the right edge.
    pub fn spans(self) -> Vec<Span<'static>> {
        let youtube = Style::new().fg(YOUTUBE);
        let facebook = Style::new().fg(FACEBOOK);
        let podcasts = Style::new().fg(PODCASTS);
        let badge = |bg| Style::new().fg(WHITE).bg(bg).add_modifier(Modifier::BOLD);
        match self {
            Icons::Off => Vec::new(),
            Icons::Small => vec![
                Span::styled(YOUTUBE_LOGO, youtube),
                Span::raw(" "),
                Span::styled(FACEBOOK_LOGO, facebook),
                Span::raw(" "),
                Span::styled(PODCASTS_LOGO, podcasts),
            ],
            Icons::Spaced => vec![
                Span::styled(YOUTUBE_LOGO, youtube),
                Span::raw("  "),
                Span::styled(FACEBOOK_LOGO, facebook),
                Span::raw("  "),
                Span::styled(PODCASTS_LOGO, podcasts),
            ],
            Icons::Badges => vec![
                Span::styled(format!(" {PLAY} "), badge(YOUTUBE)),
                Span::raw(" "),
                Span::styled(" f ", badge(FACEBOOK)),
                Span::raw(" "),
                Span::styled(format!(" {NOTE} "), badge(PODCASTS)),
            ],
        }
    }

    /// In front of what goes in the box.
    pub fn link_mark(self) -> Option<&'static str> {
        match self {
            Icons::Off => None,
            Icons::Small | Icons::Spaced => Some("\u{eb15}"),
            Icons::Badges => (!cfg!(windows)).then_some("🔗"),
        }
    }

    /// Whether they're from a font that has icons.
    pub fn logos(self) -> bool {
        matches!(self, Icons::Small | Icons::Spaced)
    }

    /// A video and sound, for a person's own files, as the sites are drawn.
    pub fn own(self) -> Vec<Span<'static>> {
        let gap = if self == Icons::Small { " " } else { "  " };
        match self {
            Icons::Off => Vec::new(),
            _ => vec![
                Strand::Video.mark_in(self.logos()),
                Span::raw(gap),
                Strand::Audio.mark_in(self.logos()),
            ],
        }
    }

    /// Where a video is from, in one column at the start of its row: the
    /// site's logo, or a ▶, an f or a ♪ for badges. None for another site, or
    /// with none chosen.
    pub fn site_mark(self, site: &Site) -> Option<Span<'static>> {
        let (logo, letter, colour) = match site {
            Site::Known(Platform::YouTube) => (YOUTUBE_LOGO, PLAY, YOUTUBE),
            Site::Known(Platform::Facebook) => (FACEBOOK_LOGO, "f", FACEBOOK),
            Site::Known(Platform::ApplePodcasts) => (PODCASTS_LOGO, NOTE, PODCASTS),
            Site::Own => ("▷", "▷", crate::look::LINK),
            _ => return None,
        };
        let style = Style::new().fg(colour);
        match self {
            Icons::Off => None,
            Icons::Small | Icons::Spaced => Some(Span::styled(logo, style)),
            Icons::Badges => Some(Span::styled(letter, style.add_modifier(Modifier::BOLD))),
        }
    }

    /// The same for one that may be a person's own, which has the mark of what
    /// it is.
    pub fn mark_of(self, site: &Site, own: Option<Strand>) -> Option<Span<'static>> {
        match own {
            Some(own) if self != Icons::Off => Some(own.mark_in(self.logos())),
            _ => self.site_mark(site),
        }
    }

    /// A pin, on the line over pinned videos: the font's own where the
    /// logos are from it, otherwise the emoji. None with no icons chosen,
    /// nor on Windows.
    pub fn pin_mark(self) -> Option<Span<'static>> {
        match self {
            Icons::Off => None,
            Icons::Small | Icons::Spaced => Some(Span::raw("\u{f0403}")),
            Icons::Badges => (!cfg!(windows)).then(|| Span::raw("📌")),
        }
    }
}

/// The mark for `site`, as chosen in Options, or a gap.
pub fn mark(site: &Site) -> Span<'static> {
    kept().site_mark(site).unwrap_or_else(|| Span::raw(" "))
}

/// Where the choices in Options are kept.
pub fn path() -> Option<PathBuf> {
    Some(transcribe::app_dir().ok()?.join("options"))
}

/// The choice kept on this computer, or the default.
pub fn kept() -> Icons {
    path().map_or_else(Icons::default, |p| read(&p))
}

/// The choice kept in `path`, or the default if there's none to read.
pub fn read(path: &Path) -> Icons {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|kept| {
            kept.lines().find_map(|line| {
                let (key, value) = line.split_once('=')?;
                (key.trim() == "icons").then(|| Icons::from_word(value.trim()))?
            })
        })
        .unwrap_or_default()
}

/// Keep `icons` in `path`, keeping any other lines there. Written whole
/// beside it and then moved into place, so it's never half written.
#[cfg(test)]
pub fn write(path: &Path, icons: Icons) -> Result<()> {
    let mut lines: Vec<String> = std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter(|l| {
            l.split_once('=')
                .is_none_or(|(key, _)| key.trim() != "icons")
        })
        .map(str::to_string)
        .collect();
    lines.push(format!("icons = {}", icons.word()));
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let mut new = tempfile::NamedTempFile::new_in(dir)?;
    std::io::Write::write_all(&mut new, (lines.join("\n") + "\n").as_bytes())?;
    new.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn badges_until_something_else_is_chosen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("options");
        assert_eq!(read(&path), Icons::Badges);
        write(&path, Icons::Spaced).unwrap();
        assert_eq!(read(&path), Icons::Spaced);
        write(&path, Icons::Off).unwrap();
        assert_eq!(read(&path), Icons::Off);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "icons = off\n");
    }

    #[test]
    fn what_it_cant_read_is_the_default_and_other_lines_stay() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("options");
        std::fs::write(&path, "colour = green\nicons = huge\n").unwrap();
        assert_eq!(read(&path), Icons::Badges);
        write(&path, Icons::Small).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "colour = green\nicons = small\n"
        );
    }

    #[test]
    fn a_folder_that_isnt_there_yet_is_made() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("transclip/options");
        write(&path, Icons::Spaced).unwrap();
        assert_eq!(read(&path), Icons::Spaced);
    }

    #[test]
    fn each_takes_the_columns_it_says() {
        let wide = |spans: Vec<Span>| spans.iter().map(Span::width).sum::<usize>();
        let widths = |own: bool| Icons::ALL.map(|i| wide(if own { i.own() } else { i.spans() }));
        assert_eq!(widths(false), [0, 5, 7, 11]);
        assert_eq!(widths(true), [0, 3, 4, 4]);
    }
}
