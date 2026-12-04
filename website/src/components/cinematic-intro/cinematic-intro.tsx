import { Pause, Play, RotateCcw } from "lucide-react"
import {
  animate,
  easeInOut,
  motion,
  useMotionValueEvent,
  useTransform,
  type MotionValue,
} from "motion/react"
import { useLayoutEffect, useRef, useState, type ReactNode } from "react"

import { BrandLockup } from "@/components/site/brand-lockup"

import { rememberIntro } from "./intro-session"
import {
  CLOSING,
  EXAMPLE,
  FADE,
  INTRO_END,
  MOMENTS,
  PAGE_START,
  PAGE_VISIBLE,
  STATES,
  STEPS,
  STORY_END,
  captionAt,
  lettersTyped,
  statesReached,
} from "./story"
import "./cinematic-intro.css"

type Playback = ReturnType<typeof animate>

function pauseOnFrame(playback: Playback) {
  // Motion pauses against wall time by default. Hold the last rendered
  // frame so a flip or the logo cannot move a fraction after pressing Pause.
  const position = playback.time
  playback.pause()
  playback.time = position
}

type Props = {
  time: MotionValue<number>
  still: boolean
  onClose: () => void
}

export function CinematicIntro({ time, still, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null)
  const skip = useRef<HTMLButtonElement>(null)
  const clock = useRef<Playback | null>(null)
  const [paused, setPaused] = useState(false)
  const [run, setRun] = useState(0)
  const lastAnnouncement = useRef("")
  const [announcement, setAnnouncement] = useState("")

  const background = useTransform(time, [PAGE_START, PAGE_VISIBLE], [1, 0], {
    ease: easeInOut,
  })

  useMotionValueEvent(time, "change", (seconds) => {
    const step = STEPS[captionAt(seconds)]
    const message =
      seconds >= STORY_END
        ? ""
        : step
          ? `${step.headline} ${step.support}`
          : seconds >= MOMENTS.closing
            ? CLOSING.join(" ")
            : ""
    if (message !== lastAnnouncement.current) {
      lastAnnouncement.current = message
      setAnnouncement(message)
    }
  })

  useLayoutEffect(() => {
    const element = dialog.current
    if (!element) return

    const root = document.documentElement
    const scrollbarWidth = window.innerWidth - root.clientWidth
    try {
      element.showModal()
    } catch {
      onClose()
      return
    }

    // Reserve space for a permanent scrollbar on the site below the dialog.
    root.style.setProperty("--cinematic-scrollbar-width", `${scrollbarWidth}px`)
    rememberIntro()
    skip.current?.focus({ preventScroll: true })
    if (!still) window.scrollTo({ top: 0, behavior: "instant" })

    return () => {
      element.close()
      root.style.removeProperty("--cinematic-scrollbar-width")
    }
  }, [onClose, still])

  useLayoutEffect(() => {
    if (still) return

    time.jump(0)
    try {
      clock.current = animate(time, INTRO_END, {
        duration: INTRO_END,
        ease: "linear",
        onComplete: onClose,
      })
      if (document.hidden) pauseOnFrame(clock.current)
    } catch {
      onClose()
    }

    return () => {
      clock.current?.stop()
      clock.current = null
    }
  }, [onClose, run, still, time])

  useLayoutEffect(() => {
    if (still || paused) return

    // Keep reading time when a visitor switches tabs. A separate timeout lets
    // the site through if the animation stalls while the tab is visible.
    let timeout: number | undefined
    const sync = () => {
      window.clearTimeout(timeout)
      const playback = clock.current
      if (!playback) return
      if (document.hidden) {
        pauseOnFrame(playback)
      } else {
        playback.play()
        timeout = window.setTimeout(
          onClose,
          (INTRO_END - time.get() + 2) * 1000
        )
      }
    }

    sync()
    document.addEventListener("visibilitychange", sync)
    return () => {
      document.removeEventListener("visibilitychange", sync)
      window.clearTimeout(timeout)
    }
  }, [onClose, paused, run, still, time])

  const toggle = () => {
    const playback = clock.current
    if (!playback) return
    if (paused) playback.play()
    else pauseOnFrame(playback)
    setPaused(!paused)
  }

  const replay = () => {
    // Rewind first, so the picture starts again from its opening state.
    time.jump(0)
    setPaused(false)
    setRun((run) => run + 1)
  }

  return (
    <dialog
      ref={dialog}
      className="cinematic-intro"
      aria-label="Transclip introduction"
      onCancel={(event) => {
        event.preventDefault()
        onClose()
      }}
    >
      <motion.div
        className="cinematic-backdrop"
        style={still ? undefined : { opacity: background }}
      />
      {still ? (
        <ReadingView />
      ) : (
        <>
          <div className="cinematic-stage" aria-hidden="true">
            <Machine key={run} time={time} paused={paused} />
          </div>
          <p className="sr-only" aria-live="polite" aria-atomic="true">
            {announcement}
          </p>
        </>
      )}
      <div className="cinematic-controls">
        {!still && (
          <>
            <button type="button" onClick={toggle}>
              {paused ? <Play aria-hidden /> : <Pause aria-hidden />}
              {paused ? "Resume" : "Pause"}
            </button>
            <button type="button" onClick={replay}>
              <RotateCcw aria-hidden />
              Replay
            </button>
          </>
        )}
        <button ref={skip} type="button" onClick={onClose}>
          Skip to website
        </button>
      </div>
    </dialog>
  )
}

const icon = {
  viewBox: "0 0 24 24",
  fill: "none",
  stroke: "currentColor",
  strokeLinecap: "round",
  strokeLinejoin: "round",
} as const

function Tick() {
  return (
    <svg {...icon} strokeWidth={2.8}>
      <path d="M5 12.5l4.5 4.5L19 7" />
    </svg>
  )
}

function Lines() {
  return (
    <svg {...icon} strokeWidth={2.8}>
      <path d="M6 6h12M6 10h12M6 14h12M6 18h7" />
    </svg>
  )
}

function TranscriptChip({ className = "" }: { className?: string }) {
  return (
    <span className={`mi-chip ${className}`}>
      <Lines />
      Transcript
    </span>
  )
}

function caption(index: number, current: number) {
  return `mi-caption${index === current ? " is-on" : ""}${index < current ? " is-out" : ""}`
}

/**
 * The picture is drawn once and moves between states with CSS. Which states
 * are on comes from the shared clock, so Pause, Replay and the handover to
 * the site all stay in step with it.
 */
function Machine({
  time,
  paused,
}: {
  time: MotionValue<number>
  paused: boolean
}) {
  const [reached, setReached] = useState(() => statesReached(time.get()))
  const [current, setCurrent] = useState(() => captionAt(time.get()))
  const [letters, setLetters] = useState(() => lettersTyped(time.get()))

  useMotionValueEvent(time, "change", (seconds) => {
    setReached(statesReached(seconds))
    setCurrent(captionAt(seconds))
    setLetters(lettersTyped(seconds))
  })

  const opacity = useTransform(time, [STORY_END - FADE, STORY_END], [1, 0], {
    ease: easeInOut,
  })
  // Printing follows the clock itself, so it stops dead on Pause.
  const printed = useTransform(
    time,
    [MOMENTS.print, MOMENTS.printed - 0.1],
    ["-102%", "0%"]
  )

  const states = STATES.slice(0, reached)
  const sent = reached >= STATES.indexOf("sent") + 1
  const picture = ["mi-picture", ...states.map((state) => `is-${state}`)]
  if (paused) picture.push("is-paused")

  return (
    <motion.div className="mi-layout" style={{ opacity }}>
      <div className="mi-captions">
        {STEPS.map(({ headline, support }, index) => (
          <p key={headline} className={caption(index, current)}>
            <b>{headline}</b>
            <span>{support}</span>
          </p>
        ))}
        <p className={`${caption(STEPS.length, current)} mi-closing`}>
          <b>{CLOSING[0]}</b>
          <b>{CLOSING[1]}</b>
        </p>
      </div>

      <div className={picture.join(" ")}>
        {/* Transclip: video in, transcript out. */}
        <div className="mi-machine">
          <div className="mi-feed">
            <div className="mi-strip">
              {[0, 1, 2, 3, 4].map((frame) => (
                <div key={frame} className="mi-frame" />
              ))}
            </div>
          </div>
          <span className="mi-length">
            <b>{EXAMPLE.length}</b>
            of video
          </span>
          <div className="mi-slot">
            <span className="mi-brand">
              <BrandLockup />
            </span>
            <span className="mi-chip mi-copied">
              <Tick />
              Transcript copied
            </span>
          </div>
        </div>
        <div className="mi-out">
          <div className="mi-sheet">
            <motion.p className="mi-paper" style={{ y: printed }}>
              {EXAMPLE.transcript}
            </motion.p>
          </div>
        </div>

        {/* The visitor's own chatbot: a separate window. */}
        <div className="mi-window">
          <div className="mi-window-head">
            <span className="mi-avatar">
              <svg viewBox="0 0 24 24">
                <path d="M12 2c0 6 4 10 10 10-6 0-10 4-10 10 0-6-4-10-10-10 6 0 10-4 10-10z" />
              </svg>
            </span>
            <div>
              <b>Your chatbot</b>
              <span>{EXAMPLE.chatbots}</span>
            </div>
          </div>
          <div className="mi-window-body">
            <Bubble className="mi-asked">
              <TranscriptChip />
              <span>{EXAMPLE.question}</span>
            </Bubble>
            <Bubble className="mi-reply mi-thinking">
              <i />
              <i />
              <i />
            </Bubble>
            <Bubble className="mi-reply mi-answer">{EXAMPLE.answer}</Bubble>
            <div className="mi-follow-ups">
              {EXAMPLE.followUps.map((followUp) => (
                <span key={followUp}>{followUp}</span>
              ))}
            </div>
          </div>
          <div className="mi-input">
            <TranscriptChip />
            <span className="mi-typing">
              {sent ? "" : EXAMPLE.question.slice(0, letters)}
            </span>
            <span className="mi-send">
              <svg {...icon} strokeWidth={3}>
                <path d="M12 19V5M6 11l6-6 6 6" />
              </svg>
            </span>
          </div>
        </div>

        {/* The visitor: the Paste menu and their cursor. */}
        <span className="mi-paste">Paste</span>
        <svg className="mi-cursor" viewBox="0 0 24 24">
          <path d="M4 2.5l15.5 9-7 1.6 4 7.4-3.2 1.7-4-7.5L4 19.5z" />
        </svg>
      </div>
    </motion.div>
  )
}

function Bubble({
  className,
  children,
}: {
  className: string
  children: ReactNode
}) {
  return <div className={`mi-bubble ${className}`}>{children}</div>
}

function ReadingView() {
  return (
    <div
      className="cinematic-reading"
      role="region"
      aria-label="Introduction story"
      tabIndex={0}
    >
      {STEPS.map(({ headline, support }) => (
        <section key={headline}>
          <h2>{headline}</h2>
          <p>{support}</p>
        </section>
      ))}
      <div className="cinematic-finale">
        <div className="cinematic-brand">
          <BrandLockup />
        </div>
        <p>{CLOSING.join(" ")}</p>
      </div>
    </div>
  )
}
