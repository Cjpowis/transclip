/** The original navigation mark and Fraunces wordmark, shared by the opening. */
export function BrandLockup() {
  return (
    <>
      <span className="grid size-8 place-items-center rounded-[0.6rem] bg-coral shadow-[0_6px_14px_-6px_var(--coral)]">
        <svg viewBox="0 0 16 16" className="size-4" aria-hidden>
          <path
            d="M3 4.5h10M3 8h10M3 11.5h6"
            stroke="white"
            strokeWidth="1.8"
            strokeLinecap="round"
          />
        </svg>
      </span>
      <span className="font-display text-[1.55rem] leading-none font-semibold">
        transclip
      </span>
    </>
  )
}
