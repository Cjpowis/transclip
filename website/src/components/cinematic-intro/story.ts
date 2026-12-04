/**
 * The opening is a small machine: a video feeds in and Transclip prints its
 * transcript. Then the visitor pastes that transcript into their own chatbot
 * and asks. Transclip's part ends at "Transcript copied"; the chatbot is a
 * separate app, and the picture has to keep saying so.
 */

/** When each moment happens, in seconds from the start. */
export const MOMENTS = {
  /** The transcript starts printing. */
  print: 0.5,
  /** "Transcript copied": Transclip's part is done. */
  printed: 3,
  /** The chatbot window slides in. */
  hand: 4.4,
  /** The Paste menu appears. */
  menu: 6.1,
  /** The visitor pastes the transcript in. */
  pasted: 6.9,
  /** They start typing the question. */
  type: 7.5,
  /** Question finished; the cursor goes to Send. */
  typed: 8.5,
  sent: 9.1,
  /** The chatbot answers. */
  answered: 10.3,
  /** Ideas for what to ask next. */
  more: 11.3,
  /** The closing headline. */
  closing: 13.4,
} as const

/** The picture's states, in the order they are reached. */
export const STATES = [
  "print",
  "printed",
  "hand",
  "menu",
  "pasted",
  "typed",
  "sent",
  "answered",
  "more",
] as const

/** One sentence per step, shown beside the picture. */
export const STEPS = [
  {
    start: 0.06,
    headline: "Transclip turns the video into text.",
    support: "The whole transcript, copied for you.",
  },
  {
    start: MOMENTS.hand,
    headline: "You paste it into your chatbot.",
    support: "ChatGPT, Claude, whichever you use.",
  },
  {
    start: MOMENTS.sent,
    headline: "Then ask it anything.",
    support: "Instant answers, from your chatbot.",
  },
]

export const CLOSING = [
  "Transclip grabs the transcript.",
  "Your AI finds the point.",
] as const

/** The made-up video and chat in the picture. */
export const EXAMPLE = {
  length: "18:32",
  transcript:
    "Hey guys, welcome back to the channel! Before we start, smash that like button. This video is sponsored by… So, back in 2014, I bought my first router…",
  chatbots: "ChatGPT, Claude, any of them",
  question: "What’s the actual fix?",
  answer: "Restart the router, then move it off the floor.",
  followUps: ["Explain it simply", "Is that true?"],
} as const

/** Seconds per letter while the question is typed. */
export const TYPING_PACE = 0.038

export const FADE = 0.8
/** The closing headline holds until here, then the picture fades. */
export const STORY_END = MOMENTS.closing + 3.4

export const PAGE_START = STORY_END + 0.3
export const PAGE_VISIBLE = PAGE_START + 1.5
export const NAV_START = PAGE_VISIBLE + 0.2
export const NAV_SCALE_TIME = 1.8
export const INTRO_END = NAV_START + NAV_SCALE_TIME
export const QUIET_EASE = [0.21, 0.6, 0.35, 1] as const

/** How many of STATES have been reached by this time. */
export function statesReached(seconds: number) {
  return STATES.filter((state) => seconds >= MOMENTS[state]).length
}

/** Which sentence shows: a STEPS index, STEPS.length for CLOSING, -1 for none. */
export function captionAt(seconds: number) {
  if (seconds >= MOMENTS.closing) return STEPS.length
  let caption = -1
  STEPS.forEach((step, index) => {
    if (seconds >= step.start) caption = index
  })
  return caption
}

/** How many letters of the question have been typed by this time. */
export function lettersTyped(seconds: number) {
  const letters = Math.floor((seconds - MOMENTS.type) / TYPING_PACE) + 1
  return Math.max(0, Math.min(EXAMPLE.question.length, letters))
}
