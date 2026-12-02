import { Pause, Play, RotateCcw } from "lucide-react"
import {
  animate,
  cubicBezier,
  easeInOut,
  motion,
  useMotionValueEvent,
  useTransform,
  type MotionValue,
} from "motion/react"
import { useLayoutEffect, useRef, useState } from "react"

import { BrandLockup } from "@/components/site/brand-lockup"

import { rememberIntro } from "./intro-session"
import {
  AI_FLIP,
  AI_FLIP_STARTS,
  AI_NAMES,
  BRAND_IN,
  BRAND_OUT,
  BRAND_START,
  FADE,
  INTRO_END,
  PAGE_START,
  PAGE_VISIBLE,
  QUIET_EASE,
  SCENES,
  SUPPORT_DELAY,
  TAGLINE,
  type StoryScene,
} from "./story"
import "./cinematic-intro.css"

const flipEase = cubicBezier(0.16, 1, 0.3, 1)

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
    const scene = SCENES.find(
      ({ start, end }) => seconds >= start && seconds < end
    )
    const message = scene
      ? [
          scene.headline,
          scene.support,
          scene.ai ? "ChatGPT, Claude, or Gemini." : "",
        ]
          .filter(Boolean)
          .join(" ")
      : seconds < PAGE_START
        ? `Transclip. ${TAGLINE}`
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
            {SCENES.map((scene) => (
              <Scene key={scene.headline} scene={scene} time={time} />
            ))}
            <Finale time={time} />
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

function Scene({
  scene,
  time,
}: {
  scene: StoryScene
  time: MotionValue<number>
}) {
  const { start, end, headline, support, ai } = scene
  const sentenceBreak = ai ? headline.indexOf(". ") + 1 : 0
  const headlineOpacity = useTransform(
    time,
    [start, start + FADE, end - FADE, end],
    [0, 1, 1, 0],
    {
      ease: easeInOut,
    }
  )
  const supportOpacity = useTransform(
    time,
    [start + SUPPORT_DELAY, start + SUPPORT_DELAY + FADE, end - FADE, end],
    [0, 1, 1, 0],
    {
      ease: easeInOut,
    }
  )
  return (
    <section className="cinematic-scene">
      <motion.h2 style={{ opacity: headlineOpacity }}>
        {sentenceBreak ? (
          <>
            <span>{headline.slice(0, sentenceBreak)}</span>{" "}
            <span>{headline.slice(sentenceBreak + 1)}</span>
          </>
        ) : (
          headline
        )}
      </motion.h2>
      {support &&
        (ai ? (
          <motion.div
            className="cinematic-support cinematic-ai-line"
            style={{ opacity: supportOpacity }}
          >
            <span>{support}</span>
            <div className="cinematic-ai-box">
              {AI_NAMES.map(({ name, colour }, index) => (
                <AIName
                  key={name}
                  {...{
                    name,
                    colour,
                    index,
                    start,
                    duration: scene.duration,
                    time,
                  }}
                />
              ))}
            </div>
          </motion.div>
        ) : (
          <motion.p
            className="cinematic-support"
            style={{ opacity: supportOpacity }}
          >
            {support}
          </motion.p>
        ))}
    </section>
  )
}

function AIName({
  name,
  colour,
  index,
  start,
  duration,
  time,
}: {
  name: string
  colour: string
  index: number
  start: number
  duration: number
  time: MotionValue<number>
}) {
  const enter = start + (AI_FLIP_STARTS[index - 1] ?? -AI_FLIP)
  const exit = start + (AI_FLIP_STARTS[index] ?? duration)
  const stops = [enter, enter + AI_FLIP, exit, exit + AI_FLIP]
  const opacity = useTransform(time, stops, [0, 1, 1, 0], { ease: flipEase })
  const y = useTransform(time, stops, ["85%", "0%", "0%", "-85%"], {
    ease: flipEase,
  })
  const rotateX = useTransform(time, stops, [-45, 0, 0, 45], {
    ease: flipEase,
  })

  return (
    <motion.span className="cinematic-ai-name" style={{ opacity, y, rotateX }}>
      <span className="cinematic-ai-dot" style={{ backgroundColor: colour }} />
      {name}
    </motion.span>
  )
}

function Finale({ time }: { time: MotionValue<number> }) {
  const stops = [BRAND_START, BRAND_IN, BRAND_OUT, PAGE_START + 0.65]
  const opacity = useTransform(time, stops, [0, 1, 1, 0], { ease: easeInOut })
  const scale = useTransform(time, stops, [0.94, 1, 1, 0.94], {
    ease: [cubicBezier(...QUIET_EASE), (value) => value, easeInOut],
  })
  return (
    <motion.div
      className="cinematic-scene cinematic-finale"
      style={{ opacity, scale }}
    >
      <div className="cinematic-brand">
        <BrandLockup />
      </div>
      <p className="cinematic-support">{TAGLINE}</p>
    </motion.div>
  )
}

function ReadingView() {
  return (
    <div
      className="cinematic-reading"
      role="region"
      aria-label="Introduction story"
      tabIndex={0}
    >
      {SCENES.map(({ headline, support, ai }) => (
        <section key={headline}>
          <h2>{headline}</h2>
          {support && (
            <p>
              {support}
              {ai && " ChatGPT, Claude, or Gemini."}
            </p>
          )}
        </section>
      ))}
      <div className="cinematic-finale">
        <div className="cinematic-brand">
          <BrandLockup />
        </div>
        <p>{TAGLINE}</p>
      </div>
    </div>
  )
}
