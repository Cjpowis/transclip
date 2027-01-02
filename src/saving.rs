//! What Options says of files: which to keep, how big and how good they can be,
//! and where they go.

use std::path::PathBuf;

/// Whether to keep something.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    Always,
    Ask,
    Never,
}

impl How {
    const ALL: [How; 3] = [How::Always, How::Ask, How::Never];

    pub fn name(self) -> &'static str {
        match self {
            How::Always => "Always",
            How::Ask => "Ask",
            How::Never => "Never",
        }
    }

    fn read(word: &str) -> Option<How> {
        How::ALL
            .into_iter()
            .find(|h| h.name().eq_ignore_ascii_case(word))
    }
}

/// How big something can be before it's asked about, as it was typed: a number
/// and MB or GB.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Size {
    /// In thousandths, so that 1.5 is itself.
    thousandths: u64,
    giga: bool,
}

impl Size {
    /// "750mb", "1.5 GB", or just a number, which is MB.
    pub fn read(typed: &str) -> Option<Size> {
        let typed = typed.trim().to_ascii_lowercase();
        let end = typed
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .unwrap_or(typed.len());
        let (number, unit) = typed.split_at(end);
        let giga = match unit.trim() {
            "" | "mb" | "m" => false,
            "gb" | "g" => true,
            _ => return None,
        };
        let number: f64 = number.parse().ok()?;
        let thousandths = (number * 1000.0).round();
        // As big as a disk could be.
        let most = if giga { 1e8 } else { 1e11 };
        (1.0..=most).contains(&thousandths).then_some(Size {
            thousandths: thousandths as u64,
            giga,
        })
    }

    pub fn shown(&self) -> String {
        let number = self.thousandths as f64 / 1000.0;
        format!("{number} {}", if self.giga { "GB" } else { "MB" })
    }

    pub fn bytes(&self) -> u64 {
        self.thousandths * if self.giga { 1_000_000 } else { 1000 }
    }
}

/// Which files go beside a person's own when it's been transcribed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Papers {
    /// The transcript, as text.
    pub text: bool,
    /// The same, with its times, for a player or an editor.
    pub subtitles: bool,
    /// All that ElevenLabs answered with.
    pub original: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Saving {
    /// Whether to keep a link's video as well as its words.
    pub video: How,
    /// None: never asked about for being big.
    pub above: Option<Size>,
    /// The most lines a video has: None for the best there is.
    pub lines: Option<u32>,
    /// None: Transclip, in the home folder.
    pub folder: Option<PathBuf>,
    pub papers: Papers,
}

impl Default for Saving {
    fn default() -> Saving {
        Saving {
            // It's big, and often someone else's, so it's only kept once
            // that's asked for.
            video: How::Never,
            above: Size::read("500 MB"),
            lines: Some(1080),
            folder: None,
            papers: Papers {
                text: true,
                subtitles: true,
                original: true,
            },
        }
    }
}

pub const LINES: [Option<u32>; 4] = [Some(720), Some(1080), Some(2160), None];

impl Saving {
    /// Where files are kept.
    pub fn folder(&self) -> Option<PathBuf> {
        self.folder
            .clone()
            .or_else(|| Some(dirs::home_dir()?.join("Transclip")))
    }

    /// For the options file: one line each.
    pub fn lines_to_keep(&self) -> Vec<String> {
        let onoff = |b: bool| if b { "on" } else { "off" };
        let folder = self.folder.as_ref().and_then(|f| f.to_str());
        vec![
            format!("save_link_videos = {}", self.video.name().to_lowercase()),
            format!(
                "save_ask_above = {}",
                self.above.as_ref().map_or("never".into(), Size::shown)
            ),
            format!(
                "save_video = {}",
                self.lines.map_or("best".into(), |n| n.to_string())
            ),
            format!("save_folder = {}", folder.unwrap_or("~/Transclip")),
            format!("save_text = {}", onoff(self.papers.text)),
            format!("save_subtitles = {}", onoff(self.papers.subtitles)),
            format!("save_original = {}", onoff(self.papers.original)),
        ]
    }

    /// Take in one of those lines. Whether it was one.
    pub fn read(&mut self, key: &str, value: &str) -> bool {
        let Some(name) = key.strip_prefix("save_") else {
            return false;
        };
        let on = value != "off";
        match name {
            "link_videos" => self.video = How::read(value).unwrap_or(self.video),
            "ask_above" if value == "never" => self.above = None,
            "ask_above" => self.above = Size::read(value).or(self.above.take()),
            "video" => {
                self.lines = match value {
                    "best" => None,
                    n => n.parse().ok().filter(|n| *n >= 144).or(self.lines),
                }
            }
            "folder" => {
                // Where it is to start with isn't a choice.
                let start = Saving::default().folder();
                self.folder = folder_typed(value).filter(|f| Some(f) != start.as_ref());
            }
            "text" => self.papers.text = on,
            "subtitles" => self.papers.subtitles = on,
            "original" => self.papers.original = on,
            // From when it was said of each site.
            "youtube" | "facebook" | "podcasts" | "own" | "later" => {}
            _ => return false,
        }
        true
    }
}

/// "212 MB", "1.8 GB".
pub fn size(bytes: u64) -> String {
    match bytes {
        ..1_000_000 => format!("{} KB", bytes.div_ceil(1000)),
        // Rounded, a little less than a thousand of them is a gigabyte.
        1_000_000..999_500_000 => format!("{} MB", (bytes as f64 / 1e6).round()),
        _ => format!("{:.1} GB", bytes as f64 / 1e9),
    }
}

/// A folder that's been typed, in full.
pub fn folder_typed(typed: &str) -> Option<PathBuf> {
    let typed = typed.trim().trim_matches(['"', '\'']);
    let folder = match typed.strip_prefix('~') {
        Some(rest) => dirs::home_dir()?.join(rest.trim_start_matches('/')),
        None => PathBuf::from(typed),
    };
    // It's kept on a line of its own.
    let plain = folder
        .to_str()
        .is_some_and(|f| !f.contains(char::is_control));
    (plain && folder.is_absolute()).then_some(folder)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_size_is_read_however_it_is_typed_and_shown_in_capitals() {
        for (typed, shown, bytes) in [
            ("750mb", "750 MB", 750_000_000),
            ("750 Mb", "750 MB", 750_000_000),
            ("1.5gb", "1.5 GB", 1_500_000_000),
            ("2 GB", "2 GB", 2_000_000_000),
            ("1500mb", "1500 MB", 1_500_000_000),
            ("300", "300 MB", 300_000_000),
            (" 4g ", "4 GB", 4_000_000_000),
        ] {
            let size = Size::read(typed).unwrap();
            assert_eq!((size.shown().as_str(), size.bytes()), (shown, bytes));
            // As it's shown is how it's kept.
            assert_eq!(Size::read(shown), Some(size));
        }
        for no in [
            "",
            "mb",
            "0",
            "0mb",
            "-5mb",
            "5tb",
            "1.2.3gb",
            "5 gb please",
            "1e5",
            "9999999gb",
        ] {
            assert_eq!(Size::read(no), None, "{no}");
        }
    }

    #[test]
    fn how_big_something_is_reads_well() {
        for (bytes, says) in [
            (0, "0 KB"),
            (1, "1 KB"),
            (999_999, "1000 KB"),
            (12_400_000, "12 MB"),
            (999_499_999, "999 MB"),
            (999_999_999, "1.0 GB"),
            (1_840_000_000, "1.8 GB"),
        ] {
            assert_eq!(size(bytes), says);
        }
    }

    #[test]
    fn it_is_all_kept_and_read_back() {
        let saving = Saving {
            video: How::Ask,
            above: None,
            lines: None,
            folder: Some(std::env::temp_dir()),
            papers: Papers {
                text: false,
                subtitles: true,
                original: false,
            },
        };
        for saving in [saving, Saving::default()] {
            let mut read = Saving::default();
            for line in saving.lines_to_keep() {
                let (key, value) = line.split_once(" = ").unwrap();
                assert!(read.read(key, value), "{line}");
            }
            assert_eq!(read, saving);
        }
    }

    #[test]
    fn odd_lines_change_nothing() {
        let mut saving = Saving::default();
        for (key, value) in [
            // From when it was said of each site.
            ("save_youtube", "always always"),
            ("save_own", "always"),
            ("save_link_videos", "perhaps"),
            ("save_ask_above", "lots"),
            ("save_video", "2"),
            ("save_folder", "not/whole"),
        ] {
            assert!(saving.read(key, value));
        }
        assert_eq!(saving, Saving::default());
        // An older setting with a name like these.
        assert!(!saving.read("save_to", "downloads"));
    }

    #[test]
    fn a_folder_is_typed_whole() {
        let home = dirs::home_dir().unwrap();
        for (typed, folder) in [
            ("~/Movies/Transclip", Some(home.join("Movies/Transclip"))),
            (" '/Volumes/Big one' ", Some("/Volumes/Big one".into())),
            ("Movies", None),
            ("", None),
        ] {
            assert_eq!(folder_typed(typed), folder, "{typed}");
        }
    }

    #[test]
    fn a_folder_at_home_can_be_written_as_it_is_typed() {
        let mut saving = Saving::default();
        assert!(saving.read("save_folder", "~/Movies/Clips"));
        let home = dirs::home_dir().unwrap();
        assert_eq!(saving.folder, Some(home.join("Movies/Clips")));
        saving.read("save_folder", "Movies");
        assert_eq!(saving.folder, None);
    }
}
