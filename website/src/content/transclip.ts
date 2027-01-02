/**
 * Every fact and sentence on the site lives here, taken from Transclip's
 * README and source (transclip 0.8.0). Nothing on the page should claim
 * more than this file does.
 */

const REPO = "https://github.com/Cjpowis/transclip"

export const LINKS = {
  repo: REPO,
  discussions: `${REPO}/discussions`,
  issues: `${REPO}/issues`,
  changelog: `${REPO}/blob/main/CHANGELOG.md`,
  licence: `${REPO}/blob/main/LICENSE`,
  author: "https://github.com/Cjpowis",
  homebrew: "https://brew.sh",
  ytdlp: "https://github.com/yt-dlp/yt-dlp",
  ffmpeg: "https://ffmpeg.org",
  parakeetRs: "https://github.com/altunenes/parakeet-rs",
  onnxRuntime: "https://onnxruntime.ai",
  /** The installer's own source, for anyone who wants to read it first. */
  installer: `${REPO}/blob/main/website/public/install.sh`,
  model: "https://huggingface.co/nvidia/parakeet-unified-en-0.6b",
  modelLicence:
    "https://www.nvidia.com/en-us/agreements/enterprise-software/nvidia-open-model-license/",
} as const

export const INSTALL_COMMAND = "brew install cjpowis/tap/transclip"
/**
 * The one-line installer (website/public/install.sh, published with the site).
 * It checks the Mac, sets up Homebrew if it's missing, then runs
 * INSTALL_COMMAND. NOT YET LIVE: it must be tested on a Mac without Homebrew
 * and published before this page is.
 */
export const INSTALLER_COMMAND =
  "curl -fsSL https://cjpowis.github.io/transclip/install.sh | bash"
export const HOMEBREW_COMMAND =
  '/bin/bash -c "$(curl -fsSL https://raw.githubusercontent.com/Homebrew/install/HEAD/install.sh)"'

export type SourceId = "captions" | "auto" | "mac"

/** The three places the words can come from, in the order Transclip tries them. */
export const SOURCES: {
  id: SourceId
  name: string
  short: string
  blurb: string
}[] = [
  {
    id: "captions",
    name: "The video's own captions",
    short: "Captions",
    blurb:
      "Instant, and only as good as whoever, or whatever, made them. For a podcast, the transcript its publisher put out.",
  },
  {
    id: "auto",
    name: "The site's automatic transcript",
    short: "Auto transcript",
    blurb:
      "YouTube's, if it has punctuation, or Facebook's. In the video's own language, and also instant.",
  },
  {
    id: "mac",
    name: "Transcribed on your Mac",
    short: "On your Mac",
    blurb:
      "NVIDIA's speech model transcribes the audio on your own computer (English only).",
  },
]

export const OPTIONS: { flag: string; does: string }[] = [
  {
    flag: "-t, --transcribe",
    does: "Skip the site's text and always transcribe on your Mac",
  },
  {
    flag: "-p, --print",
    does: "Print the transcript instead of showing it on screen",
  },
  {
    flag: "--lang CODE",
    does: "Caption language to look for first, like fr (default: your Mac's language)",
  },
  { flag: "--no-copy", does: "Don't copy to the clipboard" },
  {
    flag: "--text-only",
    does: "Leave the title and link off the copied text",
  },
  {
    flag: "--timestamps",
    does: "Put the time each paragraph starts, like [12:40], in front of it",
  },
  {
    flag: "--save [FOLDER]",
    does: "Also save it as a text file, in Downloads or the folder given (made if it's missing)",
  },
  {
    flag: "--delete-model",
    does: "Delete a speech model Transclip downloaded (about 650 MB). The one Homebrew installed goes when you uninstall",
  },
  {
    flag: "--report",
    does: "Copy a short report to paste into a GitHub issue",
  },
]

/** Which Macs it runs on. Shown where people install, so it comes before they try. */
export const REQUIREMENTS =
  "Needs an Apple Silicon Mac (M1 or later) with macOS 13.4 (Ventura) or newer."

/** In order: what it can't do, how it behaves, looking after it, creators. */
export const GOOD_TO_KNOW: string[] = [
  "Early preview, version 0.8. It doesn't run on Intel Macs, or on Windows or Linux yet. On a macOS older than 13.4 (Ventura), Homebrew won't install it, and macOS won't start it.",
  "It takes YouTube and Facebook videos and Apple Podcasts episodes. Live streams, playlists, channels and whole shows aren't supported: give it a single video or episode.",
  "Your own videos and recordings work too, from My files: get a transcript of each, or join several into one. Your files are never moved or changed.",
  "Nothing needs an account or a key. You can add ElevenLabs, a paid service, with a key of your own. It's online, so it says the price and asks each time before anything is sent.",
  "For a video YouTube says is in another language, Transclip uses YouTube's own transcript. The speech model on your Mac only understands English, so a podcast in another language needs a transcript from its publisher. YouTube often doesn't say, Facebook never does, nor do some podcasts. Transclip then warns you that anything not in English comes out as nonsense.",
  "Options shows which of your podcasts publish transcripts, once you turn on Remember podcasts. It's off until you do, as it's a record of what you listen to.",
  "Say yes to History and you can open a transcript again straight away, search the titles and words, and delete any of them. Your newest are on the home screen, and you can pin the ones you want to keep at the top.",
  "Once you stop one partway (Esc, `q` or `Ctrl-C`), nothing more is copied, printed or saved from it. Your clipboard is left as it was.",
  "Already have Transclip? `brew upgrade transclip` gets the newest version. Your History carries over, but once 0.8 has opened it, 0.7.4 and older can't. Coming from 0.2, also run `transclip --delete-model` to free the 650 MB it downloaded.",
  "`brew uninstall transclip` removes Transclip and the speech model Homebrew installed. Your History stays; the README says how to delete it too.",
  "Please respect creators' rights when you use transcripts.",
]
