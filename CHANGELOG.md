# Changelog

## 0.8.0 (2 January 2027)

Needs a Mac with Apple Silicon (M1 or later) and macOS 13.4 or newer, as
before. Your History carries over, but **once this version has opened it,
Transclip 0.7.4 and older can't.** To be able to go back, first copy
`transclip.db` from `~/Library/Application Support/transclip`.

- **Return pastes the link you copied** when the box on the home screen is
  empty, from the Mac's clipboard. Return again starts it. Over SSH too: if your
  iPhone is near the Mac, Apple's Universal Clipboard puts what you copy there.
  It only takes a single link that Transclip can use.
- **Auto-fill copied links,** in Options: the empty box says when you've copied a
  link, and Return pastes it. Choose how it shows: a Paste button that pulses, a
  softer pulse, the box's edge, a light along the words, two flashes, or the link
  itself. The Paste button can start the link too, in one press. All of this is
  off until you turn it on, as it looks at the Mac's clipboard every second
  while the home screen is open and the box is empty. Nothing is kept, only a
  link Transclip can use counts, and nothing starts by itself.
- **Return's button says Go** once there's a link in the box that it can start.
- **Text colour,** in Options: type or paste any colour code, such as `#8FD6BD`,
  for the text that isn't highlighted, and make it bold if you like. The codes
  you've used are kept in **Your colours,** to go through with the arrows, add
  to and delete. Default puts it back as it was.
- **A bin.** `Del`, or Backspace, which is the delete key on a Mac, deletes a
  transcript in one press: on the screen it's just finished on, or in History. It
  goes in the bin, and `B` opens that to put it back as it was, delete it for good
  or empty the lot. Things stay for 30 days, or as long as you choose in Options:
  days, months and years together, or until a date, typed or picked from a calendar.
  This takes the place of the ten seconds there were to undo a delete.
  - Pasting a video that's in the bin offers it back at once, or a new one.
  - Deleting all History empties the bin too. Tidying up, and deleting older
    copies in Options, still delete for good.
- **A tidier front page.** **Link** and **My files** are at the top, and `Tab` goes
  between them. Under the box, **Get** says what you want from a link: its words,
  its audio or both. The day and time are at the top right. Each page says a thing
  once, and has only the keys that matter: `?` lists the rest, in plain words, and
  `?` again opens a map of how the pages join up, to go to any of them.
- **History is where transcripts are looked after,** and the front page only opens
  them. `/` goes there, and `/` again searches. Pinning and deleting have moved
  there from Recent. `H` still opens it too.
- **My files can be cleared:** `C` empties its list of recent files, and `U` puts it
  back. No files are deleted, and they stay in Audio and Videos.
- **A library.** In History, `Tab` goes across to **Audio**, **Videos** and the bin.
  Audio and Videos have what's been kept from links and what's yours. Words, audio
  and video each have a mark that's the same everywhere: with an icon font, a
  clapperboard for video and a sound wave for audio.
- **Keep the audio or the video too.** Choose Audio or Both on the front page, or
  "Keep the video too" in Options. It asks first about anything over a size you
  type, such as `750mb`. Videos aren't kept until you say so.
- **Your own videos and recordings,** one or many at a time. Return on My files
  opens a list of them, or drop them on the window. Then it's one question at a
  time:
  - **Join them into one,** by numbering them in the order you want, or **keep them
    separate.** Videos join into a video, and recordings into a recording. A mix is
    always kept separate.
  - **What do you want?** A video, audio, a transcript: tick any of them. What's
    joined has a name, which you can change there, or later with `R` on its page,
    with its files and its folder.
  - Files that are alike are joined just as they are, in seconds, and nothing is
    lost. Different ones are made again in one kind, which takes a while for
    video, and it says about how long.
  - A joined transcript has each file's name as a heading, and its times run on
    from one file to the next. It's put together from the files' own transcripts,
    so it's never paid for twice.
  - Each thing is kept as soon as it's ready, so stopping loses nothing that's
    done. Your files are never moved, changed or deleted.
- **Everything has a place** in `~/Transclip`, or a folder of your own: `Audio` and
  `Videos` for links, by where they're from, `Joined`, and `From my files`. Each of
  yours has a folder with its name and when it was made, and its transcript is in
  there as text, with subtitles (`.srt`) for its video. Options says which of those to
  save.
- **When each word is said** is kept with transcripts made by Parakeet or ElevenLabs,
  so timestamps by sentence are exact, and subtitles can be made. Transcripts from
  before haven't any.
- **A page of its own** for each file, link and joined one, with every transcript
  of it, its audio and video, what it's made from and what it's joined into, each a
  press away. Return goes there from Audio and Videos, and `I` from a transcript or
  History. It's also where to transcribe one again or take its audio.
- **Choose what transcribes** with `M`, or in Options. Parakeet, on your computer,
  is still what's used. ElevenLabs can be added with a key of your own: over 90
  languages, speakers told apart and named where it can, and names you want got
  right. It's online and paid, so it says the price and asks each time before
  anything is sent, and captions still come first. The key stays in a file only
  you can read, and **API key** in ElevenLabs settings replaces it or takes it off
  your computer. For a file of yours, everything ElevenLabs sends back is saved just
  as it came, beside its transcript.
- **Keys are lit in their words** (**C**opy), on a row under the page with Esc
  always at the right and Scroll over the transcript. Key hints, in Options, puts
  them back beside their words.
- **Transclip is always dark.** "Colours" has gone from Options. The row that's
  chosen could be on white when a terminal didn't say in time that it was dark;
  now it never is, and on a light terminal it's dark behind the page too.
- **`R` removes a podcast** on its page in Podcast sources, once it has asked.
- **Options is six pages** of plain questions: Look, Transcribing, When it's done,
  Copied links, What's kept, and Start again. What the one you're on does is said
  under a line, and one that would do nothing isn't shown.
- **Save** isn't among the finished screen's keys when History keeps the
  transcript anyway. `s` still saves a text file.
- **What you've paid ElevenLabs for isn't lost when Transclip closes.** Quit, go back
  or lose your SSH connection once it's sent, and it carries on by itself. The
  transcript is saved when you next open Transclip, or as you wait on the front page.
  A Mac doesn't go to sleep by itself meanwhile. If the computer's own connection is
  cut off it still can't be had back, but Transclip says so before you pay twice.
- **No stray code at the end of the rain.** In tmux, started by an alias or a
  launcher, a strip of code showed for a moment where your prompt was about to be.
  Now that row is left empty until the prompt's there.
- **The cursor blinks evenly.** Pages were drawn again every quarter or fifth of a
  second, which didn't fall when the cursor was to show or go, so some blinks were
  longer than others, most of all in History's search. Now a page waits until its
  cursor or the clock is to change, and otherwise isn't drawn until a key's pressed.
- **Esc then Return, pressed quickly over SSH, no longer counts as yes.** The two
  can arrive as one key, which Options took as Return on pages that delete
  things, all your History among them. Now it does nothing, on every page.

## 0.7.4 (1 January 2027)

Needs a Mac with Apple Silicon (M1 or later) and macOS 13.4 or newer, as
before. Your History carries over. (There was no 0.7.1, 0.7.2 or 0.7.3.)

- **Transclip rains away when you quit.** Green Japanese characters fall down
  the screen, the app turns into green symbols and is washed away, and you're
  back at your prompt. It takes about two and a quarter seconds, and pressing
  any key skips it: what you type goes to your shell.
  - In tmux, the rain leaves faded green blocks of changing Japanese characters
    where the words under Transclip are. Shots of code run down onto them and
    land your own text a letter at a time, in no order, with the end of your
    prompt the last. Other terminals don't let an app see what's under it, so
    there it comes back all at once when the rain stops.
  - Not when something went wrong, or when you stop a video that's still being
    worked on: those close at once, as before. Not on Windows yet.
- **Rain like the film's,** if you'd rather: choose the Film profile. The app
  dims, long streams of code fall and pass, and then one more goes down each
  column and lights your letters as it goes by them. It takes a little under
  four seconds.
- **Rain on exit has a page of its own in Options.** Turn it off or on, change
  any of 26 things about it, press `p` to play it there, and save what you've
  made as a profile with a name. Default and Film are always there to go back
  to. Rain speed is in Options itself.
  - What you haven't saved is never lost by changing another profile, or pasting
    settings: it's kept as a profile called Earlier 1, and so on.
- **`H` History** is now beside `O` Options at the bottom of the home screen on
  a phone too, not only in a wider window.

## 0.7.0 (28 December 2026)

Needs a Mac with Apple Silicon (M1 or later) and macOS 13.4 or newer, as
before. Your History carries over.

- **Publisher's transcripts for podcasts.** Some podcasts publish a transcript
  with each episode. Transclip now looks for it first and, if it's a good one,
  uses it: no audio is downloaded, it takes a second or two, it works in any
  language, and it says who's speaking if the podcast does. It isn't used if it
  stops partway, is only a summary, or has times that don't fit the episode.
  Transclip then says why and transcribes the episode on your Mac, as before.
  - To find it, Transclip asks Apple's public podcast directory and the
    podcast's own server. `transclip -t` still asks neither, nor does "This
    computer" in Options.
  - `--print` uses it too, and doesn't go by Options, so a script that wants
    every episode transcribed on your Mac needs `-t`.
  - History says which copies are the publisher's and which are Parakeet's, and
    pasting an episode you have offers both.
- **Where to watch a podcast.** When an episode has video, the transcript screen
  says so and `v` shows the link: its page in Apple Podcasts, checked to have a
  picture and to be about as long as the episode, or a YouTube video the podcast
  lists, which isn't checked. Return copies it, over SSH too. The video isn't
  downloaded, and nothing about it is saved.
- **Podcast sources,** in Options, or with `transclip podcasts`: the podcasts
  you've used, and whether each one publishes transcripts. Search them, sort
  them, and open one to test it, look for its feed again if it has moved, or
  turn its transcripts off so it's always transcribed on your Mac. `a` adds one,
  by its link or one of its episodes'.
  - It's off until you turn on **Remember podcasts**, as it's a record of what
    you listen to. It's separate from History, and turning it off asks whether
    to forget them.
  - **A feed address of your own,** for a podcast that Apple lists the wrong
    place for, or a feed that's yours. It's checked first, and nothing changes
    until you say yes. Transclip never rewrites one you set: if it stops
    answering, Apple's is used for that episode and it says so.
  - For scripts and assistants, `transclip podcasts list`, `show`, `test`, `add`
    and `set`, with `--json`. They only say what they would change unless you add
    `--yes`.
- **Podcasts in other languages.** If a podcast says it isn't in English and has
  no transcript of its own, Transclip still transcribes it, and warns you that
  the speech model only understands English.
- **`H` opens History** from the home screen, on its list, so `s` sorts it
  straight away. History's search now says that `↓` goes to the list, where
  sorting is.
- **Clearer words for transcripts made on your Mac.** Every screen now says
  "Transcribed locally by Parakeet", not "Listening on this Mac".
- If another program has your History open, Transclip waits a second for it, as
  it meant to, not nearly three.

## 0.6.1 (28 December 2026)

Needs a Mac with Apple Silicon (M1 or later) and macOS 13.4 or newer, as
before. Your History carries over.

- **Podcasts with video work.** Episodes of shows that also have video, such as
  Modern Wisdom, ended in a wall of errors from ffmpeg. Transclip now gets just
  their sound, never the video. If any part of it can't be downloaded, it says
  so and doesn't make a transcript with a gap in it.
- **Errors about podcasts** give only the site of an address, not the rest of
  it, which can have a private code in it.

## 0.6.0 (27 December 2026)

Needs a Mac with Apple Silicon (M1 or later) and macOS 13.4 or newer, as
before. Your History carries over.

- **Apple Podcasts.** Paste an episode's link, shared from Apple Podcasts, as
  you would a YouTube link. Transclip can only get an episode's sound, so it's
  always transcribed on your Mac, in English only. The show's name is kept
  with it, and pasting an episode you already have asks whether to open it. A
  link to a whole show gets a plain answer asking for the episode's own.
- **The heading** is now "Get the words from video and audio", with a purple ♪
  for Apple Podcasts beside the other two icons, and History's sort by site
  goes YouTube, Facebook, then podcasts.
- **When a site is in trouble** and answers with an error of its own,
  Transclip no longer says the video has been removed.

## 0.5.0 (19 December 2026)

Needs a Mac with Apple Silicon (M1 or later) and macOS 13.4 or newer, as
before. Your History carries over, and 0.4.0 can still open it.

- **A fuller home screen.** It fills the window: Recent shows as many of your
  videos as fit, as columns (where it's from, the title, how many words and
  when), with a blank line between them if you like. A video done more than
  once has ×2, ×3 beside it. Overview at the bottom has the totals:
  transcripts, words, the room they take and when the last one was made.
  `?` shows every key.
- **Pins.** Press `P` on a video in Recent (or `p` in History) to pin it to
  the top, under a pin and a faint line, with a label of your own if you
  like. Up to five, or as many as Options allows.
- **History sorts.** In History, `↓` goes into the list, where `s` sorts:
  newest or oldest, most or fewest words, longest or shortest, title,
  YouTube then Facebook, by channel, most or fewest words a minute, and
  fastest or slowest channels. The headings follow the sort, and it's
  remembered.
- **Copies.** `→` shows a video's copies under it, with where the words came
  from. ⭐ marks the one that opens; `d` makes another the default, and `o`
  deletes the rest.
- **Deleting several.** `Space` picks videos, `a` picks them all, and `x`
  deletes them, asking "y or n?" first and saying if any are pinned. For ten
  seconds, or as long as Options says, `u` brings them back. In a search,
  only the transcripts shown are deleted.
- **Options** (`O` on the home screen, with nothing in the box) has a live
  preview of what you're changing, and settings for the home screen (space
  between videos, the pin label, how many can be pinned and shown, Overview),
  the look (site icons, colours, accent colour, 12- or 24-hour clock), copied
  text (copy as soon as it's ready or only with `c`, timestamps by paragraph
  or by sentence, also save a text file to Downloads, Desktop or Documents,
  captions first or always this Mac), and your data (keep History on or off,
  the undo time, delete all History, tidy up transcripts older than 30 days,
  3 months or a year, delete older copies, delete the speech model). Deleting
  all History asks if you're sure, then for DELETE ALL typed in capitals;
  tidying up asks before deleting any. These settings are for Transclip on
  screen only: `--print`, and output to a pipe or a file, are as before.
- **A quieter look.** The box has no fill, keys are drawn bold with a quiet
  word beside them, and on a dark terminal the titles are light whatever the
  terminal's own text colour.
- **The transcript screen:** `x` deletes it, asking "y or n?" first and saying
  if it's pinned. Backspace only goes back.

## 0.4.0 (18 December 2026)

Needs a Mac with Apple Silicon (M1 or later) and macOS 13.4 or newer, as
before.

- **Facebook videos.** Paste a Facebook video, Reel or share link
  (`fb.watch/…`, `facebook.com/share/…`, `m.` and `web.` links too) as you
  would a YouTube link. Transclip takes the video's own captions, then
  Facebook's automatic transcript, then transcribes the audio on your Mac, as
  for YouTube. Facebook's automatic transcript is made from what's said, so
  it's used whatever its language; Facebook doesn't say what language a
  video is in, and the speech model only understands English.
- **Small downloads.** To transcribe a Facebook video on your Mac, Transclip
  downloads its track of only sound when there's one good enough for speech,
  or else the smaller of Facebook's two video files when its sound is just as
  good (often a tenth of the size), and the larger only when it isn't.
- **Plain answers** for a Facebook video that's deleted, private, only for
  signed-in people or age-restricted. Transclip doesn't sign in.
- **Clean titles and links.** A Facebook video's title is shown without the
  view and reaction counts Facebook puts in front of it, and the link copied,
  saved and kept in History is without what Facebook adds to follow who
  shared it (`share_url`, `rdid`, `mibextid`, `fbclid` and the like). History
  knows a video whichever link it came by.
- **Only YouTube and Facebook.** Links to other sites are refused before
  anything is downloaded, and so is a share link that leads to one.

YouTube transcripts are as before. Five messages on standard error changed:

- Something that isn't a link (search words, a file's path) is refused before
  yt-dlp runs.
- yt-dlp's advice about signing in with a browser's cookies isn't passed on.
- A link yt-dlp doesn't support gets a plain answer.
- An error from a site Transclip doesn't recognise says sites change often,
  rather than naming YouTube.
- A video with no sound says so plainly, not with ffmpeg's error.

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
