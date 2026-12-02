const SESSION_KEY = "transclip-intro-seen"

export function canAutoplayIntro() {
  if (
    window.location.hash ||
    window.matchMedia("(prefers-reduced-motion: reduce)").matches
  ) {
    return false
  }

  try {
    return !window.sessionStorage.getItem(SESSION_KEY)
  } catch {
    return false
  }
}

export function rememberIntro() {
  try {
    window.sessionStorage.setItem(SESSION_KEY, "1")
  } catch {
    // Voluntary replay also works where storage is unavailable.
  }
}
