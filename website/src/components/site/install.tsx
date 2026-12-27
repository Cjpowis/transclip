import type { ReactNode } from "react"

import {
  GOOD_TO_KNOW,
  HOMEBREW_COMMAND,
  INSTALL_COMMAND,
  LINKS,
  REQUIREMENTS,
} from "@/content/transclip"

import {
  CopyCommand,
  GitHubMark,
  InlineCode,
  Reveal,
  SectionHeading,
} from "./bits"
import { InstallSteps } from "./install-steps"

export function Install() {
  return (
    <section id="install" className="bg-paper-deep px-5 py-20 sm:px-8 lg:py-28">
      <SectionHeading
        eyebrow="Install"
        title="Never used Terminal? It's three steps."
      >
        Terminal is an app already on your Mac. You type a line, press Return,
        and it does the rest.
      </SectionHeading>

      <Reveal className="mt-6 flex justify-center">
        <p className="inline-flex items-center gap-2 rounded-2xl bg-card px-4 py-1.5 text-left text-sm font-medium text-ink-soft ring-1 ring-line sm:rounded-full">
          <span className="size-2 shrink-0 rounded-full bg-coral" aria-hidden />
          {REQUIREMENTS}
        </p>
      </Reveal>

      <InstallSteps />

      <Reveal className="mx-auto mt-5 max-w-6xl rounded-[2rem] bg-card p-6 ring-1 ring-line sm:p-9">
        <div
          id="by-hand"
          className="grid grid-cols-[minmax(0,1fr)] gap-6 motion-safe:scroll-mt-7 lg:grid-cols-[minmax(0,1fr)_minmax(0,1.25fr)] lg:gap-12"
        >
          <div>
            <h3 className="font-display text-3xl leading-tight font-medium">
              Already use Homebrew, or rather do it yourself?
            </h3>
            <p className="mt-3 text-ink-soft">
              These two lines are all the installer does for you. If you already
              have Homebrew, you only need the second.
            </p>
          </div>
          <ol className="space-y-5">
            <li>
              <p className="mb-2.5 text-sm text-ink-soft">
                <strong className="font-semibold text-ink">1. Homebrew</strong>,
                from{" "}
                <a
                  className="font-medium text-coral-deep underline underline-offset-4"
                  href={LINKS.homebrew}
                >
                  brew.sh
                </a>
                . It asks for your Mac password (nothing shows as you type) and
                ends with “Next steps”: paste those lines too, or Terminal won't
                find brew.
              </p>
              <CopyCommand
                command={HOMEBREW_COMMAND}
                label="Homebrew install command"
                wrap
              />
            </li>
            <li>
              <p className="mb-2.5 text-sm text-ink-soft">
                <strong className="font-semibold text-ink">2. Transclip</strong>
              </p>
              <CopyCommand
                command={INSTALL_COMMAND}
                label="Transclip install command"
                wrap
              />
            </li>
          </ol>
        </div>
      </Reveal>
    </section>
  )
}

export function GoodToKnow() {
  return (
    <section className="bg-paper-deep px-5 py-24 sm:px-8">
      <div className="mx-auto grid max-w-6xl gap-10 lg:grid-cols-[1fr_1.4fr] lg:gap-16">
        <Reveal>
          <h2 className="font-display text-4xl leading-[1.05] font-medium sm:text-5xl">
            Good to know.
          </h2>
          <p className="mt-4 text-lg text-ink-soft">
            Transclip is new, and honest about what it can't do yet.
          </p>
        </Reveal>
        <Reveal delay={0.08}>
          <ul className="divide-y divide-line border-y border-line">
            {GOOD_TO_KNOW.map((item) => (
              <li key={item} className="flex gap-3 py-4 text-lg text-pretty">
                <span
                  className="mt-2.5 size-2 shrink-0 rounded-full bg-coral"
                  aria-hidden
                />
                <span>{withCode(item)}</span>
              </li>
            ))}
          </ul>
        </Reveal>
      </div>
    </section>
  )
}

export function Footer({
  onIntro,
  readIntro,
}: {
  onIntro: (trigger: HTMLButtonElement) => void
  readIntro: boolean
}) {
  const link =
    "underline decoration-line decoration-2 underline-offset-4 hover:decoration-coral"
  return (
    <footer className="bg-ink px-5 py-16 text-paper sm:px-8">
      <div className="mx-auto max-w-6xl">
        <div className="flex flex-col items-start justify-between gap-8 border-b border-paper/15 pb-10 lg:flex-row lg:items-center">
          <div>
            <p className="font-display text-4xl leading-tight font-medium sm:text-5xl">
              Go on, try it on a video.
            </p>
            <p className="mt-3 text-lg text-paper/70">
              Free and open source, under the MIT licence.
            </p>
          </div>
          <a
            href={LINKS.repo}
            className="inline-flex h-12 items-center gap-2.5 rounded-full bg-paper px-6 font-semibold text-ink transition-transform hover:-translate-y-0.5"
          >
            <GitHubMark className="size-5" />
            Transclip on GitHub
          </a>
        </div>

        <div className="mt-10 grid gap-8 text-sm text-paper/70 lg:grid-cols-[auto_1fr] lg:gap-16 [&_a]:text-paper [&_a:focus-visible]:outline-paper">
          <ul className="flex flex-wrap gap-x-6 gap-y-2 font-medium max-sm:gap-y-0 lg:flex-col max-sm:[&_a]:inline-flex max-sm:[&_a]:min-h-11 max-sm:[&_a]:items-center">
            <li>
              <a className={link} href={LINKS.discussions}>
                Ask a question
              </a>
            </li>
            <li>
              <a className={link} href={LINKS.issues}>
                Report a problem
              </a>
            </li>
            <li>
              <a className={link} href={LINKS.changelog}>
                What's changed
              </a>
            </li>
            <li>
              <a className={link} href={LINKS.licence}>
                MIT licence
              </a>
            </li>
            <li>
              <button
                type="button"
                onClick={(event) => onIntro(event.currentTarget)}
                className={`${link} cursor-pointer text-paper focus-visible:outline-paper max-sm:min-h-11`}
              >
                {readIntro ? "Read introduction" : "Replay introduction"}
              </button>
            </li>
          </ul>
          <div className="max-w-3xl space-y-3 leading-relaxed">
            <p>
              For a problem, run{" "}
              <code className="font-mono text-paper">transclip --report</code>{" "}
              and paste what it copies into the issue. It leaves out links,
              video and playlist IDs, channel names and your folder names.
            </p>
            <p>
              Made by{" "}
              <a className={link} href={LINKS.author}>
                Cjpowis
              </a>
              . Built on{" "}
              <a className={link} href={LINKS.ytdlp}>
                yt-dlp
              </a>
              ,{" "}
              <a className={link} href={LINKS.ffmpeg}>
                FFmpeg
              </a>
              ,{" "}
              <a className={link} href={LINKS.parakeetRs}>
                parakeet-rs
              </a>
              ,{" "}
              <a className={link} href={LINKS.onnxRuntime}>
                ONNX Runtime
              </a>{" "}
              and NVIDIA's{" "}
              <a className={link} href={LINKS.model}>
                parakeet-unified-en-0.6b
              </a>
              , which is licensed by NVIDIA Corporation under the{" "}
              <a className={link} href={LINKS.modelLicence}>
                NVIDIA Open Model License
              </a>
              . Not affiliated with YouTube, Facebook or Apple.
            </p>
          </div>
        </div>
      </div>
    </footer>
  )
}

/** A "Good to know" line, with `backticked` commands shown as code that never splits across lines. */
function withCode(text: string): ReactNode[] {
  return text.split("`").map((part, i) =>
    i % 2 === 1 ? (
      <span key={i} className="whitespace-nowrap">
        <InlineCode>{part}</InlineCode>
      </span>
    ) : (
      part
    )
  )
}
