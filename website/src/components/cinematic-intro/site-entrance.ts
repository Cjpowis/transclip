import {
  cubicBezier,
  easeOut,
  useTransform,
  type MotionValue,
} from "motion/react"

import { INTRO_END, NAV_START, PAGE_START, QUIET_EASE } from "./story"

const ease = cubicBezier(...QUIET_EASE)
const HERO_START = PAGE_START + 0.72

/** Keep the handoff on the same clock as the presentation, including pause. */
export function useSiteEntrance(time: MotionValue<number>) {
  const brandOpacity = useTransform(time, [NAV_START, INTRO_END], [0, 1], {
    ease,
  })
  const brandScale = useTransform(time, [NAV_START, INTRO_END], [0.94, 1], {
    ease,
  })
  const navOpacity = useTransform(
    time,
    [HERO_START, HERO_START + 1.15],
    [0, 1],
    { ease }
  )
  const badgeOpacity = useTransform(
    time,
    [HERO_START, HERO_START + 0.6],
    [0, 1],
    { ease }
  )
  const headlineOpacity = useTransform(
    time,
    [HERO_START + 0.08, HERO_START + 0.88],
    [0, 1],
    { ease }
  )
  const underline = useTransform(
    time,
    [HERO_START + 0.75, HERO_START + 1.65],
    [0, 1],
    { ease }
  )
  const descriptionOpacity = useTransform(
    time,
    [HERO_START + 0.2, HERO_START + 0.9],
    [0, 1],
    { ease }
  )
  const installOpacity = useTransform(
    time,
    [HERO_START + 0.32, HERO_START + 1.02],
    [0, 1],
    { ease }
  )
  const demoOpacity = useTransform(
    time,
    [HERO_START + 0.45, HERO_START + 1.35],
    [0, 1],
    { ease: easeOut }
  )

  return {
    brand: { opacity: brandOpacity, scale: brandScale },
    nav: { opacity: navOpacity },
    badge: { opacity: badgeOpacity },
    headline: { opacity: headlineOpacity },
    underline: { pathLength: underline },
    description: { opacity: descriptionOpacity },
    install: { opacity: installOpacity },
    demo: { opacity: demoOpacity },
  }
}

export type SiteEntrance = ReturnType<typeof useSiteEntrance>
