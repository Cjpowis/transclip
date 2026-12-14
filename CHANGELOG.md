# Changelog

## 0.4.0 (unreleased)

Not released yet: each site below is still to be tried with real public
videos, and the README will name only those that work.

- **Links to videos on other sites.** Paste a link from Facebook, Instagram,
  TikTok, X or Reddit, or another site yt-dlp can read, and Transclip gets
  its words the same way as a YouTube video's: the video's own captions,
  then the site's automatic transcript, then listening on your Mac. Short
  links, shared links, Reels and Shorts are links to the video. Links to
  those five sites can be pasted without `https://`; any other needs it.
  Playlists and live streams are still refused, on every site.
- **Not Vimeo, Dailymotion or Twitch.** Their links are refused with a plain
  answer before yt-dlp is asked, and so is a video on one of them that
  another link leads to.
- **Captions as other sites have them.** WebVTT and SRT captions are read
  as well as YouTube's own format.
- **The site is named** under the video's title while it's worked on and
  once it's done, in the automatic transcript's name ("TikTok's automatic
  transcript"), and beside the title in Recent and History for videos not
  on YouTube.
- **History knows a video on another site by yt-dlp's own name for it**, so
  a short link and a shared link to the same video are the same video, and
  two sites' videos can't be taken for each other. Pasting one you already
  have asks what to do once it's been looked up; a YouTube link still asks
  straight away. Your History is kept as it is: nothing in it is changed,
  and Transclip 0.3 can still open it. A video from another site that 0.3
  kept (with `transclip <link>`) stays together with new copies of it.
- **Plain answers from other sites**: a video that's private, removed,
  only for signed-in people (Transclip doesn't sign in, or use your
  browser's), not in your country, or needs a password, and a link with no
  video at it. yt-dlp's advice to give it your browser's cookies is left out
  of what Transclip says.
- **`transclip --report` leaves out other sites' video ids, account names
  and links**, as it does YouTube's.
- **Only links are handed to yt-dlp.** `transclip ytsearch:…`, a file's path
  and other things that aren't a link get the plain answer that there's no
  video link, rather than being read by yt-dlp.
- The pause on captions after YouTube says they were asked for too often is
  still YouTube's only: another site saying so doesn't stop YouTube's
  captions being asked for.

## 0.3.0 (30 November 2026)

Needs a Mac with Apple Silicon (M1 or later) and **macOS 13.4 or newer**.
0.2.0 didn't say; it was built for macOS 11, but the speech engine inside it
needed 13.4.

- **A home screen.** Type `transclip` on its own and paste a link into the
  box. When a video is done, Esc goes back to the box for the next one.
  While one is being worked on, Esc stops it and goes back, and nothing is
  kept from it. `transclip <link>` still goes straight to the video.
- **History**, if you want it. The first time the home screen opens, it asks
  whether to keep your transcripts on this Mac; no transcripts are kept until
  you say yes, and neither answer is chosen for you. Kept transcripts can be
  opened again straight away, searched (titles and words) and deleted. The newest
  five are on the home screen. Pasting a video you already have asks whether
  to open the saved one or make it again. They're kept in
  `~/Library/Application Support/transclip/transclip.db`, which only your user
  can read.
- **NVIDIA's speech model is installed with Transclip** by Homebrew, so it's
  there for the first video without captions. If 0.2.0 downloaded it into
  your home folder, `transclip --delete-model` frees those 650 MB.
- **Stopping stops everything.** Once you press Ctrl-C (or the SSH connection
  drops), nothing more is copied, printed, saved or kept, and no new download
  starts. Your clipboard is left as it was.
- **When a download of captions or the automatic transcript fails**, it's
  tried once more a few seconds later, then Transclip goes on to the next
  place the words can come from, and says so. It doesn't try again after
  YouTube says it's been asked too often.
- **A warning when YouTube doesn't say what language a video is in** and
  Transclip listens to it. The speech model only understands English, and a
  video in another language comes out as nonsense. The warning is on the
  transcript screen, and again when the transcript is opened from History;
  with `--print`, or into a file or another program, it comes first, on
  standard error. Parts in another language, such as an interview in an
  English video, still come out wrong, with no warning.
- **Every word the speech model writes is kept**: a word said twice running,
  and numbers and addresses like 3.5 and example.com, came out short before.
  A word or phrase it gets stuck on and writes three or more times in the same
  instant is written once. Its `<unk>` mark for a sound it has no letters for
  is left out.
- A line of captions said twice running is kept twice. A chapter heading comes
  at the nearest sentence end to the chapter's mark, not in the middle of a
  sentence.
- Captions that come with the video are called its **own** captions, as
  there's no telling whether a person wrote them.
- **Copying inside tmux** works without changing any setting. Long copies need
  tmux 3.3 or newer.
- Over SSH, a dropped connection no longer crashes a run; it tidies up as if
  you'd pressed Ctrl-C.
- When YouTube itself is the reason a video can't be done (private, removed,
  for members only, not in your country, a premiere that hasn't started, and
  so on), Transclip says so in one plain line.
- yt-dlp and ffmpeg no longer run in the folder you're in, so a `yt-dlp.conf`
  there is ignored. Your own yt-dlp settings still apply.
- A missing ffmpeg is said before the speech model and the audio are
  downloaded, not after.
- `--delete-model` deletes only Transclip's own speech models, never anything
  else in the folder an older Transclip used.
- `--report` also leaves out playlist ids and channel names. Control codes in
  yt-dlp's error messages are left out.
- **For scripts:** the transcript printed with `--print` (or into a file or
  another program) changed in four ways, on purpose: every word kept, repeated
  caption lines kept, headings at sentence ends, and no `<unk>`. A few
  messages on standard error changed too. The README's "In scripts" section
  lists them.

## 0.2.0 (22 November 2026)

- A new screen: you watch Transclip look the video up and try each place
  the words can come from, then the same screen shows the transcript and
  which source it used. Press `q` at any point to stop; it tidies up as it
  goes.
- Press `s` to save the transcript as a text file in Downloads, or use
  `--save [FOLDER]` to save it somewhere else as well as copying it.
- `--timestamps` puts the time each paragraph starts, like `[12:40]`, in
  front of it.
- If the video has chapters, they become headings in the transcript.
- On videos YouTube has dubbed into other languages, Transclip now takes the
  speaker's own transcript rather than a dub's.
- `--lang` now defaults to your Mac's language instead of English.
- Quicker: YouTube is asked about each video once instead of several times.
- While transcribing on your Mac, the progress bar moves smoothly and says
  how long it took.

## 0.1.1 (18 November 2026)

- New `transclip --report` copies a short report to paste into a GitHub
  issue: your Transclip, macOS, yt-dlp and ffmpeg versions, whether the
  speech model is downloaded, and the last error. Links, video IDs and your
  folder names are left out. When something fails, Transclip mentions it.
- If YouTube says captions were asked for too often (HTTP 429), Transclip
  transcribes on your Mac for the next 30 minutes instead of asking again,
  which would keep the limit going. Videos in other languages still try
  captions, since the Mac's model is English only.
- After that refusal it no longer asks for YouTube's automatic transcript in
  the same run, which would be refused too.
- A refusal like this no longer suggests updating yt-dlp, since that
  wouldn't help.

## 0.1.0 (17 November 2026)

First release, an early preview.
