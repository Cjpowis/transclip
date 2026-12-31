//! Facebook video and Apple Podcasts support: caption formats, automatic transcripts, audio
//! fallback, refusals, history, cancellation and redaction. Offline tests
//! using a stand-in yt-dlp; real-video checks are separate.
#![cfg(unix)]

mod common;

use std::path::Path;
use std::process::{Command, Output, Stdio};

use common::assert_nothing_in;
use common::run::{ENTER, ESC, Run};
use rusqlite::Connection;
use tempfile::TempDir;

/// What it does goes by the link it's given, then by the video's title in the
/// saved lookup. Its version is today's, so there's no advice to update it,
/// unless $HOME/version says otherwise. Every time it runs is noted in $HOME/asked, and every time
/// the audio is asked for in $HOME/audio. The audio never arrives, so a run
/// that gets as far as listening ends there.
const YT_DLP: &str = r##"#!/bin/sh
echo "$*" >> "$HOME/asked"
case " $* " in
*" --version "*) cat "$HOME/version" 2>/dev/null || date +%Y.%m.%d; exit ;;
*" -J "*)
  case " $* " in
  *slowlookup*) echo "$$" > "$HOME/pids"; exec sleep 60 ;;
  *podcasts.apple.com*i=1000482637777*) echo '{"id":"1000482637777","extractor_key":"ApplePodcasts","webpage_url":"https://podcasts.apple.com/us/podcast/x/id1135137367?i=1000482637777&t=95","title":"207 - Whitney Webb Returns","series":"The Tim Dillon Show","duration":5369,"url":"https://audio.example/e.mp3","format_id":"0","vcodec":"none"}' ;;
  *podcasts.apple.com*i=1000000000002*) echo '{"id":"1000000000002","extractor_key":"ApplePodcasts","webpage_url":"https://podcasts.apple.com/us/podcast/x/id1135137367?i=1000000000002&t=95","title":"A slow episode","series":"The Tim Dillon Show","duration":5369,"url":"https://audio.example/e.mp3","format_id":"0","vcodec":"none"}' ;;
  *podcasts.apple.com*i=1000000000003*) echo "ERROR: [apple:podcasts] 1000000000003: No video formats found!; please report this issue on  https://github.com/yt-dlp/yt-dlp/issues" >&2; exit 1 ;;
  *podcasts.apple.com*i=2000000000001*) echo '{"id":"2000000000001","extractor_key":"ApplePodcasts","webpage_url":"https://podcasts.apple.com/us/podcast/x/id1135137367?i=2000000000001","title":"Has video","series":"A show with video","duration":60,"url":"https://stream.example/whole/master.m3u8?token=SECRETCODE","format_id":"0","ext":"m3u8","protocol":"m3u8_native","vcodec":"none"}' ;;
  *podcasts.apple.com*i=2000000000002*) echo '{"id":"2000000000002","extractor_key":"ApplePodcasts","webpage_url":"https://podcasts.apple.com/us/podcast/x/id1135137367?i=2000000000002","title":"Has video","series":"A show with video","duration":60,"url":"https://stream.example/missing/master.m3u8?token=SECRETCODE","format_id":"0","ext":"m3u8","protocol":"m3u8_native","vcodec":"none"}' ;;
  *podcasts.apple.com*i=2000000000003*) echo '{"id":"2000000000003","extractor_key":"ApplePodcasts","webpage_url":"https://podcasts.apple.com/us/podcast/x/id1135137367?i=2000000000003","title":"Has video","series":"A show with video","duration":60,"url":"https://stream.example/refused-once/master.m3u8?token=SECRETCODE","format_id":"0","ext":"m3u8","protocol":"m3u8_native","vcodec":"none"}' ;;
  *podcasts.apple.com*i=2000000000004*) echo '{"id":"2000000000004","extractor_key":"ApplePodcasts","webpage_url":"https://podcasts.apple.com/us/podcast/x/id1135137367?i=2000000000004","title":"Has video","series":"A show with video","duration":60,"url":"https://stream.example/leaky/master.m3u8?token=SECRETCODE","format_id":"0","ext":"m3u8","protocol":"m3u8_native","vcodec":"none"}' ;;
  *podcasts.apple.com*i=2000000000005*) echo '{"id":"2000000000005","extractor_key":"ApplePodcasts","webpage_url":"https://podcasts.apple.com/us/podcast/x/id1135137367?i=2000000000005","title":"Has video","series":"A show with video","duration":60,"url":"https://stream.example/pictures/master.m3u8?token=SECRETCODE","format_id":"0","ext":"m3u8","protocol":"m3u8_native","vcodec":"none"}' ;;
  *podcasts.apple.com*i=2000000000006*) echo '{"id":"2000000000006","extractor_key":"ApplePodcasts","webpage_url":"https://podcasts.apple.com/us/podcast/x/id1135137367?i=2000000000006","title":"Has video","series":"A show with video","duration":60,"url":"https://stream.example/lists/master.m3u8?token=SECRETCODE","format_id":"0","ext":"m3u8","protocol":"m3u8_native","vcodec":"none"}' ;;
  *podcasts.apple.com*i=2000000000007*) echo '{"id":"2000000000007","extractor_key":"ApplePodcasts","webpage_url":"https://podcasts.apple.com/us/podcast/x/id1135137367?i=2000000000007","title":"Has video","series":"A show with video","duration":60,"url":"https://stream.example/slow/master.m3u8?token=SECRETCODE","format_id":"0","ext":"m3u8","protocol":"m3u8_native","vcodec":"none"}' ;;
  *podcasts.apple.com*i=2000000000008*) echo '{"id":"2000000000008","extractor_key":"ApplePodcasts","webpage_url":"https://podcasts.apple.com/us/podcast/x/id1135137367?i=2000000000008","title":"For subscribers","series":"A show with video","duration":60,"url":"https://play.itunes.apple.com/WebObjects/MZPlay.woa/podcast/hls/playlist.m3u8?a=SECRETCODE","format_id":"0","ext":"m3u8","protocol":"m3u8_native","vcodec":"none"}' ;;
  *podcasts.apple.com*i=3000000000001*) echo "ERROR: [apple:podcasts] 3000000000001: Unable to download m3u8 information: Max retries exceeded with url: /leaky/master.m3u8?token=SECRETCODE (caused by 'https://stream.example/leaky/master.m3u8?token=SECRETCODE')" >&2; exit 1 ;;
  *podcasts.apple.com*i=3000000000002*) echo '{"id":"3000000000002","extractor_key":"ApplePodcasts","webpage_url":"https://podcasts.apple.com/us/podcast/x/id1135137367?i=3000000000002","title":"Has video","series":"A show with video","duration":60,"url":"https://stream.example/page/master.m3u8?token=SECRETCODE","format_id":"0","vcodec":"none"}' ;;
  *podcasts.apple.com*i=2000000000000*) echo '{"id":"2000000000000","extractor_key":"ApplePodcasts","webpage_url":"https://podcasts.apple.com/us/podcast/x/id1135137367?i=2000000000000","title":"Has video","series":"A show with video","duration":60,"url":"https://stream.example/uncounted/master.m3u8?token=SECRETCODE","format_id":"0","ext":"m3u8","protocol":"m3u8_native","vcodec":"none"}' ;;
  *podcasts.apple.com*i=2000000000009*)
    at=whole; [ "$(grep -c i=2000000000009 "$HOME/asked")" = 1 ] && at=expired
    echo '{"id":"2000000000009","extractor_key":"ApplePodcasts","webpage_url":"https://podcasts.apple.com/us/podcast/x/id1135137367?i=2000000000009","title":"Has video","series":"A show with video","duration":60,"url":"https://stream.example/'"$at"'/master.m3u8?token=SECRETCODE","format_id":"0","ext":"m3u8","protocol":"m3u8_native","vcodec":"none"}' ;;
  *facebook.com/reel/999999999999*)
    echo "ERROR: [facebook] 999999999999: Unable to extract video data from HTTPS://www.Facebook.com/reel/999999999999 (facebook.com/reel/999999999999); please report this issue on  https://github.com/yt-dlp/yt-dlp/issues" >&2
    exit 1 ;;
  *facebook.com/live/1*) echo '{"id":"1","extractor_key":"Facebook","webpage_url":"https://www.facebook.com/live/1","title":"Live now","live_status":"is_live"}' ;;
  *facebook.com/reel/7000000000000000001*) echo '{"id":"7000000000000000001","extractor_key":"Facebook","webpage_url":"https://www.facebook.com/reel/7000000000000000001","title":"Slow on Facebook","uploader":"slow","duration":30,"subtitles":{"en_US":[]}}' ;;
  *fb.watch/ZMabcdefg/*) echo '{"id":"7106594312292453675","extractor_key":"Facebook","webpage_url":"https://www.facebook.com/reel/7106594312292453675?share_url=https%3A%2F%2Ffb.watch%2FZMabcdefg%2F","title":"Rockets on Facebook SRT","uploader":"nasa","duration":30,"subtitles":{"en_US":[]}}' ;;
  *facebook.com/share/r/CaptionAlias*) echo '{"id":"7106594312292453675","extractor_key":"Facebook","webpage_url":"https://www.facebook.com/reel/7106594312292453675?mibextid=abc&rdid=AbCdEfGhIjKlMnOp&share_url=https%3A%2F%2Fwww.facebook.com%2Fshare%2Fr%2FCaptionAlias%2F%3Fmibextid%3Dabc","title":"Rockets on Facebook SRT","uploader":"nasa","duration":30,"subtitles":{"en_US":[]}}' ;;
  *facebook.com/reel/7106594312292453675*) echo '{"id":"7106594312292453675","extractor_key":"Facebook","webpage_url":"https://www.facebook.com/reel/7106594312292453675","title":"Rockets on Facebook SRT","uploader":"nasa","duration":30,"subtitles":{"en_US":[]}}' ;;
  *facebook.com/reel/2222222222222222*) echo '{"id":"2222222222222222","extractor_key":"Facebook","webpage_url":"https://www.facebook.com/reel/2222222222222222","title":"Rockets on Facebook VTT","uploader":"NASA","duration":60,"language":"en","subtitles":{"en":[]}}' ;;
  *facebook.com/reel/4444444444444444*) echo '{"id":"4444444444444444","extractor_key":"Facebook","webpage_url":"https://www.facebook.com/reel/4444444444444444","title":"Silent on Facebook","uploader":"NASA","duration":10,"language":"en"}' ;;
  *facebook.com/reel/3333333333333333*) echo '{"id":"3333333333333333","extractor_key":"Facebook","webpage_url":"https://www.facebook.com/reel/3333333333333333","title":"Rockets on Facebook audio","uploader":"NASA","duration":20,"language":"en"}' ;;
  *facebook.com/share/r/Playlist*) echo '{"_type":"playlist","id":"999","extractor_key":"Facebook","title":"Two videos","entries":[]}' ;;
  *facebook.com/share/r/SignIn*) echo "ERROR: [facebook] 123: This video is only available for registered users. Use --cookies-from-browser or --cookies for the authentication." >&2; exit 1 ;;
  *facebook.com/share/r/Removed*) echo "ERROR: [facebook] 123: This video has been removed" >&2; exit 1 ;;
  *facebook.com/share/r/AgeGate*) echo "ERROR: [facebook] 1388064706077874: This video is age-restricted and requires authentication. Use --cookies-from-browser or --cookies for the authentication. See  https://github.com/yt-dlp/yt-dlp/wiki/FAQ#how-do-i-pass-cookies-to-yt-dlp  for how to manually pass cookies" >&2; exit 1 ;;
  *facebook.com/share/r/NotShown*) echo "ERROR: [facebook] 3676516585958356: No video found. Check if this post is accessible in your browser without being logged-in. If it is not, then use --cookies-from-browser or --cookies for the authentication. See  https://github.com/yt-dlp/yt-dlp/wiki/FAQ#how-do-i-pass-cookies-to-yt-dlp  for how to manually pass cookies. Otherwise, if the post is accessible in browser without being logged-in, please report this issue on  https://github.com/yt-dlp/yt-dlp/issues?q= , filling out the appropriate issue template. Confirm you are on the latest version using  yt-dlp -U" >&2; exit 1 ;;
  *facebook.com/share/r/Unsupported*) echo "ERROR: Unsupported URL: https://facebook.com/share/r/Unsupported" >&2; exit 1 ;;
  *facebook.com/share/r/RedirectVimeo*) echo '{"id":76979871,"extractor_key":"Vimeo","webpage_url":"https://vimeo.com/76979871","title":"Other site","duration":60,"subtitles":{"en":[]}}' ;;
  *facebook.com/share/r/RedirectTwitch*) echo "ERROR: [twitch:vod] v1234567890: This video is only available for subscribers" >&2; exit 1 ;;
  *facebook.com/share/r/RedirectInstagram*) echo '{"id":"123","extractor_key":"Instagram","webpage_url":"https://www.instagram.com/reel/123","title":"Other site","duration":60,"subtitles":{"en":[]}}' ;;
  *facebook.com/share/r/RedirectGeneric*) echo '{"id":"123","extractor_key":"Generic","webpage_url":"https://www.facebook.com/reel/123","title":"Other site","duration":60,"subtitles":{"en":[]}}' ;;
  *facebook.com/share/r/RedirectAddress*) echo '{"id":"123","extractor_key":"Facebook","webpage_url":"https://example.com/video.mp4","title":"Other site","duration":60,"subtitles":{"en":[]}}' ;;
  *facebook.com/reel/7777777777777771*) echo '{"id":"7777777777777771","extractor_key":"Facebook","webpage_url":"https://www.facebook.com/reel/7777777777777771","title":"Pictures on Facebook","uploader":"NASA","duration":20,"language":"en","formats":[{"format_id":"hd","url":"https://video.example/hd.mp4","vcodec":"h264","acodec":"aac"},{"format_id":"sd","url":"https://video.example/sd-good.mp4","vcodec":"h264","acodec":"aac"}]}' ;;
  *facebook.com/reel/7777777777777772*) echo '{"id":"7777777777777772","extractor_key":"Facebook","webpage_url":"https://www.facebook.com/reel/7777777777777772","title":"Pictures on Facebook","uploader":"NASA","duration":20,"language":"en","formats":[{"format_id":"hd","url":"https://video.example/hd.mp4","vcodec":"h264","acodec":"aac"},{"format_id":"sd","url":"https://video.example/sd-poor.mp4","vcodec":"h264","acodec":"aac"}]}' ;;
  *facebook.com/reel/7777777777777773*) echo '{"id":"7777777777777773","extractor_key":"Facebook","webpage_url":"https://www.facebook.com/reel/7777777777777773","title":"Pictures on Facebook","uploader":"NASA","duration":20,"language":"en","formats":[{"format_id":"123a","url":"https://video.example/a.mp4","vcodec":"none","acodec":"mp4a.40.5","abr":49.2,"asr":48000},{"format_id":"sd","url":"https://video.example/sd-good.mp4","vcodec":"h264","acodec":"aac"}]}' ;;
  *facebook.com/reel/6666666666666666*) echo '{"id":"6666666666666666","extractor_key":"Facebook","webpage_url":"https://www.facebook.com/reel/6666666666666666","title":"26K views \u00b7 1.2K reactions | Rockets on Facebook today | NASA","uploader":"NASA","duration":20,"automatic_captions":{"en_US":[]}}' ;;
  *facebook.com/reel/5555555555555555*) echo '{"id":"5555555555555555","extractor_key":"Facebook","webpage_url":"https://www.facebook.com/reel/5555555555555555","title":"Thai on Facebook","uploader":"NASA","duration":20,"automatic_captions":{"th_TH":[]}}' ;;
  *facebook.com*|*fb.watch*) echo '{"id":"1234567890123456","extractor_key":"Facebook","webpage_url":"https://www.facebook.com/watch/?v=1234567890123456","title":"Rockets on Facebook","uploader":"NASA","duration":45,"automatic_captions":{"en_US":[]}}' ;;
  esac
  exit ;;
esac
out=
while [ $# -gt 0 ]; do
  case $1 in
  -o) out=$2 ;;
  --load-info-json) about=$2 ;;
  --batch-file) stream=$2 ;;
  esac
  shift
done
dir=$(dirname "$out")
if [ -n "$stream" ]; then
  echo asked >> "$HOME/audio"
  cat "$stream" >> "$HOME/streams"
  case "$(cat "$stream") $(wc -l < "$HOME/audio" | tr -d ' ')" in
  *refused-once*" 1" | */expired/*) echo "ERROR: [generic] master: Unable to download webpage: HTTP Error 403: Forbidden (caused by <HTTPError 403: Forbidden>)" >&2; exit 1 ;;
  */whole/*|*refused-once*) echo "YTT|5|5|NA|NA|7|7"; echo sound > "$dir/audio.mp4" ;;
  */uncounted/*) echo "YTT|5|5|NA|NA|NA|NA"; echo sound > "$dir/audio.mp4" ;;
  *missing*)
    echo part > "$dir/audio.mp4.part"
    echo part > "$dir/audio.mp4.ytdl"
    echo "ERROR: [download] Got error: HTTP Error 404: Not Found. Giving up after 10 retries" >&2
    echo "ERROR: fragment 5 not found, unable to continue" >&2
    exit 1 ;;
  *leaky*)
    echo "ERROR: [generic] SECRETCODE: Something else first" >&2
    echo "ERROR: [generic] SECRETCODE: Unable to download webpage: HTTPSConnectionPool(host='stream.example', port=443): Max retries exceeded with url: /leaky/master.m3u8?token=SECRETCODE (caused by 'https://me:SECRETCODE@stream.example/leaky/master.m3u8?token=SECRETCODE')" >&2; exit 1 ;;
  */page/*) echo "ERROR: Unsupported URL: https://stream.example/page/master.m3u8?token=SECRETCODE" >&2; exit 1 ;;
  *pictures*) echo "ERROR: [generic] master: Requested format is not available. Use --list-formats for a list of available formats" >&2; exit 1 ;;
  *lists*) echo "YTT|5|5|NA|NA|7|7"; printf '#EXTM3U\n#EXTINF:4,\nhttps://stream.example/0.mp4?token=SECRETCODE\n' > "$dir/audio.mp4" ;;
  *slow*)
    echo part > "$dir/audio.mp4.part"
    echo "$$" > "$HOME/pids"
    exec sleep 60 ;;
  esac
  exit
fi
case "$out $(cat "$about")" in
*/captions.*"Rockets on Facebook SRT"*)
  printf '1\n00:00:00,000 --> 00:00:02,000\nHello from Facebook SRT.\n\n2\n00:00:02,000 --> 00:00:04,000\n<i>It works.</i>\n' > "$dir/captions.en_US.srt" ;;
*/captions.*"Rockets on Facebook VTT"*)
  printf 'WEBVTT\n\n00:00.000 --> 00:02.000 align:start\nHello from Facebook VTT.\n' > "$dir/captions.en.vtt" ;;
*/auto.*"Rockets on Facebook"*)
  printf '1\n00:00:00,000 --> 00:00:03,000\nHello from Facebook. This is its automatic transcript, with full stops. It has enough words to count as punctuated, so it is used.\n' > "$dir/auto.en_US.srt" ;;
*/auto.*"Thai on Facebook"*)
  printf '1\n00:00:00,000 --> 00:00:03,000\nสวัสดีครับ วันนี้เราจะมาพูดถึงจรวด\n' > "$dir/auto.th_TH.srt" ;;
*/captions.*"Slow on Facebook"*)
  echo part > "$dir/captions.part"
  echo "$$" > "$HOME/pids"
  exec sleep 60 ;;
*/audio.*"A slow episode"*)
  echo part > "$dir/audio.part"
  echo "$$" > "$HOME/pids"
  exec sleep 60 ;;
*/audio.*"Silent on Facebook"*)
  echo asked >> "$HOME/audio"
  printf 'pictures, and no sound' > "$dir/audio.mp4" ;;
*)
  echo asked >> "$HOME/audio"
  echo "ERROR: unable to download video data: HTTP Error 500: Internal Server Error" >&2
  exit 1 ;;
esac
"##;

/// What sd's file says of its sound, by its address, as ffprobe reads its
/// header; every look is noted in $HOME/probed.
const FFPROBE: &str = r##"#!/bin/sh
echo "$*" >> "$HOME/probed"
case "$*" in
*sd-good*) echo '{"streams":[{"sample_rate":"48000","bit_rate":"47968"}]}' ;;
*sd-poor*) echo '{"streams":[{"sample_rate":"48000","bit_rate":"20000"}]}' ;;
*) echo "https://video.example: Server returned 404 Not Found" >&2; exit 1 ;;
esac
"##;

const FB_SRT: &str = "https://www.facebook.com/reel/7106594312292453675";
const FB_SHORT: &str = "https://fb.watch/ZMabcdefg/";
const FB_SHARED: &str = "https://www.facebook.com/share/r/CaptionAlias/?mibextid=abc";
const FB_VTT: &str = "https://www.facebook.com/reel/2222222222222222";

/// A run of `transclip --print --text-only --no-copy` and `args`, piped, with
/// the speech model there already.
struct Ran {
    out: Output,
    home: TempDir,
}

fn run(args: &[&str]) -> Ran {
    let home = tempfile::tempdir().unwrap();
    let out = run_in(home.path(), args);
    Ran { out, home }
}

fn run_in(home: &Path, args: &[&str]) -> Output {
    run_with(home, &[&PIPED[..], args].concat(), common::FFMPEG)
}

/// How the runs above are piped: words only, and nothing copied.
const PIPED: [&str; 3] = ["--print", "--text-only", "--no-copy"];

/// A run of `transclip` and `args` (no more), with `ffmpeg` standing in for
/// ffmpeg.
fn run_with(home: &Path, args: &[&str], ffmpeg: &str) -> Output {
    let bin = tempfile::tempdir().unwrap();
    common::stand_in(bin.path(), "yt-dlp", YT_DLP);
    common::stand_in(bin.path(), "ffmpeg", ffmpeg);
    common::stand_in(bin.path(), "ffprobe", FFPROBE);
    let temp = tempfile::tempdir().unwrap();
    common::pretend_model(home);
    let mut command = Command::new(env!("CARGO_BIN_EXE_transclip"));
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    common::surroundings(&mut command, bin.path(), home, temp.path());
    let out = command.output().unwrap();
    assert_nothing_in(temp.path());
    out
}

/// What Transclip said on standard error, without the speech library's own
/// line on some processors.
fn said(out: &Output) -> String {
    std::str::from_utf8(&out.stderr)
        .unwrap()
        .split_inclusive('\n')
        .filter(|line| !line.starts_with("onnxruntime cpuid_info warning"))
        .collect()
}

impl Ran {
    fn stdout(&self) -> &str {
        std::str::from_utf8(&self.out.stdout).unwrap()
    }

    fn said(&self) -> String {
        said(&self.out)
    }

    fn asked(&self) -> String {
        std::fs::read_to_string(self.home.path().join("asked")).unwrap_or_default()
    }
}

/// Test Facebook SRT and WebVTT captions. Short and
/// shared links are to the same video.
#[test]
fn each_sites_own_captions_are_used_as_the_site_has_them() {
    for link in [FB_SRT, FB_SHORT, FB_SHARED] {
        let ran = run(&[link]);
        assert_eq!(ran.out.status.code(), Some(0), "{link}: {}", ran.said());
        assert_eq!(
            ran.stdout(),
            "Hello from Facebook SRT. It works.\n",
            "{link}"
        );
        assert_eq!(
            ran.said(),
            "✓ Rockets on Facebook SRT\n✓ Using the video's own captions (en_US)\n"
        );
        assert!(
            ran.asked().contains("--sub-format vtt/srt/best"),
            "{}",
            ran.asked()
        );
        assert!(!ran.asked().contains("json3"));
    }
    let ran = run(&[FB_VTT]);
    assert_eq!(ran.out.status.code(), Some(0), "{}", ran.said());
    assert_eq!(ran.stdout(), "Hello from Facebook VTT.\n");
    assert_eq!(
        ran.said(),
        "✓ Rockets on Facebook VTT\n✓ Using the video's own captions (en)\n"
    );
}

/// The link that goes with the transcript (printed, copied and saved
/// above its words) is without what Facebook adds to follow who shared it.
#[test]
fn the_link_given_with_a_transcript_is_without_facebooks_tracking() {
    for link in [FB_SHARED, FB_SHORT, FB_SRT] {
        let home = tempfile::tempdir().unwrap();
        let out = run_with(home.path(), &["--print", "--no-copy", link], common::FFMPEG);
        assert_eq!(out.status.code(), Some(0), "{link}: {}", said(&out));
        assert_eq!(
            std::str::from_utf8(&out.stdout).unwrap(),
            "Rockets on Facebook SRT\nhttps://www.facebook.com/reel/7106594312292453675\n\nHello from Facebook SRT. It works.\n",
            "{link}"
        );
    }
}

/// Facebook names its languages as places do ("en_US").
#[test]
fn another_sites_automatic_transcript_is_used_and_named() {
    let ran = run(&["https://fb.watch/aBcDeFgHiJ/"]);
    assert_eq!(ran.out.status.code(), Some(0), "{}", ran.said());
    assert!(
        ran.stdout().starts_with("Hello from Facebook."),
        "{}",
        ran.stdout()
    );
    assert_eq!(
        ran.said(),
        "✓ Rockets on Facebook\n\
         • No usable captions with the video\n\
         ✓ Using Facebook's automatic transcript\n"
    );
}

/// Facebook puts how many watched and reacted before a video's title, and the
/// Page's name after it: neither is shown, copied or kept as the title.
#[test]
fn facebooks_counts_and_page_name_are_left_off_the_title() {
    let home = tempfile::tempdir().unwrap();
    let out = run_with(
        home.path(),
        &[
            "--print",
            "--no-copy",
            "https://www.facebook.com/reel/6666666666666666",
        ],
        common::FFMPEG,
    );
    assert_eq!(out.status.code(), Some(0), "{}", said(&out));
    assert!(
        said(&out).starts_with("✓ Rockets on Facebook today\n"),
        "{}",
        said(&out)
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(
        stdout.starts_with(
            "Rockets on Facebook today\nhttps://www.facebook.com/reel/6666666666666666\n"
        ),
        "{stdout}"
    );
}

/// The fresh review of the lone-transcript change: Facebook's only automatic
/// transcript, in a language that doesn't end sentences with full stops (or
/// too short to have any), was still passed over for this Mac's model, which
/// only knows English.
#[test]
fn a_lone_automatic_transcript_in_another_language_needs_no_punctuation() {
    let ran = run(&["https://www.facebook.com/reel/5555555555555555"]);
    assert_eq!(ran.out.status.code(), Some(0), "{}", ran.said());
    assert_eq!(ran.stdout().trim(), "สวัสดีครับ วันนี้เราจะมาพูดถึงจรวด");
    assert_eq!(
        ran.said(),
        "✓ Thai on Facebook\n\
         • No usable captions with the video\n\
         ✓ Using Facebook's automatic transcript (no punctuation, but this Mac's model only does English)\n"
    );
    assert!(!ran.home.path().join("audio").exists());
}

/// No captions and no automatic transcript: it's listened to, with the
/// smallest stream that has sound in it.
#[test]
fn a_video_with_no_words_of_its_own_is_listened_to() {
    let ran = run(&["https://www.facebook.com/reel/3333333333333333"]);
    assert_eq!(ran.out.status.code(), Some(1));
    let said = ran.said();
    assert!(
        said.starts_with(
            "✓ Rockets on Facebook audio\n\
             • No usable captions with the video\n\
             • No automatic transcript either, transcribing on this Mac\n"
        ),
        "{said}"
    );
    assert!(said.contains("Couldn't download the audio"), "{said}");
    // A track of only sound that's clear enough for speech, else the larger
    // file with pictures, whose sound is the better one (see
    // `ytdlp::audio_choice`).
    let audio = ran.asked();
    let audio = audio.lines().find(|l| l.contains(" -f ba")).unwrap();
    assert!(
        audio.contains(
            "-f ba[asr>=?16000][abr>=?32]/hd/b/ba -S lang,acodec:opus,+abr:48,+res,+size"
        ),
        "{audio}"
    );
}

/// With no track of only sound, sd's own sound decides (as its file's header
/// says): sd when it's as good as a track of only sound would have to be,
/// several times smaller than hd, else hd as before. A video with such a
/// track isn't looked at.
#[test]
fn facebooks_smaller_file_is_taken_when_its_sound_is_good_enough() {
    for (reel, probed, format) in [
        ("7777777777777771", Some("sd-good"), "-f sd "),
        (
            "7777777777777772",
            Some("sd-poor"),
            "-f ba[asr>=?16000][abr>=?32]/hd/b/ba ",
        ),
        (
            "7777777777777773",
            None,
            "-f ba[asr>=?16000][abr>=?32]/hd/b/ba ",
        ),
    ] {
        let ran = run(&[&format!("https://www.facebook.com/reel/{reel}")]);
        assert_eq!(ran.out.status.code(), Some(1), "{}", ran.said());
        let asked = ran.asked();
        let audio = asked.lines().find(|l| l.contains("audio.%(ext)s")).unwrap();
        assert!(audio.contains(format), "{reel}: {audio}");
        let looked = std::fs::read_to_string(ran.home.path().join("probed")).ok();
        match probed {
            Some(sd) => assert!(
                looked
                    .unwrap()
                    .contains(&format!("https://video.example/{sd}.mp4")),
                "{reel}"
            ),
            None => assert!(looked.is_none(), "{reel}: {looked:?}"),
        }
    }
}

/// What ffmpeg 8 said on the owner's Mac (18 December 2026) of a silent
/// Facebook Reel: the file had pictures and no sound to convert.
const NO_SOUND_FFMPEG: &str = "#!/bin/sh\n\
    echo '[out#0/wav @ 0x762cc30180] Output file does not contain any stream' >&2\n\
    echo 'Error opening output file /tmp/transclip-XzpuKT/audio-16k.wav.' >&2\n\
    echo 'Error opening output files: Invalid argument' >&2\n\
    exit 1\n";

/// A video with no sound at all (some Reels are pictures and music-free
/// text) is said so plainly, not as ffmpeg's words or a bug. It's said as
/// what came, as yt-dlp could have found no sound for one that has some.
#[test]
fn a_video_with_no_sound_is_said_so() {
    let home = tempfile::tempdir().unwrap();
    let out = run_with(
        home.path(),
        &[
            &PIPED[..],
            &["https://www.facebook.com/reel/4444444444444444"],
        ]
        .concat(),
        NO_SOUND_FFMPEG,
    );
    let said = said(&out);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(
        said.ends_with("✗ No sound came with that video, so there's nothing to transcribe.\n"),
        "{said}"
    );
    assert!(!said.contains("ffmpeg"), "{said}");
    assert!(!said.contains("bug"), "{said}");
}

/// Transclip doesn't get videos from Vimeo, Dailymotion or Twitch, by
/// choice: their links are refused before yt-dlp is asked at all.
#[test]
fn links_to_vimeo_dailymotion_and_twitch_are_refused() {
    for (link, site) in [
        ("https://vimeo.com/76979871", "Vimeo"),
        ("vimeo.com/76979871", "Vimeo"),
        ("https://www.dailymotion.com/video/x8abcde", "Dailymotion"),
        ("https://dai.ly/x8abcde", "Dailymotion"),
        ("https://www.twitch.tv/videos/1234567890", "Twitch"),
        ("https://clips.twitch.tv/SomeClipName-abc123", "Twitch"),
    ] {
        let ran = run(&[link]);
        assert_eq!(ran.out.status.code(), Some(1), "{link}");
        assert_eq!(
            ran.said(),
            format!("✗ Transclip doesn't get videos from {site}.\n"),
            "{link}"
        );
        assert_eq!(ran.asked(), "", "{link}");
    }
}

/// Nor a video on one of them that another link leads to: refused once it's
/// been looked up, with nothing downloaded.
#[test]
fn another_link_to_a_refused_sites_video_is_refused_too() {
    for (link, answer) in [
        (
            "https://www.facebook.com/share/r/RedirectVimeo",
            "Transclip doesn't get videos from Vimeo.",
        ),
        (
            "https://www.facebook.com/share/r/RedirectTwitch",
            "Transclip doesn't get videos from Twitch.",
        ),
        (
            "https://www.facebook.com/share/r/RedirectInstagram",
            "Transclip currently supports YouTube and Facebook videos and Apple Podcasts episodes only.",
        ),
        (
            "https://www.facebook.com/share/r/RedirectGeneric",
            "Transclip currently supports YouTube and Facebook videos and Apple Podcasts episodes only.",
        ),
        (
            "https://www.facebook.com/share/r/RedirectAddress",
            "Transclip currently supports YouTube and Facebook videos and Apple Podcasts episodes only.",
        ),
    ] {
        let ran = run(&[link]);
        assert_eq!(ran.out.status.code(), Some(1), "{link}");
        assert_eq!(ran.said(), format!("✗ {answer}\n"), "{link}");
        assert_eq!(ran.asked().lines().count(), 1, "{}", ran.asked());
    }
}

/// In one plain line, with no word of a bug, nor of handing over your
/// browser's sign-in.
#[test]
fn a_site_that_will_not_play_a_video_is_said_plainly() {
    for (link, answer) in [
        (
            "https://www.facebook.com/share/r/SignIn",
            "Facebook only shows that video to people who are signed in, and Transclip doesn't sign in.",
        ),
        (
            "https://www.facebook.com/share/r/Removed",
            "That video has been removed, or isn't there.",
        ),
        // Deleted, private, or for signed-in people only: Facebook says the
        // same, and yt-dlp asks for a bug report, but it isn't one.
        (
            "https://www.facebook.com/share/r/AgeGate",
            "Facebook only shows that video to signed-in adults, and Transclip doesn't sign in.",
        ),
        (
            "https://www.facebook.com/share/r/NotShown",
            "Facebook didn't show a video at that link. It may have been deleted or made private, or need signing in, which Transclip doesn't do.",
        ),
        (
            "https://www.facebook.com/share/r/Unsupported",
            "Transclip can't find a video at that link.",
        ),
        (
            "https://www.facebook.com/share/r/Playlist",
            "That link is a playlist. Give me a link to a single video.",
        ),
        (
            "https://www.facebook.com/live/1",
            "That's a live stream. Try again once it has finished.",
        ),
    ] {
        let ran = run(&[link]);
        assert_eq!(ran.out.status.code(), Some(1), "{link}");
        assert_eq!(ran.said(), format!("✗ {answer}\n"), "{link}");
        assert_eq!(ran.stdout(), "");
    }
}

/// Facebook showing no video is also what a yt-dlp gets that's too old for
/// how Facebook's pages are now, so with one more than a week old, the
/// plain answer comes with the advice to update it.
#[test]
fn facebook_showing_no_video_to_an_old_yt_dlp_says_to_update_it() {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("version"), "2026.01.01\n").unwrap();
    let out = run_in(home.path(), &["https://www.facebook.com/share/r/NotShown"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        said(&out),
        "✗ Facebook didn't show a video at that link. It may have been deleted or made private, or need signing in, which Transclip doesn't do.\n  \
         Your yt-dlp is from 1 Jan 2026, and Facebook changes often. Try updating it: yt-dlp -U\n"
    );
}

/// What isn't a link isn't handed to yt-dlp to read as it likes.
#[test]
fn only_links_are_handed_to_yt_dlp() {
    for given in ["ytsearch:bridges", "file:///etc/passwd", "bridges"] {
        let ran = run(&[given]);
        assert_eq!(ran.out.status.code(), Some(1), "{given}");
        assert_eq!(
            ran.said(),
            "✗ There's no link to a video or podcast episode in that. Paste a link to one.\n",
            "{given}"
        );
        assert_eq!(ran.asked(), "", "{given}");
    }
    // A link to a site Transclip names, written without "https://", is one.
    let ran = run(&["facebook.com/reel/2222222222222222"]);
    assert_eq!(ran.out.status.code(), Some(0), "{}", ran.said());
    assert!(
        ran.asked()
            .contains("-- https://facebook.com/reel/2222222222222222"),
        "{}",
        ran.asked()
    );
}

/// The report leaves out another site's video id and link as it does
/// YouTube's.
#[test]
fn the_report_leaves_out_another_sites_video() {
    let ran = run(&["https://www.facebook.com/reel/999999999999"]);
    assert_eq!(ran.out.status.code(), Some(1));
    assert!(
        ran.said()
            .contains("[facebook] 999999999999: Unable to extract")
    );
    let report = run_in(ran.home.path(), &["--report"]);
    let report = String::from_utf8(report.stdout).unwrap();
    assert!(
        report.contains("[facebook] (id): Unable to extract"),
        "{report}"
    );
    assert!(report.contains("from (link) ((link));"), "{report}");
    assert!(!report.contains("999999999999"), "{report}");
    assert!(!report.to_lowercase().contains("facebook.com"), "{report}");
}

/// Kept in History by yt-dlp's name for it, however it's linked to, and by
/// the address yt-dlp gives, apart from any other site's.
#[test]
fn history_knows_each_video_by_what_yt_dlp_calls_it() {
    let mut run = Run::new();
    common::stand_in(run.bin.path(), "yt-dlp", YT_DLP);
    run.begin(&[], &[]);
    run.welcome("1");
    run.send(ESC);
    run.ends();
    for link in [FB_SHORT, FB_SHARED, FB_VTT] {
        let out = run_in(run.home.path(), &[link]);
        assert_eq!(out.status.code(), Some(0), "{link}: {}", said(&out));
        // What's written for scripts says nothing of it.
        assert!(!said(&out).contains("istory"), "{}", said(&out));
    }
    let db = Connection::open(history(&run)).unwrap();
    let mut rows = db
        .prepare("SELECT video_id, link FROM transcripts ORDER BY id")
        .unwrap();
    let rows: Vec<(String, String)> = rows
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let fb_srt = (
        "facebook 7106594312292453675".to_string(),
        FB_SRT.to_string(),
    );
    let fb_vtt = ("facebook 2222222222222222".to_string(), FB_VTT.to_string());
    assert_eq!(rows, [fb_srt.clone(), fb_srt, fb_vtt]);

    // Recent has each video once, with where it's from: Facebook's f.
    run.begin(&[], &[]);
    run.shows("f Rockets on Facebook VTT");
    run.shows("f Rockets on Facebook SRT");
    let now = common::screen(&run.written).join("\n");
    assert_eq!(now.matches("Rockets on Facebook SRT").count(), 1, "{now}");
}

/// What the CaptionAlias share link's lookup gives as the video's address.
const TRACKED: &str = "https://www.facebook.com/reel/7106594312292453675?mibextid=abc&rdid=AbCdEfGhIjKlMnOp&share_url=https%3A%2F%2Fwww.facebook.com%2Fshare%2Fr%2FCaptionAlias%2F%3Fmibextid%3Dabc";

/// History with one copy kept as 0.3 kept a video from another site: by its
/// address as yt-dlp gave it, tracking and all.
fn kept_by_0_3(run: &mut Run) -> Connection {
    run.begin(&[], &[]);
    run.welcome("1");
    run.send(ESC);
    run.ends();
    let db = Connection::open(history(run)).unwrap();
    db.execute(
        "INSERT INTO transcripts (video_id, link, title, transcribed_at, source, model,
                                  words, transclip_version, body)
         VALUES (?1, ?1, 'Rockets on Facebook SRT', '2026-11-30T12:00:00Z',
                 'this_computer', 'parakeet-unified-en-0.6b-int8', 2, '0.3.0', ?2)",
        [TRACKED, r#"[{"para":{"start":0.0,"text":"Old words."}}]"#],
    )
    .unwrap();
    db
}

/// A new copy of a video 0.3 kept under its tracked address goes under that
/// address still, so the two stay one video in History, while the link kept
/// with it is clean.
#[test]
fn a_video_kept_by_its_tracked_address_stays_one_video() {
    let mut run = Run::new();
    common::stand_in(run.bin.path(), "yt-dlp", YT_DLP);
    let db = kept_by_0_3(&mut run);
    let out = run_in(run.home.path(), &[FB_SHARED]);
    assert_eq!(out.status.code(), Some(0), "{}", said(&out));
    let mut rows = db
        .prepare("SELECT video_id, link FROM transcripts ORDER BY id")
        .unwrap();
    let rows: Vec<(String, String)> = rows
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(
        rows,
        [
            (TRACKED.to_string(), TRACKED.to_string()),
            (TRACKED.to_string(), FB_SRT.to_string())
        ]
    );
}

/// And it's known as one you have, looked up by the address as yt-dlp gave
/// it: you're asked, and the saved copy opens, with no more asking.
#[test]
fn a_video_kept_by_its_tracked_address_is_one_you_have() {
    let mut run = Run::new();
    common::stand_in(run.bin.path(), "yt-dlp", YT_DLP);
    kept_by_0_3(&mut run);
    run.begin(&[], &[FB_SHARED]);
    run.shows("You already have this one:");
    run.send("1");
    run.shows("From your history: ");
    run.shows("Old words.");
    run.send("q");
    assert_eq!(run.ends().0, Some(0));
    assert_eq!(run.lookups(), 1);
    run.nothing_left(&[]);
}

/// Where it's kept, on either system these run on.
fn history(run: &Run) -> std::path::PathBuf {
    let home = run.home.path();
    let folder = if cfg!(target_os = "macos") {
        home.join("Library/Application Support/transclip")
    } else {
        home.join("transclip")
    };
    folder.join("transclip.db")
}

impl Run {
    /// How many times a site has been asked about a video.
    fn lookups(&self) -> usize {
        self.asked().lines().filter(|l| l.contains(" -J ")).count()
    }
}

/// On the home screen: the site is named while it's worked on and once it's
/// done. Pasting a video you have, however it's linked to, asks once it's
/// been looked up, and that lookup is all the asking there is.
#[test]
fn a_video_you_have_on_another_site_is_asked_about_once_looked_up() {
    let mut run = Run::new();
    common::stand_in(run.bin.path(), "yt-dlp", YT_DLP);
    run.begin(&[], &[]);
    run.welcome("1");
    run.go(FB_SHORT);
    run.shows("Facebook · nasa · 0:30");
    run.shows("Facebook's automatic transcript");
    run.shows("Hello from Facebook SRT. It works.");
    run.shows("Esc  Back");
    run.send(ESC);
    run.home_again();
    run.shows("f Rockets on Facebook SRT");
    assert_eq!(run.lookups(), 1);

    run.go(FB_SHARED);
    run.shows("You already have this one:");
    run.shows("3  Again, Facebook's automatic transcript");
    run.shows("fetched from Facebook");
    assert_eq!(run.lookups(), 2);
    // Again, the video's own captions: the lookup is used again.
    run.send("4");
    run.shows("Hello from Facebook SRT. It works.");
    run.shows("Esc  Back");
    assert_eq!(run.lookups(), 2);
    run.send(ESC);
    run.shows("All 2 transcripts in History");
    let now = common::screen(&run.written).join("\n");
    assert_eq!(now.matches("Rockets on Facebook SRT").count(), 1, "{now}");

    // 1 opens the saved one, with no more asking.
    run.go(FB_SRT);
    run.shows("You already have 2 of this one:");
    run.send(ENTER);
    run.shows("From your history: ");
    assert_eq!(run.lookups(), 3);
    run.send("q");
    assert_eq!(run.ends().0, Some(0));
    run.nothing_left(&[]);
}

/// `transclip <link>` asks too, once the video has been looked up, and the
/// lookup is all the asking there is.
#[test]
fn a_link_on_the_command_line_to_one_you_have_asks_once_looked_up() {
    let mut run = Run::new();
    common::stand_in(run.bin.path(), "yt-dlp", YT_DLP);
    run.begin(&[], &[]);
    run.welcome("1");
    run.send(ESC);
    run.ends();
    run.begin(&[], &[FB_SRT]);
    run.shows("Hello from Facebook SRT. It works.");
    run.send("q");
    assert_eq!(run.ends().0, Some(0));
    assert_eq!(run.lookups(), 1);
    run.begin(&[], &[FB_SHORT]);
    run.shows("You already have this one:");
    assert_eq!(run.lookups(), 2);
    run.send("1");
    run.shows("From your history: ");
    run.send("q");
    assert_eq!(run.ends().0, Some(0));
    assert_eq!(run.lookups(), 2);
    run.nothing_left(&[]);
}

/// q while it's looked up first stops everything, as it does once the work
/// has begun.
#[test]
fn q_while_another_sites_video_is_looked_up_stops_everything() {
    let mut run = Run::new();
    common::stand_in(run.bin.path(), "yt-dlp", YT_DLP);
    run.begin(&[], &[]);
    run.welcome("1");
    run.go("https://www.facebook.com/share/r/slowlookup/");
    let pids = run.pids();
    run.shows("Looking up the video");
    run.send("q");
    let (code, written) = run.ends();
    assert_eq!(code, Some(130));
    common::run::restored(&written);
    run.nothing_left(&pids);
    let after = &written[written.rfind("\x1b[?1049l").unwrap()..];
    assert!(after.contains("Stopped."), "{after:?}");
}

/// Esc while another site's video is worked on: nothing is kept, and nothing
/// is left running or behind.
#[test]
fn esc_stops_another_sites_video() {
    let mut run = Run::new();
    common::stand_in(run.bin.path(), "yt-dlp", YT_DLP);
    run.begin(&[], &[]);
    run.welcome("2");
    run.go("https://www.facebook.com/reel/7000000000000000001");
    let pids = run.started();
    run.send(ESC);
    run.shows("Stopped. Nothing was kept from that video.");
    run.nothing_left(&pids);
    run.send(ESC);
    assert_eq!(run.ends().0, Some(0));
}

/// The same while it's looked up, before it can be told whether it's had.
#[test]
fn esc_stops_another_sites_video_while_it_is_looked_up() {
    let mut run = Run::new();
    common::stand_in(run.bin.path(), "yt-dlp", YT_DLP);
    run.begin(&[], &[]);
    run.welcome("1");
    run.go("https://www.facebook.com/share/r/slowlookup/");
    let pids = run.pids();
    run.shows("Looking up the video");
    run.send(ESC);
    run.shows("Stopped. Nothing was kept from that video.");
    run.nothing_left(&pids);
    run.send(ESC);
    assert_eq!(run.ends().0, Some(0));
}

/// Only YouTube, Facebook and Apple Podcasts are enabled.
#[test]
fn unsupported_sites_never_reach_the_downloader() {
    for link in [
        "https://www.instagram.com/reel/abc/",
        "https://www.tiktok.com/@nasa/video/2",
        "https://x.com/NASA/status/2",
        "https://redd.it/abc123",
        "https://example.com/video.mp4",
        "https://facebook.com.example.org/reel/123",
        "https://facebook.com@example.org/reel/123",
    ] {
        let ran = run(&[link]);
        assert_eq!(ran.out.status.code(), Some(1), "{link}: {}", ran.said());
        assert_eq!(ran.asked(), "", "{link}: {}", ran.asked());
        assert!(
            ran.said().contains("YouTube and Facebook"),
            "{link}: {}",
            ran.said()
        );
    }
}

const EPISODE: &str = "https://podcasts.apple.com/us/podcast/x/id1135137367?i=1000482637777";

/// Apple Podcasts gives only the sound. With no transcript of the podcast's
/// own to be had (nothing here answers for it), it's listened to, with no word
/// of captions there never are. That's so with -t as well.
#[test]
fn an_apple_podcasts_episode_is_listened_to() {
    let looked = "! Publisher's transcript: couldn't check. The podcast's feed couldn't be read, so there may still be one.\n";
    for (args, looked) in [(&[EPISODE][..], looked), (&["-t", EPISODE], "")] {
        let ran = run(args);
        assert_eq!(ran.out.status.code(), Some(1));
        let said = ran.said();
        assert!(
            said.starts_with(&format!(
                "✓ 207 - Whitney Webb Returns\n{looked}\
                 ! Apple Podcasts doesn't say what language this episode is in. The speech model on this Mac only understands English, so if the episode isn't in English the transcript won't make sense\n"
            )),
            "{said}"
        );
        assert!(said.contains("Couldn't download the audio"), "{said}");
        let asked = ran.asked();
        assert!(asked.contains("-f ba/b "), "{asked}");
        assert!(!asked.contains("-subs"), "{asked}");
    }
}

#[test]
fn a_show_or_an_episode_with_no_sound_to_be_had_is_said_plainly() {
    let show = "https://podcasts.apple.com/us/podcast/the-tim-dillon-show/id1135137367";
    let ran = run(&[show]);
    assert_eq!(ran.out.status.code(), Some(1));
    assert_eq!(
        ran.said(),
        "✗ That's a whole show, not an episode. Open an episode and share that.\n"
    );
    assert_eq!(ran.asked(), "");

    let ran = run(&["https://podcasts.apple.com/us/podcast/x/id1?i=1000000000003"]);
    assert_eq!(ran.out.status.code(), Some(1));
    assert_eq!(
        ran.said(),
        "✗ Apple Podcasts didn't give the sound of that episode. It may be for subscribers only.\n"
    );
}

/// On screen it's an episode, from its show, with the two places its words can
/// come from; and stopping it says so.
#[test]
fn an_episode_on_screen_is_called_one() {
    let mut run = Run::new();
    common::stand_in(run.bin.path(), "yt-dlp", YT_DLP);
    run.begin(&[], &[]);
    run.welcome("2");
    run.go("https://podcasts.apple.com/us/podcast/x/id1?i=1000000000002");
    let pids = run.pids();
    run.shows("Apple Podcasts · The Tim Dillon Show · 1:29:29");
    run.until("its two places", |_, now| {
        now.contains(" EPISODE ")
            && now.contains("1 ✗ The publisher's transcript")
            && now.contains("2 ")
            && now.contains(" Transcribing locally with Parakeet")
    });
    let now = common::screen(&run.written).join("\n");
    assert!(!now.contains("captions"), "{now}");
    assert!(!now.contains("automatic transcript"), "{now}");
    run.send(ESC);
    run.shows("Stopped. Nothing was kept from that episode.");
    run.nothing_left(&pids);
    run.send(ESC);
    assert_eq!(run.ends().0, Some(0));
}

/// One you have is known whichever country's link it's shared with. An older
/// Transclip made it, which never looked for the podcast's own transcript.
#[test]
fn an_episode_you_have_is_known_from_any_link_to_it() {
    let mut run = Run::new();
    common::stand_in(run.bin.path(), "yt-dlp", YT_DLP);
    run.begin(&[], &[]);
    run.welcome("1");
    run.send(ESC);
    run.ends();
    let db = Connection::open(history(&run)).unwrap();
    db.execute(
        "INSERT INTO transcripts (video_id, link, title, transcribed_at, source, model,
                                  words, transclip_version, body)
         VALUES ('applepodcasts 1000482637777', ?1, '207 - Whitney Webb Returns',
                 '2026-11-30T12:00:00Z', 'this_computer', 'parakeet-unified-en-0.6b-int8',
                 2, '0.5.0', ?2)",
        [EPISODE, r#"[{"para":{"start":0.0,"text":"Old words."}}]"#],
    )
    .unwrap();
    run.begin(&[], &[]);
    run.shows("♪ 207 - Whitney Webb Returns");
    run.go("https://podcasts.apple.com/gb/podcast/id1135137367?i=1000482637777&t=9");
    run.shows("You already have this one:");
    run.shows("2  Again, locally with Parakeet");
    run.shows("3  Again, the publisher's transcript");
    let now = common::screen(&run.written).join("\n");
    assert!(!now.contains("captions"), "{now}");
    assert!(!now.contains("none before"), "{now}");
    run.send("1");
    run.shows("Old words.");
    let now = common::screen(&run.written).join("\n");
    assert!(now.contains(" EPISODE "), "{now}");
    run.send("q");
    assert_eq!(run.ends().0, Some(0));
}

/// An episode of a podcast that has video, by the last figure of its id
/// (see `YT_DLP`).
fn with_video(figure: u8) -> String {
    format!("https://podcasts.apple.com/us/podcast/x/id1135137367?i=200000000000{figure}")
}

/// How often the audio was asked for, and the streams it was asked for from.
fn streams(home: &Path) -> (usize, String) {
    let read = |file| std::fs::read_to_string(home.join(file)).unwrap_or_default();
    (read("audio").lines().count(), read("streams"))
}

/// A stream's code, which is nobody else's business.
fn assert_no_code(ran: &Ran) {
    for (place, text) in [
        ("on screen", ran.said()),
        ("yt-dlp's arguments", ran.asked()),
        ("printed", ran.stdout().to_string()),
    ] {
        assert!(!text.contains("SECRETCODE"), "{place}: {text}");
    }
    // What the last error leaves for --report, on a Mac and on Linux. (A run
    // that failed has one.)
    let kept: String = ["Library/Caches", ""]
        .iter()
        .map(|cache| ran.home.path().join(cache).join("transclip/last-error"))
        .filter_map(|file| std::fs::read_to_string(file).ok())
        .collect();
    assert!(!kept.is_empty(), "no last-error");
    assert!(!kept.contains("SECRETCODE"), "last-error: {kept}");
    assert!(!kept.contains("https://"), "last-error: {kept}");
}

/// For an episode that has video, Apple Podcasts gives the address of a list
/// of the versions there are. yt-dlp is given that to read, not told it's the
/// sound itself (0.6.0 saved the lists as if they were the sound, and ffmpeg
/// wouldn't have them). That's so with -t as well.
#[test]
fn an_episode_with_video_is_listened_to_from_its_stream() {
    for args in [&[&with_video(1)[..]][..], &["-t", &with_video(1)]] {
        let ran = run(args);
        let said = ran.said();
        // As far as the tests' ffmpeg, so the sound was saved.
        assert!(said.contains("converts nothing"), "{said}");
        let (times, stream) = streams(ran.home.path());
        assert_eq!(times, 1);
        assert_eq!(
            stream.trim_end(),
            "https://stream.example/whole/master.m3u8?token=SECRETCODE"
        );
        let asked = ran.asked();
        let audio = asked
            .lines()
            .find(|l| l.contains("audio.%(ext)s"))
            .unwrap_or_else(|| panic!("no sound asked for: {asked}"));
        assert!(!audio.contains("--load-info-json"), "{audio}");
        assert!(
            audio.contains("--abort-on-unavailable-fragments"),
            "{audio}"
        );
        // Whatever the owner's own yt-dlp settings are, its count of the
        // pieces has to be there to read.
        assert!(
            audio.contains("--progress --progress-delta 0 --downloader m3u8:native "),
            "{audio}"
        );
        // Only sound, whatever there is with pictures, and in English if it's
        // dubbed: the speech model knows nothing else.
        assert!(
            audio.contains("-f ba[language^=?en]/ba/b[vcodec=?none][height<=?0][tbr<=?0] "),
            "{audio}"
        );
        assert_no_code(&ran);
    }
}

/// yt-dlp would take a stream Apple keeps for a show's subscribers, so it's
/// refused before then.
#[test]
fn an_episode_for_subscribers_is_never_asked_for() {
    for args in [&[&with_video(8)[..]][..], &["-t", &with_video(8)]] {
        let ran = run(args);
        assert_eq!(ran.out.status.code(), Some(1));
        assert_eq!(
            ran.said(),
            "✗ Apple Podcasts didn't give the sound of that episode. It may be for subscribers only.\n"
        );
        assert_eq!(streams(ran.home.path()).0, 0);
        assert_no_code(&ran);
    }
}

/// Without every piece of it, the sound would have a gap that nothing says is
/// there, so there's no transcript.
#[test]
fn a_piece_of_an_episode_that_never_comes_is_said() {
    let ran = run(&[&with_video(2)]);
    assert_eq!(ran.out.status.code(), Some(1));
    let said = ran.said();
    assert!(
        said.ends_with(
            "✗ Part of that episode's sound couldn't be downloaded (HTTP Error 404), so it wasn't transcribed. Try again later.\n"
        ),
        "{said}"
    );
    assert_eq!(streams(ran.home.path()).0, 1);
    assert_no_code(&ran);
}

/// A download refused once is tried again, from the stream and not from the
/// episode's page, which would only give the list again.
#[test]
fn a_stream_refused_once_is_tried_again() {
    let ran = run(&[&with_video(3)]);
    let said = ran.said();
    assert!(
        said.contains("refused the download, trying once more"),
        "{said}"
    );
    assert!(said.contains("converts nothing"), "{said}");
    let (times, asked) = streams(ran.home.path());
    assert_eq!(times, 2);
    assert_eq!(asked.matches("/refused-once/").count(), 2, "{asked}");
    assert_no_code(&ran);
}

/// Its address can be what has expired, by the time a first run has the speech
/// model, so the episode is looked up again.
#[test]
fn a_stream_refused_is_looked_up_again() {
    let ran = run(&[&with_video(9)]);
    let said = ran.said();
    assert!(said.contains("converts nothing"), "{said}");
    let (times, asked) = streams(ran.home.path());
    assert_eq!(times, 2);
    let (first, then) = asked.trim_end().split_once("SECRETCODE").unwrap();
    assert!(first.contains("/expired/"), "{asked}");
    assert!(then.contains("/whole/"), "{asked}");
    let lookups = ran.asked().lines().filter(|l| l.contains(" -J ")).count();
    assert_eq!(lookups, 2);
    assert_no_code(&ran);
}

/// yt-dlp leaves some streams to ffmpeg, which says nothing of a piece it goes
/// past. So sound that isn't known to be whole isn't used.
#[test]
fn a_stream_whose_pieces_were_not_counted_is_not_used() {
    let ran = run(&[&with_video(0)]);
    assert_eq!(ran.out.status.code(), Some(1));
    let said = ran.said();
    assert!(
        said.contains(
            "✗ Couldn't download the audio: yt-dlp didn't say that every piece of it came\n"
        ),
        "{said}"
    );
    assert_no_code(&ran);
}

/// A stream's address can have a code in it that lets anyone listen, and
/// yt-dlp repeats addresses in what it says.
#[test]
fn a_streams_address_is_not_repeated() {
    let ran = run(&[&with_video(4)]);
    assert_eq!(ran.out.status.code(), Some(1));
    let said = ran.said();
    assert!(
        said.contains(
            "Couldn't download the audio: Something else first / Unable to download webpage"
        ),
        "{said}"
    );
    assert!(said.contains("stream.example"), "{said}");
    assert_no_code(&ran);
}

/// So can what's said when the episode is looked up.
#[test]
fn a_streams_address_is_not_repeated_from_a_lookup() {
    let ran = run(&["https://podcasts.apple.com/us/podcast/x/id1135137367?i=3000000000001"]);
    assert_eq!(ran.out.status.code(), Some(1));
    let said = ran.said();
    assert!(said.contains("yt-dlp couldn't read that link"), "{said}");
    assert!(said.contains("'https://stream.example/…'"), "{said}");
    assert_no_code(&ran);
}

/// A web page where the stream should be isn't a link that has no video: the
/// link was fine.
#[test]
fn a_page_in_a_streams_place_does_not_blame_the_link() {
    let ran = run(&["https://podcasts.apple.com/us/podcast/x/id1135137367?i=3000000000002"]);
    assert_eq!(ran.out.status.code(), Some(1));
    let said = ran.said();
    assert!(
        said.contains("✗ Couldn't download the audio: Unsupported URL: https://stream.example/…\n"),
        "{said}"
    );
    assert_no_code(&ran);
}

/// Transclip doesn't download the pictures to get at the sound.
#[test]
fn a_stream_with_no_sound_of_its_own_is_said_so() {
    let ran = run(&[&with_video(5)]);
    assert_eq!(ran.out.status.code(), Some(1));
    let said = ran.said();
    assert!(
        said.ends_with(
            "✗ That podcast doesn't give the episode's sound on its own, and Transclip doesn't download video.\n"
        ),
        "{said}"
    );
    assert_no_code(&ran);
}

/// A list of a stream's pieces isn't sound, whatever it was saved as. ffmpeg
/// would open the addresses in it, and repeat them.
#[test]
fn a_list_of_pieces_is_never_given_to_ffmpeg() {
    let ran = run(&[&with_video(6)]);
    assert_eq!(ran.out.status.code(), Some(1));
    let said = ran.said();
    assert!(
        said.contains("✗ Couldn't download the audio: a list of its pieces came, not the sound\n"),
        "{said}"
    );
    assert!(!said.contains("ffmpeg"), "{said}");
    assert_no_code(&ran);
}

/// Nor is an address that ffmpeg found in a file, as it did in 0.6.0.
#[test]
fn an_address_ffmpeg_repeats_is_cut_to_its_site() {
    let home = tempfile::tempdir().unwrap();
    let out = run_with(
        home.path(),
        &[&PIPED[..], &[&with_video(1)]].concat(),
        "#!/bin/sh\n\
         echo \"[in#0 @ 0x789ac14000] Error when loading first segment 'https://stream.example/0.mp4?p=SECRETCODE'\" >&2\n\
         exit 1\n",
    );
    let ran = Ran { out, home };
    let said = ran.said();
    assert!(
        said.contains("Error when loading first segment 'https://stream.example/…'\n"),
        "{said}"
    );
    assert_no_code(&ran);
}

/// Stopping one part way leaves nothing running and nothing behind.
#[test]
fn an_episode_with_video_can_be_stopped() {
    let mut run = Run::new();
    common::stand_in(run.bin.path(), "yt-dlp", YT_DLP);
    // Or it's the speech model's download that would be stopped.
    common::pretend_model(run.home.path());
    run.begin(&[], &[]);
    run.welcome("2");
    run.go(&with_video(7));
    let pids = run.pids();
    assert!(streams(run.home.path()).1.contains("/slow/"));
    run.shows("Apple Podcasts · A show with video · 1:00");
    run.send(ESC);
    run.shows("Stopped. Nothing was kept from that episode.");
    run.nothing_left(&pids);
    run.send(ESC);
    assert_eq!(run.ends().0, Some(0));
}
