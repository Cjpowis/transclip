# Transclip

Get the full transcript of a YouTube or Facebook video, or an Apple Podcasts
episode, onto your clipboard, ready to paste into ChatGPT, your notes, or
anywhere else.

**Early preview, version 0.6.** For Macs with Apple Silicon (M1 or later) and
macOS 13.4 or newer. Free and open source.

## What it runs on

| | Supported |
| --- | --- |
| Processor | Apple Silicon: M1, M2, M3, M4 and later. Not Intel Macs |
| macOS | 13.4 (Ventura) or newer. On an older macOS, Homebrew won't install it, and macOS won't start it |
| Windows, Linux | Not yet |

## Install

1. Open **Terminal**: press ⌘ and Space, type `Terminal`, press Return.
2. If you don't have Homebrew yet, paste this and press Return (it's the
   one line from [brew.sh](https://brew.sh)):

   ```
   /bin/bash -c "$(curl -fsSL https://raw.githubusercontent.com/Homebrew/install/HEAD/install.sh)"
   ```

   It asks for your Mac password; nothing shows as you type, which is
   normal. When it finishes it prints **Next steps** with a couple of lines
   to paste. Paste them, or Terminal won't find `brew`.
3. Paste this and press Return:

   ```
   brew install cjpowis/tap/transclip
   ```

   This also installs **yt-dlp** and **ffmpeg**, which Transclip uses, and
   NVIDIA's speech model (about 650 MB), so it's ready for the first video
   that needs it.

Already have Transclip? `brew upgrade transclip` gets 0.6. Coming from 0.2,
also run `transclip --delete-model` to free the 650 MB it downloaded.

## Use

Type `transclip` and press Return, then paste a YouTube, Facebook or Apple
Podcasts link and press Return. Facebook videos, Reels and share links
(`fb.watch/…`, `facebook.com/share/…`) all work. Other sites aren't supported.

For a podcast, open the episode in Apple Podcasts, share it and copy its link.
A link to a whole show doesn't say which episode you want, so Transclip asks
for the episode's own.

You watch it work on one screen: it looks the video up, tries each place the
words can come from, and shows which one it used. The transcript is copied to
your clipboard straight away and shown below. Press `c` to copy it again, `s`
to save it as a text file in Downloads, `q` to quit. Esc goes back to the box
for the next video. While one is being worked on, Esc stops it and goes back,
and nothing is kept from it.

You can also give the link straight away: `transclip "https://www.youtube.com/watch?v=..."`.
Keep the quotes: without them, zsh won't accept a link containing `?` or `&`.

If the video has chapters, they become headings in the transcript.

## Where the text comes from

Transclip takes the first of these that works:

1. **The video's own captions.** Instant, and only as good as whoever, or
   whatever, made them.
2. **The site's automatic transcript.** YouTube's in the video's own
   language, if it has punctuation; on videos YouTube has dubbed into other
   languages, the speaker's own transcript, not a dub's. Facebook's, which it
   makes from what's said, so it's in the video's own language too.
3. **Transcribing the audio on your Mac** with NVIDIA's speech model
   (English only). A 15-minute video takes about 30 seconds.

For a podcast episode there are two places:

1. **The publisher's transcript**, if the podcast has published one with the
   episode. Nothing is downloaded but the words, so it takes a second or two,
   in any language. If it says who's speaking, so does your transcript.
2. **Transcribing the audio on your Mac**, as above. An hour-long episode takes
   about two minutes.

To find the publisher's transcript, Transclip asks Apple's public podcast
directory where the podcast's feed is, and then reads the feed from the
podcast's own server. It checks what it gets before using it. If the transcript
is empty, stops partway through the episode, has times that can't be right, is
only a summary, or is in a format Transclip can't use, it says so in a line and
transcribes the episode on your Mac instead. Most podcasts don't publish one.
It never uses the transcripts Apple makes itself.

The transcript is the podcast's language if there's a choice, or the one you
ask for with `--lang`.

If the episode can be watched too, the transcript screen says so, and `v` shows
where: its page in Apple Podcasts, once Transclip has checked that there's a
picture and that it's about as long as the episode, or a YouTube video the
podcast lists for it, which isn't checked. Return copies the link. In a terminal
that opens links you can tap it instead. The video itself is never downloaded,
and nothing about it is saved.

Want a fresh transcript made on your Mac? Use `transclip -t` to skip
everything else and go straight to transcribing the audio. English only. For a
podcast, neither Apple's directory nor the podcast's feed is asked for anything
then.

For step 3 Transclip downloads as little as it can without losing words: on
YouTube a small track of only sound, and on Facebook the same when there is
one, or else the smaller of Facebook's two video files when its sound is just
as good (often a tenth of the size), and the larger only when it isn't. For a
podcast that also has video, it downloads just the sound.

If the captions or the automatic transcript fail to download, Transclip tries
once more a few seconds later. If that fails too, it says why and goes on to
the next of the three, and says which one it used.

If YouTube says captions were asked for too often, Transclip goes straight to
step 3 for the next 30 minutes rather than asking again. (Videos in other
languages still try captions, since step 3 is English only.)

The speech model only understands English. For a video YouTube says is in
another language, Transclip uses YouTube's own transcript, or says there isn't
one. If a podcast says it's in another language and has no transcript of its
own, Transclip warns you and transcribes it anyway, as podcasts sometimes get
that wrong. YouTube often doesn't say, Facebook never does, nor do some
podcasts, and then Transclip warns you that anything not in English comes out
as nonsense. So does a part in another language, such as an interview in an
English video, and that has no warning. The warning is on the transcript
screen, under the speech model's name, and there again when you open the
transcript from your History. On a short screen it's on the top edge of the
transcript's box instead, unless the screen is too narrow for that as well.

A Facebook video's own automatic transcript is made from what's said, so
Transclip uses it whatever its language, before transcribing on your Mac.

## History

Every finished transcript can be kept on your Mac, so you can open it again
straight away and search it. The first time the home screen opens, Transclip
asks whether to. Neither answer is chosen for you: press `1` or `2`, or an
arrow and then Return. No transcripts are kept until you say yes.

- **Recent:** the home screen fills the window with your newest videos, as
  columns: where each is from, its title, how many words and when. A video
  done more than once has ×2, ×3 beside it. Press `↓` to pick one, or to see
  all of History, and `P` to pin the one picked to the top (up to five, or as
  many as Options allows; `P` again unpins it). Overview at the bottom has
  the totals, when there's room for it. `/` goes to History's search, and `?`
  shows every key.
- **History** lists every video under the day it was made. Type to search the
  titles and the words; Return opens one at the first match, and `n` goes to
  the next. In Japanese, Chinese and Thai, only the start of a phrase can be
  found, not a word in the middle of one. `↓` goes into the list, where
  letters are keys (`/` goes back to the search, `?` lists them):
  - `s` sorts: newest or oldest, most or fewest words, longest or shortest,
    title, YouTube then Facebook then podcasts, by channel, most or fewest words a minute,
    and fastest or slowest channels. Words a minute is a video's words over
    its length; a channel's is all its videos' words over all their minutes.
  - `→` shows a video's copies, ⭐ the one that opens; `d` makes the copy
    you're on the default, `o` deletes the others, `←` closes them.
  - `Space` picks videos, `a` picks them all, and `x` deletes them, or the one
    you're on, asking "y or n?" first. For ten seconds, or as long as Options
    says, `u` brings them back.
  - `p` pins or unpins one.
- **Opening one** shows it as it was, and copies it (unless Options says only
  with `c`). `x` deletes it, asking "y or n?" first.
- **A video you already have:** pasting it again asks whether to open the
  saved one (instant) or make it again.

History is kept in `~/Library/Application Support/transclip/transclip.db`,
which only your user can read. To delete it, quit Transclip, then delete
`transclip.db` and, if they're there, `transclip.db-wal` and
`transclip.db-shm` beside it. The first question is then asked again. Keeping
History can also be turned off, or all of it deleted, in Options.

## Settings

Press `O` on the home screen, with nothing in the box, for Options. A live
preview at the top shows what the setting you're on changes. `↑` `↓` choose,
`←` `→` change, `r` puts one back, and Esc is done; each change is kept as you
make it.

- **Front screen:** a blank line between videos, a label beside the pin, how
  many can be pinned (0 turns pinning off), how many videos to show, the space
  above Overview, and Overview itself.
- **Look:** the site icons (YouTube's and Facebook's logos and a podcast one,
  which need a font with icons such as a Nerd Font; a red ▶, a blue f and a
  purple ♪, the default; or none),
  colours (ask the terminal, dark or light), the accent colour, and a 24- or
  12-hour clock.
- **Transcripts:** copy as soon as it's ready or only with `c`, timestamps by
  paragraph or by sentence, also save a text file to Downloads, Desktop or
  Documents, and where the words come from (captions first, or always your
  Mac).
- **Your data:** keep History on or off, how long `u` can undo a delete,
  delete all History (it asks if you're sure, then for DELETE ALL typed in
  capitals), tidy up transcripts older than 30 days, 3 months or a year
  (pinned ones stay; it asks before deleting any), delete older copies, and
  delete the speech model.

These are for Transclip on screen only: `--print`, and output to a pipe or a
file, stay as they were.

## Over SSH, to your phone

Run Transclip over SSH from a phone app such as Termius and the transcript
lands on your **phone's** clipboard, not the Mac's.

Over SSH, Transclip can't tell whether the copy arrived. Termius takes it.
Apple's Terminal ignores it, and so does iTerm2 unless it's allowed in its
settings, and Transclip still says it's copied.

Inside tmux it works without changing any setting. Long copies need tmux 3.3
or newer: tmux 3.2a drops a copy over about 20,000 characters, without saying
so.

## Command-line options

| Option | What it does |
| --- | --- |
| `-t`, `--transcribe` | Skip the site's text and always transcribe on your Mac |
| `-p`, `--print` | Print the transcript instead of showing it on screen |
| `--lang CODE` | Caption language to look for first, like `fr` (default: your Mac's language, or the podcast's own) |
| `--no-copy` | Don't copy to the clipboard |
| `--text-only` | Leave the title and link off the copied text |
| `--timestamps` | Put the time each paragraph starts, like `[12:40]`, in front of it |
| `--save [FOLDER]` | Also save it as a text file, in Downloads or the folder given (made if it's missing) |
| `--delete-model` | Delete a speech model Transclip downloaded (about 650 MB). The one Homebrew installed goes when you uninstall |
| `--report` | Copy a short report to paste into a GitHub issue |

## In scripts

With `--print`, or when the output goes to a file or another program, standard
output gets the transcript and nothing else, with no colours. Everything else
goes to standard error. It ends with 0 when it worked, 1 when it didn't, 2 for
an option it doesn't know, and 130 when it was stopped. Nothing is asked about
History; once you've said yes on the home screen, these transcripts are kept
too.

Compared with 0.2, the transcript changed in four ways, on purpose:

- Every word the speech model writes is kept. A word said twice running
  ("that that") lost one before, and numbers and addresses such as 3.5 and
  example.com were taken apart. A word or short phrase the model gets stuck on,
  and writes three times or more in the same instant, is written once.
- A line of captions said twice running is kept twice.
- A chapter's heading comes at the nearest sentence end to the chapter's mark,
  not in the middle of a sentence.
- The speech model's mark for a sound it has no letters for, `<unk>`, is left
  out.

And five messages on standard error changed:

- When YouTube itself is the reason a video can't be done (private, removed,
  for members only, not in your country, a premiere that hasn't started, and
  so on), the message says so in one plain line.
- Colour codes are left out when standard error isn't a terminal.
- Captions that come with the video are called its **own** captions, not
  human-written ones.
- A line says when a download of captions or the automatic transcript is tried
  once more.
- A line warns, before transcribing, when YouTube doesn't say what language the
  video is in.

Since 0.7, a podcast episode's text is the publisher's transcript if there's a
good one, and a line says why if it isn't used. Add `-t` to always have the
episode transcribed on your Mac.

## Keep yt-dlp up to date

YouTube, Facebook and Apple Podcasts change often, and yt-dlp keeps up within days. If a video
won't download, Transclip tells you when your yt-dlp is out of date and how to
update it. For the most reliable results, switch to yt-dlp's latest code:

```
brew reinstall --HEAD yt-dlp
```

and update it now and then with `brew upgrade --fetch-HEAD yt-dlp`.

Transclip runs yt-dlp and ffmpeg from a folder only the system can change, not
the one you're in, so a `yt-dlp.conf` in your current folder is ignored. Your
own yt-dlp settings (`~/.config/yt-dlp/config`) still apply.

## Good to know

- Live streams, playlists and channel links aren't supported. Give it a
  single video.
- Transclip doesn't sign in to Facebook, so it can only get Facebook videos
  anyone can watch without an account. For one that's deleted, private, for
  signed-in people only or age-restricted, it says so in one plain line.
- Podcast episodes only for a show's subscribers can't be transcribed.
- A podcast's feed can be on any server, so Transclip only opens secure
  addresses on the public internet, never one on your own network. If your Mac
  uses a proxy it can't check that, so it leaves the feed alone and transcribes
  the episode on your Mac.
- A Facebook video's title is shown without the view and reaction counts
  Facebook puts in front of it, and the link copied, saved and kept in your
  History is without what Facebook adds to follow who shared it. So is an Apple
  Podcasts link.
- What's saved on your Mac: your History (it keeps no transcripts until you
  say yes), the speech model, and in `~/Library/Caches/transclip` the last
  error message (for `--report`) and, if YouTube says captions were asked for
  too often, a note of when to try them again. Downloads go in a temporary
  folder that's deleted afterwards, even if you press `q` or Ctrl-C partway
  through, or the SSH connection drops.
- Once you stop a video (Esc, `q` or Ctrl-C), nothing more is copied, printed
  or saved from it. Your clipboard is left as it was.
- No account, no cloud, no tracking. The transcribing runs on your Mac.
- Please respect creators' rights when you use transcripts.

## Uninstall

```
brew uninstall transclip
```

This removes Transclip and the speech model Homebrew installed. Your History
stays. To delete it too, and anything an older Transclip downloaded, also
delete the folders `~/Library/Application Support/transclip` and
`~/Library/Caches/transclip`.

## Questions or problems

Ask a question in
[Discussions](https://github.com/Cjpowis/transclip/discussions), or report a
problem in [Issues](https://github.com/Cjpowis/transclip/issues).

For a problem, run `transclip --report` and paste what it copies into the
issue. It lists your Transclip, macOS, yt-dlp and ffmpeg versions and the
last error, and leaves out links, video and playlist IDs, channel names and
your folder names.

What's changed in each version is in [CHANGELOG.md](CHANGELOG.md).

## Credits

- [yt-dlp](https://github.com/yt-dlp/yt-dlp) and [FFmpeg](https://ffmpeg.org)
  do the downloading and audio conversion.
- Speech recognition is NVIDIA's
  [parakeet-unified-en-0.6b](https://huggingface.co/nvidia/parakeet-unified-en-0.6b),
  run with [parakeet-rs](https://github.com/altunenes/parakeet-rs) and
  [ONNX Runtime](https://onnxruntime.ai). Transclip doesn't include the model:
  Homebrew downloads the ONNX export by
  [bobNight](https://huggingface.co/bobNight/parakeet-unified-en-0.6b-onnx)
  from Hugging Face when it installs Transclip, and checks every file's
  fingerprint. The model is licensed by NVIDIA Corporation under the
  [NVIDIA Open Model License](https://www.nvidia.com/en-us/agreements/enterprise-software/nvidia-open-model-license/),
  which applies to your use of it.
- Each download includes `THIRD-PARTY-NOTICES.txt`, with the licences of the
  libraries built into Transclip.

## Licence

MIT. See [LICENSE](LICENSE).
