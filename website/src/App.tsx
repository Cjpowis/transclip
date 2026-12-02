import { MotionConfig, useMotionValue } from "motion/react"
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react"

import { CinematicIntro } from "@/components/cinematic-intro/cinematic-intro"
import { canAutoplayIntro } from "@/components/cinematic-intro/intro-session"
import { useSiteEntrance } from "@/components/cinematic-intro/site-entrance"
import { INTRO_END } from "@/components/cinematic-intro/story"
import { Header, Hero } from "@/components/site/hero"
import { HowItWorks } from "@/components/site/how-it-works"
import { Footer, GoodToKnow, Install } from "@/components/site/install"
import { GoingFurther, Showcases } from "@/components/site/showcases"
import { useMediaQuery } from "@/lib/use-media-query"

function scrollToSection() {
  try {
    const id = decodeURIComponent(window.location.hash.slice(1))
    document.getElementById(id)?.scrollIntoView({ behavior: "instant" })
  } catch {
    // The fragment may contain malformed percent escapes.
  }
}

export function App() {
  const [open, setOpen] = useState(canAutoplayIntro)
  const [reading, setReading] = useState(false)
  const [cinematic, setCinematic] = useState(open)
  const reduceMotion = useMediaQuery("(prefers-reduced-motion: reduce)")
  const still = reduceMotion || reading
  const time = useMotionValue(open ? 0 : INTRO_END)
  const siteEntrance = useSiteEntrance(time)
  const entrance = open && cinematic ? siteEntrance : undefined
  const main = useRef<HTMLElement>(null)
  const replayTrigger = useRef<HTMLButtonElement | null>(null)
  const closed = useRef(false)
  const followFragment = useRef(false)

  const closeIntro = useCallback(() => {
    time.jump(INTRO_END)
    closed.current = true
    setOpen(false)
  }, [time])

  const replayIntro = (trigger: HTMLButtonElement) => {
    setReading(reduceMotion)
    replayTrigger.current = reduceMotion ? trigger : null
    if (!reduceMotion) {
      time.jump(0)
      setCinematic(true)
    }
    setOpen(true)
  }

  useLayoutEffect(scrollToSection, [])

  useLayoutEffect(() => {
    if (open || !closed.current) return
    closed.current = false
    if (followFragment.current) {
      followFragment.current = false
      scrollToSection()
    }
    const target = replayTrigger.current ?? main.current
    target?.focus({ preventScroll: true })
    replayTrigger.current = null
  }, [open])

  useEffect(() => {
    if (!open) return
    const followLink = () => {
      if (!window.location.hash) return
      followFragment.current = true
      closeIntro()
    }
    window.addEventListener("hashchange", followLink)
    return () => window.removeEventListener("hashchange", followLink)
  }, [open, closeIntro])

  return (
    // "user" turns off movement for visitors who ask their device for
    // less motion; each animated scene also has a still version.
    <MotionConfig reducedMotion="user">
      <a
        href="#how"
        className="sr-only focus:not-sr-only focus:fixed focus:top-3 focus:left-3 focus:z-50 focus:rounded-full focus:bg-ink focus:px-4 focus:py-2 focus:text-paper"
      >
        Skip to how it works
      </a>
      <Header entrance={entrance} />
      <main ref={main} tabIndex={-1} className="focus-visible:outline-none">
        <Hero
          entrance={entrance}
          animateOnMount={!cinematic}
          recordingEnabled={!open}
        />
        <HowItWorks />
        <Showcases />
        <Install />
        <GoingFurther />
        <GoodToKnow />
      </main>
      <Footer onIntro={replayIntro} readIntro={reduceMotion} />
      {open && (
        <CinematicIntro
          key={still ? "reading" : "playback"}
          time={time}
          still={still}
          onClose={closeIntro}
        />
      )}
    </MotionConfig>
  )
}

export default App
