import { useEffect, useState } from "react"

import { cn } from "@/lib/utils"

/*
 * PREVIEW ONLY. A small bar for flipping between the draft colour schemes
 * in index.css. App.tsx only shows it on the development server, so it is
 * never part of a built site. `?theme=rose` in the address picks one too.
 */
const THEMES = [
  { id: "", name: "Today", dots: ["#f0603f", "#dfeeda", "#dcebf7"] },
  { id: "peach", name: "Peach", dots: ["#f0603f", "#dfeeda", "#f5e0ea"] },
  { id: "rose", name: "Rose", dots: ["#e2607c", "#e2efdc", "#f1e2f0"] },
  { id: "mint", name: "Mint", dots: ["#3d9e6c", "#fde4d4", "#f4e0e8"] },
  { id: "orchid", name: "Orchid", dots: ["#b9609f", "#deeeda", "#fde3d6"] },
]
const KEY = "transclip-draft-theme"

export function ThemePicker() {
  const [theme, setTheme] = useState(
    () =>
      new URLSearchParams(window.location.search).get("theme") ??
      window.localStorage.getItem(KEY) ??
      ""
  )

  useEffect(() => {
    if (theme) document.documentElement.dataset.theme = theme
    else delete document.documentElement.dataset.theme
    window.localStorage.setItem(KEY, theme)
  }, [theme])

  return (
    <div className="pointer-events-none fixed inset-x-0 bottom-3 z-50 flex justify-center px-2">
      <div
        role="group"
        aria-label="Colour scheme (preview only)"
        className="pointer-events-auto no-scrollbar flex max-w-full items-center gap-0.5 overflow-x-auto rounded-full bg-card/95 p-1 shadow-[0_12px_30px_-12px_rgb(0_0_0/0.45)] ring-1 ring-line backdrop-blur"
      >
        {THEMES.map((t) => (
          <button
            key={t.id}
            type="button"
            aria-pressed={theme === t.id}
            onClick={() => setTheme(t.id)}
            className={cn(
              "flex shrink-0 items-center gap-1.5 rounded-full px-2.5 py-1.5 text-xs font-semibold transition-colors",
              theme === t.id ? "bg-ink text-paper" : "text-ink-soft"
            )}
          >
            <span
              aria-hidden
              className="flex overflow-hidden rounded-full ring-1 ring-black/10"
            >
              {t.dots.map((c) => (
                <i
                  key={c}
                  className="block h-3.5 w-1.5"
                  style={{ background: c }}
                />
              ))}
            </span>
            {t.name}
          </button>
        ))}
      </div>
    </div>
  )
}
