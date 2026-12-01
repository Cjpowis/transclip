#!/bin/bash
#
# Transclip installer        https://github.com/Cjpowis/transclip
#
# What it does, in this order:
#   1. Checks this is a Mac that Transclip runs on.
#   2. Looks for Homebrew, the tool that installs Transclip. If it's missing,
#      asks you first, then runs Homebrew's own official installer.
#   3. Makes sure Terminal can find Homebrew.
#   4. Tells you if your other Homebrew apps have updates, and asks.
#   5. Installs Transclip.
#   6. Tells you what to type next, and offers a new Terminal window if you
#      need one.
#
# What it never does: ask for your password itself (only Homebrew's installer
# does that), or change anything without asking. It sends nothing anywhere
# itself. Homebrew keeps its own anonymous usage statistics, which you can
# turn off with:  brew analytics off
#
# To rehearse it without changing anything:   bash install.sh --practice

set -u

# Where Homebrew lives on a Mac with Apple Silicon, and where your answers are
# read from. (The tests point these somewhere harmless.)
PREFIX="${TRANSCLIP_BREW_PREFIX:-/opt/homebrew}"
BREW="$PREFIX/bin/brew"
TTY="${TRANSCLIP_TTY:-/dev/tty}"
HOMEBREW_INSTALLER="https://raw.githubusercontent.com/Homebrew/install/HEAD/install.sh"
PRACTICE=0   # 1 = go through the motions, change nothing
CAN_ASK=0    # 1 = there is a Terminal to ask questions in
NEW_WINDOW=0 # 1 = this window can't find Homebrew's programs; a new one can

# Everything from here to the last line is one block, so that a download which
# stops partway runs nothing at all.
{

# ---------- saying things

if [ -t 1 ] && [ -z "${NO_COLOR:-}" ]; then
  GREEN=$'\033[32m' AMBER=$'\033[33m' RED=$'\033[31m' BOLD=$'\033[1m' PLAIN=$'\033[0m'
else
  GREEN="" AMBER="" RED="" BOLD="" PLAIN=""
fi
say() { printf '%s\n' "$*"; }
done_() { printf '%s✓%s %s\n' "$GREEN" "$PLAIN" "$*"; }
note() { printf '%s!%s %s\n' "$AMBER" "$PLAIN" "$*"; }
stop() {
  printf '%s✗%s %s\n' "$RED" "$PLAIN" "$*" >&2
  exit 1
}

# ask "Question?" Y   (or N): Y or N is what pressing Return means.
# Succeeds if the answer is yes. With no Terminal to ask in, the answer is
# always no: nothing is changed without a real yes.
ask() {
  local reply="" hint="[y/N]"
  [ "$2" = Y ] && hint="[Y/n]"
  [ "$CAN_ASK" = 1 ] || return 1
  printf '%s?%s %s %s ' "$AMBER" "$PLAIN" "$1" "$hint"
  read -r reply <&3 || reply=""
  [ -t 3 ] || printf '\n'
  case "$reply" in
    [Yy]*) return 0 ;;
    [Nn]*) return 1 ;;
    *) [ "$2" = Y ] ;;
  esac
}

# ---------- 1. is this a Mac that Transclip runs on?

check_mac() {
  [ "$(uname -s)" = Darwin ] || stop "Transclip only runs on a Mac for now."
  [ "$(id -u)" != 0 ] || stop "Please run this as yourself, without sudo."
  [ "$(sysctl -n hw.optional.arm64 2> /dev/null)" = 1 ] ||
    stop "Transclip needs a Mac with Apple Silicon (M1 or later). This Mac has an Intel chip."
  # Terminal can be set to pretend to be an Intel Mac, which sends Homebrew
  # to the wrong place.
  if [ "$(sysctl -n sysctl.proc_translated 2> /dev/null)" = 1 ]; then
    stop "Terminal is running under Rosetta. In Finder, open Applications, then Utilities, click Terminal once, press ⌘I, untick \"Open using Rosetta\", then quit Terminal, open it again and run this again."
  fi

  local version major minor
  version="$(sw_vers -productVersion)"
  major="${version%%.*}"
  minor="$(printf '%s' "$version" | cut -s -d. -f2)"
  case "$major${minor:-0}" in
    "" | *[!0-9]*) stop "Couldn't read this Mac's macOS version ($version)." ;;
  esac
  if [ "$major" -lt 13 ] || { [ "$major" -eq 13 ] && [ "${minor:-0}" -lt 4 ]; }; then
    stop "Transclip needs macOS 13.4 (Ventura) or newer. This Mac has macOS $version."
  fi
  done_ "A Mac with Apple Silicon, macOS $version"
}

# ---------- 2. Homebrew

get_homebrew() {
  if [ -x "$BREW" ]; then
    return 0
  fi
  note "Homebrew isn't installed yet. Transclip is installed with it."
  say "  Homebrew's own installer will ask for your Mac password (nothing shows"
  say "  as you type) and can take a few minutes. One line is then added to your"
  say "  Terminal's start-up file so that Terminal can find Homebrew."
  [ "$CAN_ASK" = 1 ] ||
    stop "This installer needs to ask you a question. Open Terminal and run it there."
  if ! ask "Install Homebrew now?" Y; then
    say "Nothing was changed. Run this again whenever you're ready."
    exit 0
  fi
  if [ "$PRACTICE" = 1 ]; then
    say "  (practice) would run Homebrew's installer from $HOMEBREW_INSTALLER"
    FRESH_HOMEBREW=1
    return 0
  fi
  local installer
  installer="$(curl -fsSL "$HOMEBREW_INSTALLER")" || installer=""
  [ -n "$installer" ] ||
    stop "Couldn't download Homebrew's installer. Check your internet connection and try again."
  # Homebrew's installer talks to you directly, so it gets the Terminal.
  /bin/bash -c "$installer" < "$TTY" ||
    stop "Homebrew's installer didn't finish. Its message is above. Nothing else was changed."
  [ -x "$BREW" ] || stop "Homebrew's installer finished, but Homebrew isn't at $PREFIX."
  FRESH_HOMEBREW=1
  say "  Homebrew keeps anonymous usage statistics. To turn that off: brew analytics off"
}

# ---------- 3. can Terminal find Homebrew?

# The file your kind of Terminal reads when a window opens.
profile_file() {
  case "${SHELL:-/bin/zsh}" in
    */zsh) printf '%s' "${ZDOTDIR:-$HOME}/.zprofile" ;;
    */bash) printf '%s' "$HOME/.bash_profile" ;;
  esac
}

# Homebrew's installer ends by asking you to paste some lines. Once the line
# is in place, say so, so that nobody adds it twice.
next_steps_done() {
  [ "$FRESH_HOMEBREW" = 1 ] &&
    say "  Homebrew's \"Next steps\" above are already done for you: there's nothing to paste."
  return 0
}

set_up_terminal() {
  case ":$PATH:" in
    *":$PREFIX/bin:"*) return 0 ;; # Terminal already finds it
  esac
  NEW_WINDOW=1
  local file line
  file="$(profile_file)"
  line="eval \"\$($BREW shellenv)\""

  if [ -n "$file" ] && grep -qF "$BREW shellenv" "$file" 2> /dev/null; then
    next_steps_done # the line is already there; only this window is behind
  elif [ -z "$file" ]; then
    NEW_WINDOW=2
    note "Terminal can't find Homebrew yet. Add this line to your shell's start-up file:"
    say "    $line"
  elif [ "$FRESH_HOMEBREW" = 1 ] || {
    note "Homebrew is installed, but Terminal can't find it."
    ask "Add one line to $file so that it can?" Y
  }; then
    if [ "$PRACTICE" = 1 ]; then
      say "  (practice) would add this line to $file: $line"
    else
      printf '\n# Homebrew (added by the Transclip installer)\n%s\n' "$line" >> "$file" ||
        stop "Couldn't write to $file."
      next_steps_done
    fi
  else
    NEW_WINDOW=2
  fi
  # For the rest of this run, find Homebrew's programs directly.
  [ -x "$BREW" ] && eval "$("$BREW" shellenv)"
  return 0
}

# ---------- 4. other updates

offer_updates() {
  # Not after a brand-new Homebrew: there is nothing else to update.
  [ "$FRESH_HOMEBREW" = 0 ] && [ -x "$BREW" ] || return 0
  local count
  # Only looks; HOMEBREW_NO_AUTO_UPDATE stops this step changing anything.
  count="$(HOMEBREW_NO_AUTO_UPDATE=1 "$BREW" outdated --quiet 2> /dev/null | grep -vc 'transclip$')"
  case "$count" in "" | 0 | *[!0-9]*) return 0 ;; esac
  local what="$count of your other Homebrew apps have updates."
  [ "$count" = 1 ] && what="1 of your other Homebrew apps has an update."
  if ask "$what Update first? (Transclip doesn't need it.)" N; then
    if [ "$PRACTICE" = 1 ]; then
      say "  (practice) would run: brew upgrade"
    else
      "$BREW" upgrade || note "Some updates didn't finish. Carrying on with Transclip."
    fi
  fi
}

# ---------- 5. Transclip

install_transclip() {
  say "${BOLD}Installing Transclip and what it uses:${PLAIN} yt-dlp, ffmpeg and NVIDIA's speech model (about 650 MB)."
  [ "$FRESH_HOMEBREW" = 0 ] && say "  If your yt-dlp or ffmpeg are out of date, Homebrew updates them too."
  # If an older Transclip is here, Homebrew has to refresh its list first, or
  # it won't know there's a newer one (by itself it only looks once a day).
  local had=""
  [ -x "$BREW" ] && had="$("$BREW" list --versions transclip 2> /dev/null)"
  if [ "$PRACTICE" = 1 ]; then
    [ -n "$had" ] && say "  (practice) would run: brew update"
    say "  (practice) would run: brew install cjpowis/tap/transclip"
    return 0
  fi
  if [ -n "$had" ]; then
    "$BREW" update || note "Homebrew couldn't refresh its list. Carrying on."
  fi
  "$BREW" install cjpowis/tap/transclip ||
    stop "Homebrew couldn't install Transclip. Its message is above."
  local version
  # Ask the transclip command itself, so this is the version you will run.
  version="$("$PREFIX/bin/transclip" --version 2> /dev/null | cut -d' ' -f2)"
  done_ "Transclip ${version:+$version }is installed"
  # Version 0.2 downloaded its own copy of the speech model. It isn't needed now.
  if [ -d "$HOME/Library/Application Support/transclip/models" ]; then
    note "An older Transclip left its speech model behind. To free about 650 MB: transclip --delete-model"
  fi
}

# ---------- 6. what next

finish() {
  case "$NEW_WINDOW" in
    0) done_ "${BOLD}All done.${PLAIN} Type transclip and press Return." ;;
    2) note "Until Terminal can find Homebrew, run Transclip by its full name: $PREFIX/bin/transclip" ;;
    1)
      note "This window opened before Homebrew was set up, so it can't find transclip yet. New windows can."
      if [ "${TERM_PROGRAM:-}" = Apple_Terminal ] && [ "$CAN_ASK" = 1 ] &&
        ask "Open a new Terminal window now?" Y; then
        if [ "$PRACTICE" = 1 ]; then
          say "  (practice) would open a new Terminal window"
        else
          open -a Terminal "$HOME"
        fi
        done_ "${BOLD}All done.${PLAIN} In the new window, type transclip and press Return."
      else
        done_ "${BOLD}All done.${PLAIN} Open a new Terminal window (⌘N), then type transclip and press Return."
      fi
      ;;
  esac
  [ "$PRACTICE" = 1 ] && note "That was a practice run. Nothing was changed."
  return 0
}

main() {
  FRESH_HOMEBREW=0
  case "${1:-}" in
    "") ;;
    --practice) PRACTICE=1 ;;
    *) stop "Unknown option: $1   (the only option is --practice)" ;;
  esac
  # Questions are answered in the Terminal, even when this script itself
  # arrives through a pipe (curl ... | bash).
  if { exec 3< "$TTY"; } 2> /dev/null; then CAN_ASK=1; fi

  say "${BOLD}Transclip installer${PLAIN}"
  [ "$PRACTICE" = 1 ] && note "Practice run: every check and question, but nothing is changed."
  check_mac
  get_homebrew
  set_up_terminal
  if [ -x "$BREW" ]; then
    if [ "$FRESH_HOMEBREW" = 1 ]; then done_ "Homebrew is installed and set up"; else done_ "Homebrew is installed"; fi
  fi
  offer_updates
  install_transclip
  finish
}

main "$@"
exit
}
