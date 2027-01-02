import {
  ArrowLeft,
  ArrowRight,
  Check,
  Eye,
  Pause,
  PenLine,
  Play,
  RotateCcw,
  Search,
} from "lucide-react"
import {
  AnimatePresence,
  motion,
  useInView,
  useIsPresent,
  useReducedMotion,
} from "motion/react"
import {
  useEffect,
  useRef,
  useState,
  type ReactNode,
  type RefObject,
} from "react"

import { INSTALLER_COMMAND, LINKS } from "@/content/transclip"
import { cn } from "@/lib/utils"
import { useMediaQuery } from "@/lib/use-media-query"

import { CopyCommand, InlineCode, Kbd } from "./bits"

/*
 * The three install steps, one at a time: a list beside a picture on a
 * laptop, a list that folds open on a phone. It plays through by itself: each
 * picture plays once, the finished step holds for 1.5 s, then the next opens,
 * stopping on the last. Back, Next, a copy or a click in a step hands control
 * to the visitor; the round button pauses and resumes. Each picture is drawn straight from the
 * time since its step opened, so it can loop, and so a still frame (for
 * visitors who ask for less motion) is just one moment of it.
 */

// ---------- Timing helpers

const clamp = (x: number, lo = 0, hi = 1) => Math.min(hi, Math.max(lo, x))
const easeOut = (x: number) => 1 - (1 - x) ** 3
const easeInOut = (x: number) =>
  x < 0.5 ? 4 * x * x * x : 1 - (-2 * x + 2) ** 3 / 2
/** 0 before `start`, rising to 1 over `length` seconds. */
const ramp = (t: number, start: number, length: number, ease = easeOut) =>
  ease(clamp((t - start) / length))
/** Up at `start`, down again at `end`. */
const during = (t: number, start: number, end: number) =>
  ramp(t, start, 0.2) * (1 - ramp(t, end, 0.2))
/** How far a key is held down: down at `down`, back up at `up`. */
function pressed(t: number, down: number, up: number) {
  if (t < down || t > up + 0.08) return 0
  if (t < down + 0.05) return (t - down) / 0.05
  if (t <= up) return 1
  return 1 - (t - up) / 0.08
}
// Colours are mixed from the page's own variables, so the pictures follow
// whichever colour scheme the page is using.
const pct = (p: number) => `${(clamp(p) * 100).toFixed(1)}%`
/** `from`, with `p` (0 to 1) of `to` mixed in. */
const blend = (from: string, to: string, p: number) =>
  `color-mix(in srgb, ${to} ${pct(p)}, ${from})`
/** A see-through version of a colour: `alpha` 0 to 1. */
const fade = (colour: string, alpha: number) =>
  `color-mix(in srgb, ${colour} ${pct(alpha)}, transparent)`
const CARD = "var(--card)"
const CORAL = "var(--coral)"
const INK_SOFT = "var(--ink-soft)"
const INK = "var(--ink)"
const blink = (t: number) => (t % 1 < 0.55 ? "1" : "0")

function one(root: HTMLElement, name: string): HTMLElement {
  const found = root.querySelector<HTMLElement>(`[data-x="${name}"]`)
  if (!found) throw new Error(`install-steps: no ${name}`)
  return found
}
const all = (root: HTMLElement, name: string) => [
  ...root.querySelectorAll<HTMLElement>(`[data-x="${name}"]`),
]

/** A key in the words, pressed down by `p` (0 to 1), glowing by `glow`. */
function drawKey(key: HTMLElement, p: number, glow = 0) {
  key.style.background = blend(CARD, CORAL, p)
  key.style.color = blend(INK_SOFT, "white", p)
  key.style.transform = p ? `translateY(${(p * 2).toFixed(2)}px)` : ""
  const ring = glow
    ? `,0 0 0 ${(1 + 1.5 * glow).toFixed(2)}px ${fade(CORAL, glow)},0 0 14px ${fade(CORAL, glow * 0.45)}`
    : ""
  key.style.boxShadow = `0 ${((1 - p) * 2).toFixed(2)}px 0 ${fade(INK, 0.2)},0 0 0 1px ${fade(INK, 0.12)}${ring}`
}

/** How the walkthrough wants a step's picture played. */
type Run = {
  /** Play it once and stop on its finished frame (automatic mode), or loop. */
  once: boolean
  /** Changes whenever the picture should start again from the beginning. */
  runKey: number
  /** Called once per run, from the frame loop, on the frame where it finishes. */
  onDone: () => void
}

/**
 * Calls `draw(root, seconds)` every frame while `playing`. Pausing (or
 * scrolling away) keeps its place; a new `runKey` starts it from 0. With
 * `once`, it stops on the frame where `end` (the scene's last movement) is
 * reached and reports that. When `still`, draws the single moment `stillAt`.
 */
function useScene(
  root: RefObject<HTMLDivElement | null>,
  playing: boolean,
  still: boolean,
  stillAt: number,
  end: number,
  draw: (root: HTMLElement, t: number) => void,
  { once, runKey, onDone }: Run
) {
  const time = useRef(0)
  const lastRun = useRef(runKey)
  const reported = useRef(-1)
  const done = useRef(onDone)
  useEffect(() => {
    done.current = onDone
  })
  useEffect(() => {
    const el = root.current
    if (!el) return undefined
    if (still) {
      draw(el, stillAt)
      // Drawn once, so drawn again if the window is resized or turned.
      const resized = new ResizeObserver(() => draw(el, stillAt))
      resized.observe(el)
      return () => resized.disconnect()
    }
    if (lastRun.current !== runKey) {
      lastRun.current = runKey
      time.current = 0
    }
    if (!playing) return undefined
    const finish = () => {
      time.current = end
      draw(el, end)
      if (reported.current !== runKey) {
        reported.current = runKey
        done.current()
      }
    }
    if (once && time.current >= end) {
      finish()
      return undefined
    }
    let frame = 0
    const start = performance.now() - time.current * 1000
    const tick = (now: number) => {
      const t = (now - start) / 1000
      if (once && t >= end) return finish() // holds the finished frame
      time.current = t
      draw(el, t)
      frame = requestAnimationFrame(tick)
    }
    frame = requestAnimationFrame(tick)
    return () => cancelAnimationFrame(frame)
  }, [root, playing, still, stillAt, end, draw, once, runKey])
}

type ArtProps = { playing: boolean; still: boolean; run: Run }

function WindowBar({
  title,
  small = false,
}: {
  title: string
  small?: boolean
}) {
  return (
    <div
      className={cn(
        "relative flex shrink-0 items-center bg-term-bar",
        small ? "h-[15px] gap-1 px-1.5" : "h-[22px] gap-1.5 px-2.5"
      )}
    >
      {["#ff6259", "#f5b942", "#3ec55b"].map((c) => (
        <i
          key={c}
          className={cn("block rounded-full", small ? "size-1.5" : "size-2")}
          style={{ background: c }}
        />
      ))}
      <span
        className={cn(
          "absolute inset-x-0 text-center text-term-muted",
          small ? "text-[8px]" : "text-[10px]"
        )}
      >
        {title}
      </span>
    </div>
  )
}

/** A key as it appears in the step's words. */
function Key({ k, children }: { k: string; children: ReactNode }) {
  return (
    <kbd
      data-k={k}
      className="inline-flex h-6 min-w-6 items-center justify-center rounded-[7px] bg-card px-[7px] font-sans text-[13px] font-medium text-ink-soft shadow-[0_2px_0_rgb(42_28_21/0.18),0_0_0_1px_rgb(42_28_21/0.12)]"
    >
      {children}
    </kbd>
  )
}

// ---------- Step 1: open Terminal with ⌘ Space. Shown at half speed.

const SLOW = 2 // every moment happens twice as late as in the first draft
const S1 = {
  cmdDown: 0.8,
  spaceDown: 1.2,
  spaceUp: 1.42,
  cmdUp: 1.62,
  spotIn: 1.3,
  typeStart: 2.2,
  letter: 0.22,
  result: 4.05,
  hint: 4.45,
  retDown: 5.0,
  retUp: 5.15,
  spotOut: 5.15,
  termIn: 5.25,
  pillIn: 5.75,
  out: 8.0,
  loop: 9.0,
}
const S1_MOVES: [number, number][] = [
  [0.55, 1.85],
  [1.85, 4.3],
  [4.3, 5.4],
]
/** Step 1 is finished once its last movement (the pill, the last tick) is over. */
const S1_END = Math.max(S1.pillIn + 0.3, S1_MOVES[2][1] + 0.3) * SLOW
const SEARCH = "terminal"
const letterAt = (i: number) => S1.typeStart + i * S1.letter

function drawOpenTerminal(root: HTMLElement, real: number) {
  const t = (real % (S1.loop * SLOW)) / SLOW
  const keys = {
    cmd: pressed(t, S1.cmdDown, S1.cmdUp),
    space: pressed(t, S1.spaceDown, S1.spaceUp),
    ret: pressed(t, S1.retDown, S1.retUp),
  }
  const retGlow = ramp(t, S1.hint, 0.25) * (1 - ramp(t, S1.retUp, 0.2))
  const typed = [...SEARCH].filter((_, i) => t >= letterAt(i) + 0.03).length

  const spotIn = ramp(t, S1.spotIn, 0.32)
  const spotOut = ramp(t, S1.spotOut, 0.2, easeInOut)
  const spot = one(root, "spot")
  spot.style.opacity = (spotIn * (1 - spotOut)).toFixed(3)
  spot.style.transform = `translateY(${((1 - spotIn) * -6).toFixed(2)}px) scale(${(0.94 + 0.06 * spotIn - 0.03 * spotOut).toFixed(4)})`
  spot.style.filter = `blur(${((1 - spotIn * (1 - spotOut)) * 4).toFixed(2)}px)`
  one(root, "typed").textContent = SEARCH.slice(0, typed)
  one(root, "placeholder").style.display = typed ? "none" : ""
  const typing = t >= S1.typeStart - 0.1 && t <= letterAt(7) + 0.43
  one(root, "caret").style.opacity = typing ? "1" : blink(real)
  const resultIn = ramp(t, S1.result, 0.28)
  const results = one(root, "results")
  results.style.opacity = (resultIn * (1 - spotOut)).toFixed(3)
  results.style.transform = `translateY(${((1 - resultIn) * -4).toFixed(2)}px)`
  one(root, "row").style.background = fade(CORAL, 0.16 + 0.24 * keys.ret)

  const termIn = ramp(t, S1.termIn, 0.4)
  const termOut = ramp(t, S1.out, 0.35, easeInOut)
  const term = one(root, "term")
  term.style.opacity = (termIn * (1 - termOut)).toFixed(3)
  term.style.transform = `scale(${(0.92 + 0.08 * termIn - 0.02 * termOut).toFixed(4)})`
  term.style.filter = `blur(${((1 - termIn * (1 - termOut)) * 5).toFixed(2)}px)`
  one(root, "tcaret").style.opacity = blink(real)
  const pillIn = ramp(t, S1.pillIn, 0.3) * (1 - ramp(t, S1.out, 0.3))
  const pill = one(root, "pill")
  pill.style.opacity = pillIn.toFixed(3)
  pill.style.transform = `translateX(-50%) translateY(${((1 - pillIn) * 6).toFixed(2)}px)`

  all(root, "move").forEach((move, k) => {
    const [from, to] = S1_MOVES[k]
    const now = during(t, from, to)
    const done = ramp(t, to, 0.3) * (1 - ramp(t, S1.out, 0.35))
    move.style.background = fade(CORAL, now * 0.07)
    move.style.color = blend(INK_SOFT, INK, Math.max(now, done * 0.5))
    const pulse = (real * 1.25) % 1
    one(move, "dot").style.boxShadow =
      `inset 0 0 0 1.5px ${fade(INK, 0.22 * (1 - now))},` +
      `inset 0 0 0 1.5px ${fade(CORAL, now)},` +
      `0 0 0 ${(pulse * 6).toFixed(2)}px ${fade(CORAL, 0.3 * (1 - pulse) * now)}`
    one(move, "core").style.transform = `scale(${now.toFixed(3)})`
    const tick = one(move, "tick")
    tick.style.opacity = done.toFixed(3)
    tick.style.transform = `scale(${(0.6 + 0.4 * done).toFixed(3)})`
    const seg = move.querySelector<HTMLElement>('[data-x="seg"]')
    if (seg) seg.style.transform = `scaleY(${done.toFixed(3)})`
  })
  all(root, "letter").forEach((c, i) => {
    c.style.color =
      t >= S1_MOVES[1][0] && t < letterAt(i) + 0.03 ? fade(INK, 0.3) : ""
  })
  root.querySelectorAll<HTMLElement>("kbd[data-k]").forEach((key) => {
    const k = key.dataset.k as keyof typeof keys
    drawKey(key, keys[k] ?? 0, k === "ret" ? retGlow : 0)
  })
}

function OpenTerminalArt({ playing, still, run }: ArtProps) {
  const root = useRef<HTMLDivElement>(null)
  // A step folding shut on a phone stops at once, so two never play together.
  const present = useIsPresent()
  useScene(
    root,
    playing && present,
    still,
    7 * SLOW,
    S1_END,
    drawOpenTerminal,
    run
  )
  const moves: ReactNode[] = [
    <>
      Hold <Key k="cmd">⌘</Key> and press <Key k="space">Space</Key>
    </>,
    <>
      Type{" "}
      <strong className="font-semibold text-ink">
        {[..."Terminal"].map((c, i) => (
          <span key={i} data-x="letter">
            {c}
          </span>
        ))}
      </strong>
    </>,
    <>
      Press <Key k="ret">Return</Key>
    </>,
  ]
  return (
    <div ref={root} className="flex flex-col gap-3.5">
      <div
        aria-hidden
        className="relative aspect-[2/1] overflow-hidden rounded-2xl border-[5px] border-ink bg-[linear-gradient(155deg,var(--paper-deep)_0%,var(--apricot)_62%,var(--blush)_100%)]"
      >
        <div className="absolute inset-x-0 top-0 flex h-[13px] items-center gap-1.5 bg-card/60 px-2">
          <i className="block size-[7px] rounded-full bg-ink/30" />
          <i className="block h-[3px] w-4 rounded-sm bg-ink/30" />
          <i className="block h-[3px] w-3 rounded-sm bg-ink/30" />
          <i className="block h-[3px] w-3.5 rounded-sm bg-ink/30" />
          <i className="ml-auto block h-[3px] w-2.5 rounded-sm bg-ink/30" />
          <i className="block h-[3px] w-[18px] rounded-sm bg-ink/30" />
        </div>
        <div
          data-x="spot"
          className="absolute inset-x-[8%] top-6 origin-top opacity-0"
        >
          <div className="flex h-[30px] items-center gap-[7px] rounded-[15px] bg-card/95 px-3 text-[13px] text-ink shadow-[0_10px_24px_-12px_rgb(42_28_21/0.45),0_0_0_1px_rgb(42_28_21/0.12)]">
            <Search className="size-[13px] shrink-0 text-ink-soft" />
            <span className="flex min-w-0 items-center whitespace-nowrap">
              <span data-x="typed" />
              <span
                data-x="caret"
                className="mx-px inline-block h-[15px] w-[1.5px] bg-coral-deep"
              />
              <span data-x="placeholder" className="text-ink-soft/60">
                Spotlight Search
              </span>
            </span>
          </div>
          <div
            data-x="results"
            className="mt-[5px] rounded-xl bg-card/95 p-1 opacity-0 shadow-[0_10px_24px_-12px_rgb(42_28_21/0.45),0_0_0_1px_rgb(42_28_21/0.12)]"
          >
            <div
              data-x="row"
              className="flex h-[26px] items-center gap-[7px] rounded-lg px-[7px]"
            >
              <span className="grid size-4 shrink-0 place-items-center rounded bg-term font-mono text-[7.5px] font-semibold text-term-ink">
                &gt;_
              </span>
              <span className="text-[12.5px] font-semibold text-ink">
                Terminal
              </span>
              <span className="ml-auto text-[10.5px] text-ink-soft">
                Application
              </span>
            </div>
          </div>
        </div>
        <div
          data-x="term"
          className="absolute inset-x-[13%] top-[22px] h-[53%] overflow-hidden rounded-[9px] bg-term opacity-0 shadow-[0_14px_28px_-14px_rgb(42_28_21/0.7)]"
        >
          <WindowBar title="Terminal" small />
          <div className="px-[9px] py-[7px] font-mono text-[11px] text-term-ink">
            <span className="text-term-muted">~ % </span>
            <span
              data-x="tcaret"
              className="inline-block h-3 w-[6.5px] bg-term-ink align-[-2px]"
            />
          </div>
        </div>
        <div
          data-x="pill"
          className="absolute bottom-[9px] left-1/2 flex items-center gap-[5px] rounded-full bg-sage py-[3px] pr-2.5 pl-2 text-[11px] font-semibold whitespace-nowrap text-sage-deep opacity-0 shadow-[0_0_0_1px_rgb(47_107_63/0.16)]"
        >
          <Check className="size-[11px]" strokeWidth={3.2} />
          Terminal is open
        </div>
      </div>
      <ol className="flex flex-col">
        {moves.map((move, i) => (
          <li
            key={i}
            data-x="move"
            className="relative flex h-[38px] items-center gap-3 rounded-xl px-2.5 text-[15px] leading-tight text-ink-soft"
          >
            <span
              data-x="dot"
              className="relative z-[1] grid size-4 shrink-0 place-items-center rounded-full bg-card"
            >
              <span
                data-x="core"
                className="size-2 scale-0 rounded-full bg-coral"
              />
              <span
                data-x="tick"
                className="absolute inset-0 grid place-items-center rounded-full bg-sage-deep text-white opacity-0"
              >
                <Check className="size-2.5" strokeWidth={3.5} />
              </span>
            </span>
            <span>{move}</span>
            {i < moves.length - 1 && (
              <span className="absolute top-[30px] left-[17px] h-4 w-0.5 overflow-hidden rounded-sm bg-ink/10">
                <i
                  data-x="seg"
                  className="block size-full origin-top bg-sage-deep"
                />
              </span>
            )}
          </li>
        ))}
      </ol>
    </div>
  )
}

// ---------- Step 2: the installer, saying exactly what it installs.

type Line = {
  at: number
  kind: "plain" | "bold" | "ok" | "work" | "ask" | "password" | "warn"
  text: string
  /** For "work": when it finishes, and what it says then. */
  done?: number
  after?: string
  /** For "ask": the question line, and when the answer is typed. */
  question?: string
  answerAt?: number
  answer?: string
  indent?: boolean
}
// The words are the installer's own (website/public/install.sh), for someone
// who doesn't have Homebrew yet. Homebrew's own output is summed up in one line.
const LINES: Line[] = [
  {
    at: 0.3,
    kind: "plain",
    text: '<span class="text-term-muted">~ %</span> curl -fsSL …/install.sh | bash',
  },
  { at: 0.9, kind: "bold", text: "Transclip installer" },
  { at: 1.4, kind: "ok", text: "A Mac with Apple Silicon, macOS 15.2" },
  {
    at: 1.9,
    kind: "warn",
    text: "Homebrew isn't installed yet. Transclip is installed with it.",
  },
  {
    at: 2.4,
    kind: "ask",
    text: "",
    question: "Install Homebrew now?",
    answerAt: 3.4,
    answer: "y",
  },
  { at: 3.7, kind: "password", text: "Password:", done: 4.7 },
  {
    at: 4.9,
    kind: "work",
    text: "Homebrew's own installer is running (a few minutes)",
    done: 6.5,
    after: "Homebrew is installed and set up",
  },
  {
    at: 6.8,
    kind: "plain",
    text: "<b>Installing Transclip and what it uses:</b> yt-dlp, ffmpeg and NVIDIA's speech model (about 650 MB).",
  },
  {
    at: 7.4,
    kind: "work",
    text: "Homebrew is downloading and checking each one",
    done: 9.8,
    after: "Transclip 0.8.0 is installed",
  },
  {
    at: 10.3,
    kind: "warn",
    text: "This window opened before Homebrew was set up, so it can't find transclip yet. New windows can.",
  },
  {
    at: 11.3,
    kind: "ask",
    text: "",
    question: "Open a new Terminal window now?",
    answerAt: 12.3,
    answer: "y",
  },
  {
    at: 12.7,
    kind: "ok",
    text: "<b>All done.</b> In the new window, type transclip and press Return.",
  },
]
const NEW_WINDOW = 13.2
const WINDOW_IN = 0.45
/** Step 2 is finished once the new window has settled in. */
const S2_END = NEW_WINDOW + WINDOW_IN
const INSTALLER_LOOP = 17.5
const SPINNER = "⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏"
const CURSOR =
  '<span data-x="cursor" class="inline-block h-[1.1em] w-[0.6em] bg-term-ink align-[-0.2em]"></span>'

function lineHTML(line: Line, t: number): string {
  const green = '<span class="text-term-green">✓</span>'
  const amber = (s: string) => `<span class="text-term-amber">${s}</span>`
  switch (line.kind) {
    case "plain":
      return line.text
    case "bold":
      return `<b>${line.text}</b>`
    case "ok":
      return `${green} ${line.text}`
    case "warn":
      return `${amber("!")} ${line.text}`
    case "work":
      return t < (line.done ?? 0)
        ? `${amber(SPINNER[Math.floor(t / 0.08) % SPINNER.length])} ${line.text}<span class="text-term-muted">…</span>`
        : `${green} ${line.after ?? line.text}`
    case "password":
      return `${line.text} ${t < (line.done ?? 0) ? CURSOR : '<span class="text-term-muted">(typed, hidden)</span>'}`
    case "ask": {
      const answered = t >= (line.answerAt ?? 0)
      const q = `${line.question} <span class="text-term-muted">[${line.answer === "y" ? "Y/n" : "y/N"}]</span> ${answered ? line.answer : CURSOR}`
      return line.text
        ? `${amber("?")} ${line.text}<div class="pl-[1.6em]">${q}</div>`
        : `${amber("?")} ${q}`
    }
  }
}

function drawInstaller(root: HTMLElement, real: number) {
  const t = real % INSTALLER_LOOP
  const fade = 1 - ramp(t, INSTALLER_LOOP - 0.5, 0.45)
  const lines = all(root, "line")
  let last = -1
  lines.forEach((el, i) => {
    const line = LINES[i]
    if (t >= line.at) last = i
    el.style.opacity = (ramp(t, line.at, 0.22) * fade).toFixed(3)
    // Before a line shows, it already holds its final words (invisibly), so lines never change height.
    const html = lineHTML(line, t >= line.at ? t : 99)
    if (el.dataset.html !== html) {
      el.innerHTML = html
      el.dataset.html = html
    }
  })
  // Like a real Terminal: once the window is full, older lines scroll up.
  const room = one(root, "view").clientHeight - 10
  const overflow = (i: number) =>
    i < 0 ? 0 : Math.max(0, lines[i].offsetTop + lines[i].offsetHeight - room)
  const move = last < 0 ? 1 : ramp(t, LINES[last].at, 0.3, easeInOut)
  const offset =
    overflow(last - 1) + (overflow(last) - overflow(last - 1)) * move
  one(root, "scroll").style.transform = `translateY(${(-offset).toFixed(2)}px)`
  const win = ramp(t, NEW_WINDOW, WINDOW_IN)
  const newWindow = one(root, "newwin")
  newWindow.style.opacity = (win * fade).toFixed(3)
  newWindow.style.transform = `translateY(${((1 - win) * 18).toFixed(2)}px) scale(${(0.96 + 0.04 * win).toFixed(4)})`
  all(root, "cursor").forEach((c) => (c.style.opacity = blink(real)))
}

function InstallerArt({ playing, still, run }: ArtProps) {
  const root = useRef<HTMLDivElement>(null)
  // The still is the moment after "All done", before the new window covers the log.
  const present = useIsPresent()
  useScene(
    root,
    playing && present,
    still,
    NEW_WINDOW - 0.2,
    S2_END,
    drawInstaller,
    run
  )
  return (
    <div ref={root} className="flex flex-col gap-3.5">
      <CopyCommand
        command={INSTALLER_COMMAND}
        label="Install command"
        stacked
        wrap
      />
      <div className="-mt-1 flex flex-wrap justify-center gap-x-4 gap-y-1.5 text-[13.5px] font-medium text-ink-soft">
        <a
          href={LINKS.installer}
          className="inline-flex items-center gap-1.5 underline decoration-ink-soft/35 underline-offset-[3px] hover:text-ink"
        >
          <Eye className="size-3.5" aria-hidden />
          Read the installer
        </a>
        <a
          href="#by-hand"
          className="inline-flex items-center gap-1.5 underline decoration-ink-soft/35 underline-offset-[3px] hover:text-ink"
        >
          <PenLine className="size-3.5" aria-hidden />
          Do it yourself instead
        </a>
      </div>
      <div aria-hidden className="relative">
        <div className="overflow-hidden rounded-[13px] bg-term shadow-[0_18px_36px_-22px_rgb(42_28_21/0.7)]">
          <WindowBar title="Terminal" />
          <div
            data-x="view"
            className="relative h-[178px] overflow-hidden sm:h-[214px]"
          >
            <div
              data-x="scroll"
              className="absolute inset-x-0 top-0 px-3 py-2.5 font-mono text-[11px] leading-[1.55] text-term-ink"
            >
              {LINES.map((line, i) => (
                <div
                  key={i}
                  data-x="line"
                  className={cn(
                    "opacity-0",
                    line.kind === "plain" || line.kind === "bold"
                      ? "pl-0"
                      : line.indent
                        ? "pl-[3.2em] -indent-[1.6em]"
                        : "pl-[1.6em] -indent-[1.6em]"
                  )}
                />
              ))}
            </div>
          </div>
        </div>
        <div
          data-x="newwin"
          className="absolute inset-x-[9%] top-[30px] overflow-hidden rounded-[13px] bg-term opacity-0 shadow-[0_26px_50px_-18px_rgb(0_0_0/0.75),0_0_0_1px_rgb(247_236_223/0.12)]"
        >
          <WindowBar title="Terminal (new window)" />
          <div className="relative h-24 px-3.5 py-3 font-mono text-xs text-term-ink sm:h-[110px]">
            <span className="text-term-muted">~ % </span>
            <span
              data-x="cursor"
              className="inline-block h-[1.1em] w-[0.6em] bg-term-ink align-[-0.2em]"
            />
            <span className="absolute bottom-3 left-3.5 inline-flex items-center gap-1.5 rounded-full bg-sage py-1 pr-2.5 pl-2 font-sans text-xs font-semibold text-sage-deep">
              <Check className="size-3.5" strokeWidth={3} />
              Ready for step 3
            </span>
          </div>
        </div>
      </div>
    </div>
  )
}

// ---------- Step 3: type transclip, paste a link.

const S3_LOOP = 7.5
const S3_COPIED = 3.9
/** Step 3 is finished once the "copied" pill has risen. */
const S3_END = S3_COPIED + 0.3
const COMMAND = "transclip"
function drawTypeTransclip(root: HTMLElement, real: number) {
  const t = real % S3_LOOP
  const fade = 1 - ramp(t, S3_LOOP - 0.4, 0.35)
  one(root, "typed").textContent = COMMAND.slice(
    0,
    [...COMMAND].filter((_, i) => t >= 0.4 + i * 0.12).length
  )
  const swap = ramp(t, 1.95, 0.3)
  one(root, "prompt").style.opacity = ((1 - swap) * fade).toFixed(3)
  const home = one(root, "home")
  home.style.opacity = (swap * fade).toFixed(3)
  home.style.transform = `translateY(${((1 - swap) * 6).toFixed(2)}px)`
  const pasted = t >= 3.2
  one(root, "hint").style.display = pasted ? "none" : ""
  one(root, "link").textContent = pasted ? "https://youtu.be/Sempwv5MPMQ" : ""
  const copied = ramp(t, S3_COPIED, 0.3)
  const pill = one(root, "copied")
  pill.style.opacity = (copied * fade).toFixed(3)
  pill.style.transform = `translateX(-50%) translateY(${((1 - copied) * 6).toFixed(2)}px)`
  all(root, "cursor").forEach((c) => (c.style.opacity = blink(real)))
}

function TypeTransclipArt({ playing, still, run }: ArtProps) {
  const root = useRef<HTMLDivElement>(null)
  const present = useIsPresent()
  useScene(root, playing && present, still, 5.5, S3_END, drawTypeTransclip, run)
  return (
    <div
      ref={root}
      aria-hidden
      className="overflow-hidden rounded-[13px] bg-term shadow-[0_18px_36px_-22px_rgb(42_28_21/0.7)]"
    >
      <WindowBar title="Terminal" />
      <div className="relative h-[118px] px-3.5 py-3 font-mono text-[12.5px] text-term-ink">
        <div data-x="prompt" className="absolute top-3 left-3.5">
          <span className="text-term-muted">~ % </span>
          <span data-x="typed" />
          <span
            data-x="cursor"
            className="inline-block h-[1.1em] w-[0.6em] bg-term-ink align-[-0.2em]"
          />
        </div>
        <div data-x="home" className="absolute inset-x-3 top-3.5 opacity-0">
          <div className="flex items-center gap-2 rounded-lg border border-term-ink/35 px-2.5 py-2 text-xs">
            <span className="text-coral">›</span>
            <span data-x="hint" className="text-term-ink/45">
              Paste a link…
            </span>
            <span data-x="link" className="truncate" />
            <span
              data-x="cursor"
              className="inline-block h-[1.1em] w-[0.6em] shrink-0 bg-term-ink align-[-0.2em]"
            />
          </div>
        </div>
        <div
          data-x="copied"
          className="absolute bottom-3 left-1/2 flex items-center gap-1.5 rounded-full bg-sage py-[5px] pr-3 pl-2.5 font-sans text-xs font-semibold whitespace-nowrap text-sage-deep opacity-0"
        >
          <Check className="size-[13px]" strokeWidth={3} />
          Transcript copied to your clipboard
        </div>
      </div>
    </div>
  )
}

// ---------- The steps, and moving between them

const STEPS: {
  title: string
  desc: string
  Art: (props: ArtProps) => ReactNode
  note?: ReactNode
}[] = [
  {
    title: "Open Terminal",
    desc: "Spotlight, your Mac's search, finds it for you.",
    Art: OpenTerminalArt,
  },
  {
    title: "Paste this and press Return",
    desc: "One line sets everything up, and shows you what it's installing as it goes.",
    Art: InstallerArt,
    note: (
      <>
        Answer <Kbd>y</Kbd> or <Kbd>n</Kbd>, or press <Kbd>Return</Kbd>. Asked
        for a password? Type your Mac password; it stays hidden. Already have
        Homebrew? It skips straight to Transclip.
      </>
    ),
  },
  {
    title: "Type transclip",
    desc: "Then paste a YouTube, Facebook or Apple Podcasts link and press Return. The transcript is on your clipboard.",
    Art: TypeTransclipArt,
    note: (
      <>
        The first time, it asks whether to keep a History of your transcripts:
        press <InlineCode>1</InlineCode> or <InlineCode>2</InlineCode>. Then
        press <InlineCode>c</InlineCode> to copy it again,{" "}
        <InlineCode>s</InlineCode> to save it as a text file,{" "}
        <InlineCode>q</InlineCode> to quit, or <Kbd>Esc</Kbd> for the next one.
      </>
    ),
  },
]

function Badge({ i, state }: { i: number; state: "done" | "open" | "later" }) {
  return (
    <span
      className={cn(
        "grid size-9 shrink-0 place-items-center rounded-full font-display text-xl font-medium transition-colors duration-500",
        state === "done" && "bg-sage-deep text-white",
        // The deeper coral of the Copy buttons: white on it is easy to read.
        state === "open" && "bg-coral-deep text-white",
        state === "later" && "bg-ink/[0.08] text-ink-soft"
      )}
    >
      {state === "done" ? (
        <Check className="size-4" strokeWidth={3} aria-label="Done" />
      ) : (
        i + 1
      )}
    </span>
  )
}

/** How long a step takes to fold open or shut on a phone. */
const FOLD_MS = 400
/** How long a finished step stays on screen before the next one opens. */
const HOLD_MS = 1500

/**
 * auto: plays through by itself. paused: frozen by the visitor. manual: the
 * visitor took over (Back, Next, a copy, a click in the step), so pictures
 * loop as before and nothing moves on. done: played through, stopped at the end.
 */
type Mode = "auto" | "paused" | "manual" | "done"

const PLAY_LABEL: Record<Mode, string> = {
  auto: "Pause the walkthrough",
  paused: "Resume the walkthrough",
  manual: "Play the walkthrough from here",
  done: "Play the walkthrough again",
}

function StepNav({
  open,
  go,
  holdFocus = false,
  mode,
  onPlay,
  playRef,
}: {
  open: number
  go: (i: number) => void
  /** Laptop layout: Back vanishes on step 1, so hand its focus to Next. */
  holdFocus?: boolean
  /** Omitted when motion is reduced: then there is nothing to play. */
  mode?: Mode
  onPlay?: () => void
  playRef?: (el: HTMLButtonElement | null) => void
}) {
  const last = open === STEPS.length - 1
  const next = useRef<HTMLButtonElement>(null)
  return (
    <div className="flex items-center gap-2.5">
      <div className="mr-auto flex items-center gap-3">
        {mode && onPlay && (
          <button
            ref={playRef}
            type="button"
            data-autoplay
            onClick={onPlay}
            aria-label={PLAY_LABEL[mode]}
            title={PLAY_LABEL[mode]}
            className="inline-flex size-11 shrink-0 items-center justify-center rounded-full text-ink-soft ring-1 ring-line transition-colors hover:text-ink"
          >
            {mode === "auto" ? (
              <Pause className="size-4" aria-hidden />
            ) : (
              <Play className="size-4" aria-hidden />
            )}
          </button>
        )}
        <span className="hidden text-sm text-ink-soft sm:inline">
          Step {open + 1} of {STEPS.length}
        </span>
      </div>
      {open > 0 && (
        <button
          type="button"
          onClick={() => {
            go(open - 1)
            if (holdFocus && open === 1)
              requestAnimationFrame(() => next.current?.focus())
          }}
          className="inline-flex h-11 items-center gap-1.5 rounded-xl px-4 text-sm font-semibold text-ink-soft ring-1 ring-line transition-colors hover:text-ink"
        >
          <ArrowLeft className="size-4" aria-hidden />
          Back
        </button>
      )}
      <button
        ref={next}
        type="button"
        onClick={() => go(last ? 0 : open + 1)}
        className="inline-flex h-11 items-center gap-1.5 rounded-xl bg-ink px-4 text-sm font-semibold text-paper transition-[background-color,transform] hover:bg-ink/90 active:scale-[0.97]"
      >
        {last ? (
          <>
            <RotateCcw className="size-4" aria-hidden />
            Start again
          </>
        ) : (
          <>
            Next step
            <ArrowRight className="size-4" aria-hidden />
          </>
        )}
      </button>
    </div>
  )
}

export function InstallSteps() {
  const [open, setOpen] = useState(0)
  const ref = useRef<HTMLDivElement>(null)
  const inView = useInView(ref, { amount: 0.2 })
  const still = useReducedMotion() ?? false
  const wide = useMediaQuery("(min-width: 1024px)")
  const [mode, setMode] = useState<Mode>("auto")
  // The step whose picture finished in automatic mode (this run), if any.
  const [finished, setFinished] = useState<number | null>(null)
  // Goes up whenever the open step's picture should start from the beginning.
  const [runKey, setRunKey] = useState(0)
  const playing = inView && !still && mode !== "paused"
  const stateOf = (i: number) =>
    i < open ? "done" : i === open ? "open" : "later"

  const show = (i: number, restart: boolean) => {
    setFinished(null)
    if (restart) setRunKey((k) => k + 1)
    setOpen(i)
  }

  // The visitor took over: whatever was pending is cancelled (the hold
  // timer below depends on `mode`), and nothing moves on by itself.
  const takeOver = () => {
    if (!still) setMode((m) => (m === "paused" ? m : "manual"))
  }
  const navigate = (i: number) => {
    takeOver()
    if (i !== open) show(i, true)
  }

  // A picture finished in automatic mode: the last one ends the walkthrough;
  // otherwise the hold below moves on.
  const done = (i: number) => {
    if (i !== open || mode !== "auto") return
    setFinished(i)
    if (i === STEPS.length - 1) setMode("done")
  }

  // Folding list: if focus is on the play control when a step folds shut by
  // itself, it moves to the same control in the step that opens.
  const plays = useRef<(HTMLButtonElement | null)[]>([])
  const handOff = useRef(false)

  // Hold the finished step, then open the next one. One timer at most: any
  // change (manual navigation, pause, scrolling away) cancels it.
  useEffect(() => {
    if (still || mode !== "auto" || finished !== open || !inView)
      return undefined
    if (open >= STEPS.length - 1) return undefined
    const id = window.setTimeout(() => {
      handOff.current =
        !wide && plays.current.includes(document.activeElement as never)
      setFinished(null)
      setRunKey((k) => k + 1)
      setOpen(open + 1)
    }, HOLD_MS)
    return () => window.clearTimeout(id)
  }, [still, mode, finished, open, inView, wide])

  useEffect(() => {
    if (!handOff.current) return
    handOff.current = false
    plays.current[open]?.focus({ preventScroll: true })
  }, [open])

  const onPlay = () => {
    if (mode === "auto") return setMode("paused")
    if (mode === "paused") return setMode("auto")
    // From a step the visitor chose, or from the start once it has finished.
    if (mode === "done") {
      moved.current = !wide
      show(0, true)
    } else show(open, true)
    setMode("auto")
  }

  // Folding list: Back and Next live inside the step that closes, so after
  // either one, focus goes to the opened step's title, and once the fold has
  // finished that title is brought into view if it's out of sight.
  const titles = useRef<(HTMLButtonElement | null)[]>([])
  const moved = useRef(false)
  const goFromNav = (i: number) => {
    moved.current = true
    navigate(i)
  }
  useEffect(() => {
    if (!moved.current) return undefined
    moved.current = false
    const title = titles.current[open]
    title?.focus({ preventScroll: true })
    const id = window.setTimeout(() => {
      if (!title) return
      const r = title.getBoundingClientRect()
      const header =
        document.querySelector("header")?.getBoundingClientRect().bottom ?? 0
      if (r.top < header || r.bottom > window.innerHeight)
        title.scrollIntoView({
          block: "start",
          behavior: still ? "auto" : "smooth",
        })
    }, FOLD_MS + 50)
    return () => window.clearTimeout(id)
  }, [open, still])

  const run = (i: number): Run => ({
    once: mode !== "manual",
    runKey,
    onDone: () => done(i),
  })
  const control = still ? {} : { mode, onPlay }
  // Copying the command, following a link or selecting text in a step.
  const interacting = {
    onPointerDownCapture: takeOver,
    onKeyDownCapture: takeOver,
  }

  return (
    <div
      ref={ref}
      data-walkthrough
      data-step={open}
      data-mode={still ? "off" : mode}
      data-complete={finished === open ? "yes" : "no"}
      className="mx-auto mt-14 max-w-6xl"
    >
      {wide ? (
        <div className="grid grid-cols-[minmax(0,0.85fr)_minmax(0,1.15fr)] items-start gap-7">
          <ol className="flex flex-col gap-1">
            {STEPS.map((step, i) => (
              <li key={step.title}>
                <button
                  type="button"
                  aria-current={i === open ? "step" : undefined}
                  onClick={() => navigate(i)}
                  className={cn(
                    "flex w-full items-start gap-3.5 rounded-[1.25rem] px-[18px] pt-[18px] pb-5 text-left transition-[background-color,box-shadow] duration-500",
                    i === open
                      ? "bg-card shadow-[0_14px_30px_-22px_rgb(42_28_21/0.45),0_0_0_1px_rgb(42_28_21/0.12)]"
                      : "hover:bg-card/50"
                  )}
                >
                  <Badge i={i} state={stateOf(i)} />
                  <span>
                    <span
                      className={cn(
                        "mt-1.5 block text-lg font-semibold transition-colors",
                        i === open ? "text-ink" : "text-ink-soft"
                      )}
                    >
                      {step.title}
                    </span>
                    <span className="mt-1.5 block leading-relaxed text-pretty text-ink-soft">
                      {step.desc}
                    </span>
                  </span>
                </button>
              </li>
            ))}
          </ol>
          <div className="flex flex-col gap-5 rounded-[1.75rem] bg-card p-6 ring-1 ring-line">
            {/* All three stay in place, one on top of another, so the card keeps its height. */}
            <div className="grid [&>*]:[grid-area:1/1]">
              {STEPS.map(({ title, Art, note }, i) => (
                <motion.div
                  key={title}
                  data-art={i}
                  inert={i !== open}
                  initial={false}
                  animate={{
                    opacity: i === open ? 1 : 0,
                    x: i === open ? 0 : i < open ? -18 : 18,
                  }}
                  transition={{ duration: 0.3, delay: i === open ? 0.12 : 0 }}
                  className={cn(
                    "flex flex-col gap-4",
                    i !== open && "pointer-events-none"
                  )}
                  {...interacting}
                >
                  <Art
                    playing={playing && i === open}
                    still={still}
                    run={run(i)}
                  />
                  {note && (
                    <p className="leading-relaxed text-pretty text-ink-soft">
                      {note}
                    </p>
                  )}
                </motion.div>
              ))}
            </div>
            <StepNav open={open} go={navigate} holdFocus {...control} />
          </div>
        </div>
      ) : (
        <ol className="flex flex-col gap-2.5">
          {STEPS.map(({ title, Art, note }, i) => (
            <li
              key={title}
              className="overflow-hidden rounded-[1.4rem] bg-card ring-1 ring-line"
            >
              <button
                ref={(el) => {
                  titles.current[i] = el
                }}
                type="button"
                aria-expanded={i === open}
                onClick={() => navigate(i)}
                className="flex w-full items-center gap-3 px-4 py-3.5 text-left"
              >
                <Badge i={i} state={stateOf(i)} />
                <span
                  className={cn(
                    "font-semibold",
                    i === open ? "text-ink" : "text-ink-soft"
                  )}
                >
                  {title}
                </span>
              </button>
              <AnimatePresence initial={false}>
                {i === open && (
                  <motion.div
                    key="open"
                    initial={{ height: 0, opacity: 0 }}
                    animate={{ height: "auto", opacity: 1 }}
                    exit={{ height: 0, opacity: 0 }}
                    transition={{
                      duration: FOLD_MS / 1000,
                      ease: [0.65, 0, 0.35, 1],
                    }}
                  >
                    <div className="flex flex-col gap-3.5 px-4 pt-0.5 pb-[18px]">
                      <div
                        data-art={i}
                        className="flex flex-col gap-3.5"
                        {...interacting}
                      >
                        <Art playing={playing} still={still} run={run(i)} />
                        {note && (
                          <p className="text-[15px] leading-relaxed text-pretty text-ink-soft">
                            {note}
                          </p>
                        )}
                      </div>
                      <StepNav
                        open={open}
                        go={goFromNav}
                        playRef={(el) => {
                          plays.current[i] = el
                        }}
                        {...control}
                      />
                    </div>
                  </motion.div>
                )}
              </AnimatePresence>
            </li>
          ))}
        </ol>
      )}
    </div>
  )
}
