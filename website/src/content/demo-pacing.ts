import type { SourceId } from "@/content/transclip"

/**
 * How the recording at the top of the page behaves.
 *
 *  - `startWith` is the recording that plays when the page opens.
 *    "captions" is the quickest (about 20 seconds).
 *    "auto" is the middle path, about the same length.
 *    "mac" is the longest and most impressive: about 40 seconds, most of
 *    it the Mac listening to nine minutes of audio.
 *
 *  - `speed` is playback speed. 1 is exactly as it happened, and the page
 *    says so. 1.5 or 2 is brisker, but it stops being "real speed".
 *
 *  - `nextAfter` is how long a finished recording stays on screen, in
 *    milliseconds, before the next one starts. The recordings play in
 *    order once and stop on the last. Picking one by hand stops this.
 */
export const DEMO_PACING: {
  startWith: SourceId
  speed: number
  nextAfter: number
} = {
  startWith: "captions",
  speed: 1,
  nextAfter: 3000,
}

/** Milliseconds each state stays lit in "Where the words come from". */
export const TIMING = {
  explainerHold: 5600,
  explainerStep: 850,
  /** After someone picks a kind of video, how long before it plays by itself again. */
  explainerResume: 8000,
} as const
