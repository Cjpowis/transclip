#!/bin/bash
#
# Tests for the Transclip installer (website/public/install.sh).
#
#   bash website/scripts/test-installer.sh
#
# Nothing real is installed or changed. Each test runs the installer in a
# throwaway folder with stand-ins for the Mac's tools (uname, sw_vers, sysctl),
# for curl, for `open`, and for Homebrew itself. The stand-ins write down what
# they were asked to do, and the tests read that list.

set -u
HERE="$(cd "$(dirname "$0")" && pwd)"
SCRIPT="$HERE/../public/install.sh"
PASSED=0
FAILED=0
ROOT="$(mktemp -d "${TMPDIR:-/tmp}/transclip-installer-test.XXXXXX")"
trap 'rm -rf "$ROOT"' EXIT

# ---------- a fresh pretend Mac for each test

# setup <homebrew: on-path | off-path | missing>
setup() {
  SANDBOX="$ROOT/$((PASSED + FAILED))-$RANDOM"
  export SANDBOX
  mkdir -p "$SANDBOX/bin" "$SANDBOX/home"
  : > "$SANDBOX/log"
  : > "$SANDBOX/answers"
  export TRANSCLIP_BREW_PREFIX="$SANDBOX/homebrew"
  export TRANSCLIP_TTY="$SANDBOX/answers"
  unset HOMEBREW_NO_INSTALL_UPGRADE
  export FAKE_OS=Darwin FAKE_ARM=1 FAKE_ROSETTA=0 FAKE_MACOS=15.2 FAKE_OUTDATED=0 FAKE_INSTALL_EXIT=0 FAKE_CURL_FAIL=0
  RUN_PATH="$SANDBOX/bin:/usr/bin:/bin"
  RUN_SHELL=/bin/zsh
  RUN_TERM=Apple_Terminal

  cat > "$SANDBOX/bin/uname" <<'EOF'
#!/bin/bash
case "$1" in -s) echo "$FAKE_OS" ;; -m) echo arm64 ;; esac
EOF
  cat > "$SANDBOX/bin/sysctl" <<'EOF'
#!/bin/bash
case "$*" in
  *hw.optional.arm64*) echo "$FAKE_ARM" ;;
  *sysctl.proc_translated*) echo "$FAKE_ROSETTA" ;;
esac
EOF
  cat > "$SANDBOX/bin/sw_vers" <<'EOF'
#!/bin/bash
echo "$FAKE_MACOS"
EOF
  cat > "$SANDBOX/bin/open" <<'EOF'
#!/bin/bash
echo "open $*" >> "$SANDBOX/log"
EOF
  # Stands in for downloading Homebrew's installer: hands back a script that
  # "installs" the pretend Homebrew.
  cat > "$SANDBOX/bin/curl" <<'EOF'
#!/bin/bash
echo "curl $*" >> "$SANDBOX/log"
[ "$FAKE_CURL_FAIL" = 1 ] && exit 22
cat <<'INSTALLER'
echo "HOMEBREW-INSTALLER-RAN" >> "$SANDBOX/log"
mkdir -p "$TRANSCLIP_BREW_PREFIX/bin"
cp "$SANDBOX/fakebrew" "$TRANSCLIP_BREW_PREFIX/bin/brew"
INSTALLER
EOF
  cat > "$SANDBOX/fakebrew" <<'EOF'
#!/bin/bash
echo "brew $*" >> "$SANDBOX/log"
case "$1" in
  shellenv) echo "export PATH=\"$(dirname "$0"):\$PATH\"" ;;
  outdated)
    i=0
    while [ "$i" -lt "$FAKE_OUTDATED" ]; do echo "app$i"; i=$((i + 1)); done
    ;;
  update) touch "$SANDBOX/tap-is-fresh" ;;
  install | upgrade)
    [ "$FAKE_INSTALL_EXIT" = 0 ] || exit "$FAKE_INSTALL_EXIT"
    # Like the real one: a Transclip that's already there is only upgraded
    # once Homebrew has refreshed its list with `brew update`, and `install`
    # leaves it alone when HOMEBREW_NO_INSTALL_UPGRADE is set.
    if [ ! -e "$SANDBOX/installed" ]; then
      [ "$1" = upgrade ] && exit 1 # `brew upgrade` of something not installed
      echo 0.3.0 > "$SANDBOX/installed"
    elif [ "$1" = install ] && [ -n "${HOMEBREW_NO_INSTALL_UPGRADE:-}" ]; then
      echo "Warning: transclip is already installed" >&2
    elif [ -e "$SANDBOX/tap-is-fresh" ]; then
      # An upgrade can leave the old version's folder behind for a while, so
      # `brew list --versions` then names both, the old one first.
      echo "0.2.0 0.3.0" > "$SANDBOX/installed"
    fi
    # The transclip command itself: it reports the newest version installed.
    cat > "$(dirname "$0")/transclip" <<TRANSCLIP
#!/bin/bash
echo "transclip \$(tr ' ' '\n' < "$SANDBOX/installed" | tail -1)"
TRANSCLIP
    chmod +x "$(dirname "$0")/transclip"
    ;;
  list) [ -e "$SANDBOX/installed" ] && echo "transclip $(cat "$SANDBOX/installed")" ;;
esac
exit 0
EOF
  chmod +x "$SANDBOX/bin/"* "$SANDBOX/fakebrew"

  case "$1" in
    on-path | off-path)
      mkdir -p "$TRANSCLIP_BREW_PREFIX/bin"
      cp "$SANDBOX/fakebrew" "$TRANSCLIP_BREW_PREFIX/bin/brew"
      [ "$1" = on-path ] && RUN_PATH="$TRANSCLIP_BREW_PREFIX/bin:$RUN_PATH"
      ;;
  esac
}

# Pretend an older Transclip is already installed.
has_old_transclip() { echo 0.2.0 > "$SANDBOX/installed"; }

# answers y n ...   (one per question, in order; "" means just pressing Return)
answers() { printf '%s\n' "$@" > "$SANDBOX/answers"; }

# run [installer arguments]   -> fills OUT and CODE
run() {
  OUT="$(HOME="$SANDBOX/home" PATH="$RUN_PATH" SHELL="$RUN_SHELL" TERM_PROGRAM="$RUN_TERM" NO_COLOR=1 \
    /bin/bash "$SCRIPT" "$@" 2>&1)"
  CODE=$?
}

# ---------- checks

check() { # check "what should be true" <command...>
  local name="$1"
  shift
  if "$@"; then
    PASSED=$((PASSED + 1))
  else
    FAILED=$((FAILED + 1))
    echo "FAIL  $TEST: $name"
    echo "      exit code $CODE; it printed:"
    echo "$OUT" | sed 's/^/        | /'
    echo "      it did:"
    sed 's/^/        > /' "$SANDBOX/log"
  fi
}
says() { echo "$OUT" | grep -qF -- "$1"; }
never_says() { ! says "$1"; }
did() { grep -qF -- "$1" "$SANDBOX/log"; }
never_did() { ! did "$1"; }
did_nothing() { [ ! -s "$SANDBOX/log" ]; }
exit_is() { [ "$CODE" = "$1" ]; }
profile() { echo "$SANDBOX/home/.zprofile"; }
profile_lines() { [ "$(grep -cF 'brew shellenv' "$(profile)" 2> /dev/null)" = "$1" ]; }
no_profile() { [ ! -e "$(profile)" ]; }
before() { # before "this" "that": this was done before that
  local a b
  a="$(grep -nF -- "$1" "$SANDBOX/log" | head -1 | cut -d: -f1)"
  b="$(grep -nF -- "$2" "$SANDBOX/log" | head -1 | cut -d: -f1)"
  [ -n "$a" ] && [ -n "$b" ] && [ "$a" -lt "$b" ]
}

# ---------- which Macs it runs on

TEST="not a Mac"
setup on-path; FAKE_OS=Linux; run
check "stops" exit_is 1
check "says why" says "only runs on a Mac"
check "does nothing" did_nothing

TEST="Intel Mac"
setup on-path; FAKE_ARM=0; run
check "stops" exit_is 1
check "says why" says "Apple Silicon"
check "does nothing" did_nothing

for v in 12.7.6 13.0 13.3.1; do
  TEST="macOS $v is too old"
  setup on-path; FAKE_MACOS=$v; run
  check "stops" exit_is 1
  check "says which macOS it needs" says "macOS 13.4"
  check "says which macOS this is" says "$v"
  check "does nothing" did_nothing
done

for v in 13.4 13.6.1 14.0 15.2 26.1 27; do
  TEST="macOS $v is new enough"
  setup on-path; FAKE_MACOS=$v; run
  check "carries on" exit_is 0
  check "installs Transclip" did "brew install cjpowis/tap/transclip"
done

# ---------- Homebrew is already there and Terminal can find it

TEST="Homebrew ready, nothing else to update"
setup on-path; run
check "succeeds" exit_is 0
check "installs Transclip" did "brew install cjpowis/tap/transclip"
check "says the version" says "Transclip 0.3.0 is installed"
check "says what to type" says "Type transclip"
check "asks nothing about a new window" never_says "new Terminal window"
check "does not touch the profile" no_profile
check "does not run Homebrew's installer" never_did "HOMEBREW-INSTALLER-RAN"
check "opens nothing" never_did "open "

# Colin's decision, 1 Dec 2026: the installer sticks to Transclip and what it
# needs. Other Homebrew apps are none of its business. A "y" is ready to be
# read, so a question that crept back in would be answered and caught.
TEST="Homebrew ready, other apps out of date: left alone"
setup on-path; FAKE_OUTDATED=6; answers y; run
check "never mentions them" never_says "other Homebrew apps"
check "never offers to update" never_says "Update first"
check "never looks for them" never_did "brew outdated"
check "never updates them" never_did "brew upgrade"
check "still installs Transclip" did "brew install cjpowis/tap/transclip"
check "succeeds" exit_is 0

TEST="Homebrew couldn't install Transclip"
setup on-path; FAKE_INSTALL_EXIT=1; run
check "fails" exit_is 1
check "says so" says "couldn't install Transclip"
check "does not claim success" never_says "Transclip 0.3.0 is installed"

# ---------- Homebrew is missing

TEST="no Homebrew, answered no"
setup missing; answers n; run
check "explains" says "Homebrew isn't installed yet"
check "mentions the password" says "password"
check "stops without an error" exit_is 0
check "says nothing changed" says "Nothing was changed"
check "does nothing" did_nothing
check "does not touch the profile" no_profile

TEST="no Homebrew, Return pressed (yes), then yes to a new window"
setup missing; answers "" y; run
check "succeeds" exit_is 0
check "runs Homebrew's own installer" did "HOMEBREW-INSTALLER-RAN"
check "fetches it from Homebrew" did "raw.githubusercontent.com/Homebrew/install/HEAD/install.sh"
check "sets up the profile once" profile_lines 1
check "installs Homebrew before Transclip" before "HOMEBREW-INSTALLER-RAN" "brew install"
check "installs Transclip" did "brew install cjpowis/tap/transclip"
check "explains the new window" says "can't find transclip yet"
check "opens a new Terminal window" did "open -a Terminal"
check "never asks about other updates" never_says "have updates"

TEST="no Homebrew, yes, then no to a new window"
setup missing; answers y n; run
check "opens nothing" never_did "open "
check "says how to open one" says "Open a new Terminal window"

TEST="no Homebrew, not Apple's Terminal"
setup missing; RUN_TERM=iTerm.app; answers y; run
check "opens nothing" never_did "open "
check "says how to carry on" says "Open a new Terminal window"

TEST="no Homebrew, and Homebrew's installer can't be downloaded"
setup missing; FAKE_CURL_FAIL=1; answers y; run
check "fails" exit_is 1
check "says so" says "download Homebrew's installer"
check "does not touch the profile" no_profile
check "installs nothing" never_did "brew install"

TEST="no Homebrew, and nowhere to ask the question"
setup missing; export TRANSCLIP_TTY="$SANDBOX/no-such-terminal"; run
check "fails" exit_is 1
check "says to run it in Terminal" says "needs to ask you"
check "does nothing" did_nothing

TEST="running it twice doesn't add the profile line twice"
setup missing; answers y n; run
RUN_PATH="$SANDBOX/bin:/usr/bin:/bin"; answers n; run
check "still one line" profile_lines 1
check "succeeds" exit_is 0

# ---------- Homebrew is there, but Terminal can't find it

TEST="Homebrew installed but not found, answered yes"
setup off-path; answers y n; run
check "explains" says "Terminal can't find it"
check "adds the profile line" profile_lines 1
check "does not reinstall Homebrew" never_did "HOMEBREW-INSTALLER-RAN"
check "installs Transclip" did "brew install cjpowis/tap/transclip"
check "explains the new window" says "can't find transclip yet"

TEST="Homebrew installed but not found, answered no"
setup off-path; answers n n; run
check "does not touch the profile" no_profile
check "still installs Transclip" did "brew install cjpowis/tap/transclip"
check "says how to run it anyway" says "$TRANSCLIP_BREW_PREFIX/bin/transclip"

TEST="bash users get their own profile file"
setup off-path; RUN_SHELL=/bin/bash; answers y n; run
check "writes .bash_profile" [ "$(grep -cF 'brew shellenv' "$SANDBOX/home/.bash_profile" 2> /dev/null)" = 1 ]
check "leaves .zprofile alone" no_profile

TEST="other shells are told the line instead"
setup off-path; RUN_SHELL=/opt/homebrew/bin/fish; answers n; run
check "prints the line" says "brew shellenv"
check "writes no profile" no_profile

# ---------- found by Compatibility & Release's read-through

TEST="Terminal is running under Rosetta"
setup missing; FAKE_ROSETTA=1; answers y; run
check "stops" exit_is 1
check "says why" says "Rosetta"
check "says how to turn it off" says "Open using Rosetta"
check "does nothing" did_nothing

TEST="moving up from Transclip 0.2"
setup on-path; has_old_transclip; run
check "refreshes Homebrew's list first" before "brew update" "brew upgrade cjpowis/tap/transclip"
check "ends up on the new version" says "Transclip 0.3.0 is installed"
check "never claims the old one" never_says "0.2.0 is installed"

# Found by Compatibility & Release, 1 Dec: some people (and images) tell
# Homebrew never to upgrade during `brew install`.
TEST="moving up from 0.2, with HOMEBREW_NO_INSTALL_UPGRADE set"
setup on-path; has_old_transclip; export HOMEBREW_NO_INSTALL_UPGRADE=1; run
check "still moves up" says "Transclip 0.3.0 is installed"
check "never claims the old one" never_says "0.2.0 is installed"
check "succeeds" exit_is 0

TEST="a first install doesn't need the refresh"
setup on-path; run
check "no brew update" never_did "brew update"

TEST="Homebrew not found by Terminal, and nowhere to ask"
setup off-path; export TRANSCLIP_TTY="$SANDBOX/no-such-terminal"; run
check "does not touch the profile" no_profile
check "still installs Transclip" did "brew install cjpowis/tap/transclip"
check "says how to run it" says "$TRANSCLIP_BREW_PREFIX/bin/transclip"
check "opens nothing" never_did "open "

TEST="the old version's speech model is still on the Mac"
setup on-path; has_old_transclip; mkdir -p "$SANDBOX/home/Library/Application Support/transclip/models"; run
check "says how to free the space" says "transclip --delete-model"
check "says how much" says "650 MB"

TEST="no old speech model"
setup on-path; run
check "says nothing about it" never_says "delete-model"

TEST="a brand-new Homebrew: its own instructions, and its statistics"
setup missing; answers y n; run
check "says Homebrew's Next steps are done" says "already done"
check "says Homebrew has its own statistics" says "brew analytics off"

TEST="a brand-new Homebrew, but a shell whose start-up file it can't set up"
setup missing; RUN_SHELL=/opt/homebrew/bin/fish; answers y; run
check "does not claim Homebrew's Next steps are done" never_says "already done"
check "gives the line to add" says "brew shellenv"

TEST="Homebrew was already there: no word about statistics"
setup on-path; run
check "stays quiet" never_says "analytics"

TEST="practice, moving up from 0.2"
setup on-path; has_old_transclip; run --practice
check "does not refresh" never_did "brew update"
check "does not install" never_did "brew install"
check "does not upgrade" never_did "brew upgrade"
check "says what it would run" says "would run: brew upgrade cjpowis/tap/transclip"

# ---------- practice mode changes nothing

TEST="practice, no Homebrew"
setup missing; answers y y; run --practice
check "succeeds" exit_is 0
check "says it's practice" says "Practice run"
check "ends by saying nothing changed" says "Nothing was changed"
check "does nothing at all" did_nothing
check "does not touch the profile" no_profile
check "says what it would run" says "brew install cjpowis/tap/transclip"

TEST="practice, Homebrew ready, other apps out of date"
setup on-path; FAKE_OUTDATED=3; answers y; run --practice
check "never mentions them" never_says "other Homebrew apps"
check "does not install" never_did "brew install"
check "opens nothing" never_did "open "

# ---------- a download that stops partway must run nothing

TEST="half-downloaded script"
setup on-path
SIZE="$(wc -c < "$SCRIPT" | tr -d ' ')"
CUTS="$(seq 200 150 "$((SIZE - 1))") $(seq "$((SIZE - 40))" "$((SIZE - 2))")"
BAD=""
for n in $CUTS; do
  : > "$SANDBOX/log"
  head -c "$n" "$SCRIPT" | HOME="$SANDBOX/home" PATH="$RUN_PATH" NO_COLOR=1 /bin/bash > /dev/null 2>&1
  [ -s "$SANDBOX/log" ] && BAD="$BAD $n"
done
OUT="cut points that still ran something:$BAD"; CODE=-
check "runs nothing when cut short (tried $(echo $CUTS | wc -w | tr -d ' ') cut points)" [ -z "$BAD" ]

TEST="unknown option"
setup on-path; run --frobnicate
check "fails" exit_is 1
check "does nothing" did_nothing

echo
if [ "$FAILED" = 0 ]; then
  echo "All $PASSED checks passed"
else
  echo "$FAILED of $((PASSED + FAILED)) checks failed"
  exit 1
fi
