export const AI_NAMES = [
  { name: "ChatGPT", colour: "#10B981" },
  { name: "Claude", colour: "#D97706" },
  { name: "Gemini", colour: "#4285F4" },
  { name: "AI", colour: "#71717A" },
] as const
export const AI_DESCRIPTION = "AI, such as ChatGPT, Claude, or Gemini."

const story = [
  {
    headline: "It begins with curiosity.",
    support:
      "A thumbnail catches your eye. A few words invite you into something new.",
    duration: 5.8,
  },
  {
    headline: "Designed to capture our attention.",
    support: "Sometimes, the way it’s told overshadows what is being said.",
    duration: 6,
  },
  {
    headline: "So I tried a different approach.",
    support: "What if I could explore the information without pressing play?",
    duration: 5.8,
  },
  {
    headline: "Copy the link. Get the transcript.",
    support: "Start a conversation with",
    ai: true,
    duration: 8.8,
  },
  {
    headline: "Beyond the noise.",
    support:
      "Explore the facts. Question the opinions. Discover what’s actually new.",
    duration: 5.5,
  },
  {
    headline: "I still enjoy watching videos.",
    support:
      "I just wanted a better way to choose which ones to watch. That’s why I built Transclip.",
    duration: 6.5,
  },
  { headline: "Less watching.", duration: 3.2 },
  { headline: "More insight.", duration: 3.5 },
]

let nextStart = 0
export const SCENES = story.map((scene) => {
  const start = nextStart
  nextStart += scene.duration
  return { ...scene, start, end: nextStart }
})

export const FADE = 0.9
export const SUPPORT_DELAY = 0.55
export const AI_FLIP = 0.65
export const AI_FLIP_STARTS = [2.55, 4.35, 6.15]
export const TAGLINE = "Your curiosity. Your transcripts. Your device."

export const BRAND_START = nextStart
export const BRAND_IN = BRAND_START + 1.3
export const BRAND_OUT = BRAND_IN + 2.6
export const PAGE_START = BRAND_OUT + 0.5
export const PAGE_VISIBLE = PAGE_START + 1.5
export const NAV_START = PAGE_VISIBLE + 0.2
export const NAV_SCALE_TIME = 1.8
export const INTRO_END = NAV_START + NAV_SCALE_TIME
export const QUIET_EASE = [0.21, 0.6, 0.35, 1] as const

export type StoryScene = (typeof SCENES)[number]
