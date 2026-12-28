import { Check, Laptop, Link2, Play } from "lucide-react"
import {
  AnimatePresence,
  motion,
  useInView,
  useReducedMotion,
} from "motion/react"
import { useEffect, useRef, useState, type RefObject } from "react"

import { TIMING } from "@/content/demo-pacing"
import { SOURCES, type SourceId } from "@/content/transclip"
import { opening } from "@/recordings"
import { useMediaQuery } from "@/lib/use-media-query"
import { cn } from "@/lib/utils"

import { InlineCode, Reveal, SectionHeading } from "./bits"

/** `short` is for phones, where the three sit side by side. */
const CASES: { id: SourceId; label: string; short: string }[] = [
  { id: "captions", label: "has captions", short: "Has captions" },
  {
    id: "auto",
    label: "only has an auto transcript",
    short: "Only an auto transcript",
  },
  { id: "mac", label: "has no text at all", short: "No text at all" },
]

type CardState = "waiting" | "checking" | "skipped" | "used" | "spare"

const TINT: Record<SourceId, string> = {
  captions: "bg-blush",
  auto: "bg-sky",
  mac: "bg-sage",
}

/**
 * The animated explanation: a link is offered to each source in turn,
 * and the first one that has the words is used.
 */
export function HowItWorks() {
  const still = useReducedMotion() ?? false
  const section = useRef<HTMLDivElement>(null)
  const inView = useInView(section, { amount: 0.35 })

  // `target` is the kind of video chosen; `probe` is the step being tried.
  const [target, setTarget] = useState(0)
  const [probe, setProbe] = useState(0)
  const [auto, setAuto] = useState(true)
  // Goes up with every choice made by hand, to restart the wait below.
  const [picks, setPicks] = useState(0)

  // Someone picked a kind of video: show its answer at once, without
  // stepping through the sources before it, and stop playing for a while.
  const choose = (index: number) => {
    setAuto(false)
    setPicks((n) => n + 1)
    setTarget(index)
    setProbe(index)
  }

  // Left alone for a while after a pick, it plays by itself again.
  useEffect(() => {
    if (auto) return undefined
    const id = window.setTimeout(() => setAuto(true), TIMING.explainerResume)
    return () => window.clearTimeout(id)
  }, [auto, picks])

  const wide = useMediaQuery("(min-width: 1024px)")
  const list = useRef<HTMLOListElement>(null)
  useNoShrink(list, !wide)
  const step = still ? target : Math.min(probe, target)
  const settled = step === target

  useEffect(() => {
    if (still || !inView) return undefined
    if (probe < target) {
      const id = window.setTimeout(
        () => setProbe((p) => p + 1),
        TIMING.explainerStep
      )
      return () => window.clearTimeout(id)
    }
    if (!auto) return undefined
    const id = window.setTimeout(() => {
      // The next kind of video carries on from the source in use: that one
      // comes back empty and the link moves on. Only the wrap back to the
      // first kind starts from the top.
      const next = (target + 1) % CASES.length
      setTarget(next)
      if (next === 0) setProbe(0)
    }, TIMING.explainerHold)
    return () => window.clearTimeout(id)
  }, [still, inView, probe, target, auto])

  const stateOf = (i: number): CardState => {
    if (i < step) return "skipped"
    if (i === step) return settled ? "used" : "checking"
    return settled ? "spare" : "waiting"
  }

  return (
    <section id="how" className="bg-paper-deep px-5 py-20 sm:px-8 lg:py-28">
      <SectionHeading eyebrow="How it works" title="Where the words come from">
        Transclip takes the first of these that works. A podcast episode has
        two: the transcript its publisher put out, if there's a good one, and
        then the last.
      </SectionHeading>

      <Reveal className="mt-10 flex flex-col items-center justify-center gap-x-3 gap-y-2 sm:flex-row sm:flex-wrap">
        <span id="case-label" className="text-base font-medium text-ink-soft">
          Say the video
        </span>
        <div
          role="group"
          aria-labelledby="case-label"
          className="grid w-full grid-cols-3 gap-1 rounded-[1.1rem] bg-card p-1 ring-1 ring-line sm:flex sm:w-auto sm:flex-wrap sm:justify-center sm:rounded-full"
        >
          {CASES.map((c, i) => (
            <button
              key={c.id}
              type="button"
              aria-pressed={i === target}
              onClick={() => choose(i)}
              className={cn(
                "relative rounded-[0.85rem] px-1.5 py-2 text-[13px] leading-tight font-medium transition-colors sm:rounded-full sm:px-4 sm:text-sm",
                i === target ? "text-paper" : "text-ink-soft hover:text-ink"
              )}
            >
              {i === target && (
                <motion.span
                  layoutId="picked-case"
                  className="absolute inset-0 rounded-[0.85rem] bg-ink sm:rounded-full"
                  transition={{ type: "spring", stiffness: 420, damping: 34 }}
                />
              )}
              <span className="relative hidden sm:inline">{c.label}</span>
              <span className="relative sm:hidden">{c.short}</span>
            </button>
          ))}
        </div>
      </Reveal>

      <div ref={section} className="mx-auto mt-12 max-w-6xl">
        {wide ? (
          <div className="grid grid-cols-[minmax(0,1fr)_minmax(0,1fr)] items-center gap-8">
            <ol className="flex flex-col gap-1">
              {SOURCES.map((source, i) => {
                const state = stateOf(i)
                return (
                  <li
                    key={source.id}
                    className={cn(
                      "flex items-start gap-4 rounded-[1.25rem] px-5 py-4 transition-[background-color,box-shadow] duration-500",
                      i === step &&
                        "bg-card shadow-[0_14px_30px_-22px_rgb(42_28_21/0.45),0_0_0_1px_rgb(42_28_21/0.12)]"
                    )}
                  >
                    <span className="font-display text-4xl leading-none font-medium text-coral-deep">
                      {i + 1}
                    </span>
                    <div className="min-w-0 flex-1">
                      <div className="flex items-start justify-between gap-3">
                        <h3
                          className={cn(
                            "text-lg leading-snug font-semibold transition-colors duration-500",
                            state === "spare" && "text-ink-soft"
                          )}
                        >
                          {source.name}
                        </h3>
                        <StateChip
                          state={state}
                          last={i === SOURCES.length - 1}
                        />
                      </div>
                      <p className="mt-1 text-ink-soft">{source.blurb}</p>
                    </div>
                  </li>
                )
              })}
            </ol>
            <div className="relative rounded-[1.75rem] bg-card p-6 shadow-[0_30px_60px_-30px_rgb(42_28_21/0.45)] ring-1 ring-line">
              <span className="absolute -top-4 left-6 z-10 inline-flex items-center gap-1.5 rounded-full bg-ink px-3 py-1.5 font-mono text-xs text-paper shadow-lg">
                <Link2 className="size-3.5" aria-hidden />
                youtu.be/…
              </span>
              <AnimatePresence mode="wait" initial={false}>
                <motion.div
                  key={step}
                  initial={{ opacity: 0, y: 8 }}
                  animate={{ opacity: 1, y: 0 }}
                  exit={{ opacity: 0, y: -8 }}
                  transition={{ duration: 0.25 }}
                >
                  <SourceArt
                    index={step}
                    state={stateOf(step)}
                    still={still}
                    inView={inView}
                    tall
                  />
                </motion.div>
              </AnimatePresence>
              <StatusLine
                state={stateOf(step)}
                last={step === SOURCES.length - 1}
                className="mt-5"
              />
            </div>
          </div>
        ) : (
          <ol ref={list} className="flex flex-col gap-2.5">
            {SOURCES.map((source, i) => {
              const state = stateOf(i)
              return (
                <li
                  key={source.id}
                  className={cn(
                    "overflow-hidden rounded-[1.4rem] bg-card ring-1 ring-line"
                  )}
                >
                  <div className="flex items-center gap-3 px-4 py-3.5">
                    <span className="font-display text-3xl leading-none font-medium text-coral-deep">
                      {i + 1}
                    </span>
                    <h3
                      className={cn(
                        "min-w-0 flex-1 leading-snug font-semibold transition-colors duration-500",
                        state === "spare" && "text-ink-soft"
                      )}
                    >
                      {source.name}
                    </h3>
                    <StateChip state={state} last={i === SOURCES.length - 1} />
                  </div>
                  <AnimatePresence initial={false}>
                    {i === step && (
                      <motion.div
                        key="open"
                        initial={{ height: 0, opacity: 0 }}
                        animate={{ height: "auto", opacity: 1 }}
                        exit={{ height: 0, opacity: 0 }}
                        transition={{ duration: 0.4, ease: [0.65, 0, 0.35, 1] }}
                      >
                        <div className="flex flex-col gap-3 px-4 pb-4">
                          <SourceArt
                            index={i}
                            state={state}
                            still={still}
                            inView={inView}
                          />
                          {/* All three descriptions share one space (only this
                              one shows), so every step opens to the same height. */}
                          <div className="grid [&>*]:[grid-area:1/1]">
                            {SOURCES.map((other, k) => (
                              <p
                                key={other.id}
                                aria-hidden={k !== i}
                                className={cn(
                                  "text-[15px] text-ink-soft",
                                  k !== i && "invisible"
                                )}
                              >
                                {other.blurb}
                              </p>
                            ))}
                          </div>
                        </div>
                      </motion.div>
                    )}
                  </AnimatePresence>
                </li>
              )
            })}
          </ol>
        )}
      </div>

      <Reveal className="mx-auto mt-14 grid max-w-4xl gap-4 text-base text-ink-soft sm:grid-cols-2">
        <p className="rounded-2xl bg-paper p-5 ring-1 ring-line">
          <strong className="font-semibold text-ink">
            Want a fresh transcript made on your Mac?
          </strong>{" "}
          Use <InlineCode>transclip -t</InlineCode> to skip the site's captions
          and automatic transcript and go straight to step 3: NVIDIA's Parakeet
          speech model transcribes the audio on your Mac. English only.
        </p>
        <p className="rounded-2xl bg-paper p-5 ring-1 ring-line">
          <strong className="font-semibold text-ink">
            It knows when to stop asking.
          </strong>{" "}
          If YouTube says captions were asked for too often, Transclip goes
          straight to step 3 for the next 30 minutes rather than asking again.
        </p>
      </Reveal>
    </section>
  )
}

/**
 * Lets `ref`'s box grow but never shrink while its width stays the same.
 * Every step of the folding list opens to the same height, but the closing
 * step starts a frame before the opening one, which would make the page below
 * dip and spring back each time.
 */
function useNoShrink(ref: RefObject<HTMLElement | null>, active: boolean) {
  useEffect(() => {
    const el = ref.current
    if (!el || !active) return undefined
    let width = -1
    const fit = () => {
      if (el.clientWidth !== width) {
        width = el.clientWidth
        el.style.minHeight = ""
      }
      const height = el.getBoundingClientRect().height
      if (height > (parseFloat(el.style.minHeight) || 0))
        el.style.minHeight = `${height}px`
    }
    const watch = new ResizeObserver(fit)
    watch.observe(el)
    fit()
    return () => {
      watch.disconnect()
      el.style.minHeight = ""
    }
  }, [ref, active])
}

/** One source's little scene, in its tint; grey once that source has come back empty. */
function SourceArt({
  index,
  state,
  still,
  inView,
  tall = false,
}: {
  index: number
  state: CardState
  still: boolean
  inView: boolean
  tall?: boolean
}) {
  const id = SOURCES[index].id
  const playing = state === "used" && !still && inView
  return (
    // A picture of what the list beside it says, so screen readers skip it.
    <div
      aria-hidden
      className={cn(
        "relative overflow-hidden rounded-2xl p-4 transition-[filter] duration-500",
        tall ? "h-56" : "h-44",
        TINT[id],
        state === "skipped" && "grayscale-[0.85]"
      )}
    >
      {id === "captions" && <CaptionsArt playing={playing} />}
      {id === "auto" && <AutoArt playing={playing} />}
      {id === "mac" && <MacArt playing={playing} />}
    </div>
  )
}

/** What happened at a source, as Transclip would print it. */
function StatusLine({
  state,
  last,
  className,
}: {
  state: CardState
  last: boolean
  className?: string
}) {
  return (
    <p
      aria-hidden
      className={cn(
        "flex min-h-11 items-center gap-2 rounded-xl px-3.5 py-2.5 font-mono text-xs transition-colors duration-500",
        state === "used" ? "bg-term text-term-ink" : "bg-ink/[0.07] text-ink",
        className
      )}
    >
      {state === "used" && (
        <>
          <Check className="size-3.5 shrink-0 text-term-green" aria-hidden />
          <span className="rounded-sm bg-term-green px-1.5 font-bold text-term">
            USED
          </span>
        </>
      )}
      {state === "skipped" && <span>✗ none</span>}
      {state === "checking" && <span>checking…</span>}
      {state === "waiting" && <span>{last ? "if needed" : "waiting"}</span>}
      {state === "spare" && <span>not needed</span>}
    </p>
  )
}

/** The same, as a small label beside the source's name. */
function StateChip({ state, last }: { state: CardState; last: boolean }) {
  const [text, look] = {
    used: ["✓ Used", "bg-sage-deep text-white"],
    skipped: ["✗ None", "bg-ink/[0.08] text-ink-soft"],
    checking: ["Checking…", "bg-coral/15 text-coral-deep"],
    waiting: [last ? "If needed" : "Waiting", "bg-ink/[0.05] text-ink-soft"],
    spare: ["Not needed", "bg-ink/[0.05] text-ink-soft"],
  }[state]
  return (
    <span
      className={cn(
        // One width on phones, so a new label never re-wraps the title beside it.
        "inline-flex shrink-0 justify-center rounded-full px-2.5 py-0.5 text-xs font-semibold whitespace-nowrap transition-colors duration-500 max-lg:w-24 max-lg:px-2",
        look
      )}
    >
      {text}
    </span>
  )
}

/** Counts up while `playing`, so a little scene can loop. */
function useLoop(playing: boolean, ms: number) {
  const [turn, setTurn] = useState(0)
  useEffect(() => {
    if (!playing) return undefined
    const id = window.setInterval(() => setTurn((t) => t + 1), ms)
    return () => window.clearInterval(id)
  }, [playing, ms])
  return turn
}

function Words({
  text,
  playing,
  turn,
  step = 0.16,
}: {
  text: string
  playing: boolean
  turn: number
  step?: number
}) {
  const words = text.split(" ")
  return (
    <span key={playing ? turn : "still"}>
      {words.map((word, i) => (
        <motion.span
          key={i}
          initial={playing ? { opacity: 0 } : false}
          animate={{ opacity: 1 }}
          transition={{ delay: 0.25 + i * step, duration: 0.15 }}
        >
          {word}{" "}
        </motion.span>
      ))}
    </span>
  )
}

/** A little video with a caption being spoken. */
function CaptionsArt({ playing }: { playing: boolean }) {
  const turn = useLoop(playing, 4200)
  return (
    <div className="relative h-full overflow-hidden rounded-xl bg-term">
      <span className="absolute top-2.5 left-2.5 rounded border border-term-ink/50 px-1 text-[10px] leading-4 font-bold text-term-ink">
        CC
      </span>
      <span className="absolute top-1/2 left-1/2 grid size-10 -translate-x-1/2 -translate-y-[85%] place-items-center rounded-full bg-term-ink/15">
        <Play className="size-4 fill-term-ink text-term-ink" aria-hidden />
      </span>
      <p className="absolute inset-x-3 bottom-5 text-center">
        <span className="rounded bg-black/55 box-decoration-clone px-2 py-1 text-xs leading-6 font-medium text-white">
          <Words text={opening("captions", 11)} playing={playing} turn={turn} />
        </span>
      </p>
      <span className="absolute inset-x-3 bottom-2 h-0.5 overflow-hidden rounded-full bg-term-ink/20">
        <motion.span
          key={playing ? turn : "still"}
          initial={playing ? { width: "8%" } : false}
          animate={{ width: playing ? "62%" : "36%" }}
          transition={{ duration: 4, ease: "linear" }}
          className="block h-full bg-coral"
        />
      </span>
    </div>
  )
}

/** YouTube's own transcript, with the punctuation Transclip looks for. */
function AutoArt({ playing }: { playing: boolean }) {
  const turn = useLoop(playing, 4200)
  const text = opening("auto", 12)
  const parts = text.split(/([,.])/)
  let marks = 0
  return (
    <div className="flex h-full flex-col justify-between rounded-xl bg-card p-3.5 ring-1 ring-sky-deep/15">
      <span className="self-start rounded-full bg-sky px-2 py-0.5 text-[10px] font-semibold tracking-wide text-sky-deep uppercase">
        Auto-generated
      </span>
      <p key={playing ? turn : "still"} className="text-[13px] leading-relaxed">
        {parts.map((part, i) => {
          if (part !== "," && part !== ".") return <span key={i}>{part}</span>
          const order = marks++
          return (
            <motion.span
              key={i}
              initial={playing ? { scale: 1 } : false}
              animate={{ scale: playing ? [1, 1.9, 1.25] : 1.25 }}
              transition={{ delay: 0.4 + order * 0.35, duration: 0.45 }}
              className="relative mx-px inline-block px-0.5 font-bold text-sky-deep"
            >
              {/* The highlight is its own layer, so its colour follows the scheme. */}
              <motion.span
                aria-hidden
                initial={playing ? { opacity: 0 } : false}
                animate={{ opacity: 0.18 }}
                transition={{ delay: 0.4 + order * 0.35, duration: 0.45 }}
                className="absolute inset-0 rounded bg-sky-deep"
              />
              <span className="relative">{part}</span>
            </motion.span>
          )
        })}
      </p>
      <span className="inline-flex items-center gap-1 text-xs font-semibold text-sky-deep">
        <Check className="size-3.5" aria-hidden />
        Has punctuation
      </span>
    </div>
  )
}

/** Sound going in, words coming out, all inside the Mac. */
function MacArt({ playing }: { playing: boolean }) {
  const turn = useLoop(playing, 4600)
  const bars = [
    0.5, 0.85, 0.4, 1, 0.65, 0.9, 0.35, 0.75, 1, 0.55, 0.8, 0.45, 0.95, 0.6,
    0.3, 0.7,
  ]
  return (
    <div className="flex h-full flex-col justify-between rounded-xl bg-card p-3.5 ring-1 ring-sage-deep/15">
      <span className="inline-flex items-center gap-1.5 self-start rounded-full bg-sage px-2 py-0.5 text-[10px] font-semibold tracking-wide text-sage-deep uppercase">
        <Laptop className="size-3" aria-hidden />
        On your Mac
      </span>
      <div className="flex h-9 items-center gap-[3px]" aria-hidden>
        {bars.map((h, i) => (
          <span
            key={i}
            style={{
              height: `${h * 100}%`,
              animationDelay: `${(i % 6) * -0.17}s`,
              animationPlayState: playing ? "running" : "paused",
            }}
            className="w-1.5 origin-center rounded-full bg-sage-deep/70 motion-safe:animate-wave"
          />
        ))}
      </div>
      <p className="text-[13px] leading-snug">
        <Words
          text={opening("mac", 11)}
          playing={playing}
          turn={turn}
          step={0.2}
        />
      </p>
    </div>
  )
}
