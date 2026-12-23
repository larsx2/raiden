import { For, Show, onMount, type JSX } from "solid-js";
import { BRANDS, SPARKLE } from "./brands";

export type GlyphName =
  | "gear"
  | "keyboard"
  | "power"
  | "gauge"
  | "prompt"
  | "terminal"
  | "pen"
  | "file"
  | "sparkle"
  | "clipboard"
  | "text"
  | "link"
  | "image"
  | "calculator"
  | "upgrade";

const GLYPHS: Record<GlyphName, () => JSX.Element> = {
  gear: () => (
    <>
      <circle cx="12" cy="12" r="3" />
      <path d="M12 3v3M12 18v3M3 12h3M18 12h3M5.6 5.6l2.1 2.1M16.3 16.3l2.1 2.1M5.6 18.4l2.1-2.1M16.3 7.7l2.1-2.1" />
    </>
  ),
  terminal: () => (
    <>
      <rect x="3" y="5" width="18" height="14" rx="2.5" />
      <path d="M7 10l2.5 2L7 14M12 14h4.5" />
    </>
  ),
  keyboard: () => (
    <>
      <rect x="3" y="6" width="18" height="12" rx="2" />
      <path d="M7 10h1M11 10h2M16 10h1M8 14h8" />
    </>
  ),
  power: () => <path d="M12 3v9M6.3 7.3a8 8 0 1 0 11.4 0" />,
  upgrade: () => (
    <>
      <circle cx="12" cy="12" r="10" />
      <path d="M12 17V7m-4.5 4.5L12 7l4.5 4.5" />
    </>
  ),
  gauge: () => <path d="M4.5 17a8 8 0 1 1 15 0M12 14l3.5-4.5" />,
  prompt: () => <path d="M5 7l5 5-5 5M12 17h7" />,
  pen: () => <path d="M4 20h4L19 9l-4-4L4 16z" />,
  file: () => <path d="M7 4h7l4 4v12H7zM14 4v4h4" />,
  sparkle: () => <path d={SPARKLE} fill="currentColor" stroke="none" />,
  clipboard: () => (
    <>
      <rect x="6" y="5" width="12" height="15" rx="2" />
      <path d="M9 5V4h6v1M9 11h6M9 15h4" />
    </>
  ),
  text: () => <path d="M6 7h12M6 12h12M6 17h8" />,
  link: () => (
    <>
      <path d="M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1 1" />
      <path d="M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1" />
    </>
  ),
  calculator: () => (
    <>
      <rect x="5" y="3" width="14" height="18" rx="2" />
      <path d="M8 7h8M8 12h1M11.5 12h1M15 12h1M8 16h1M11.5 16h1M15 16h1" />
    </>
  ),
  image: () => (
    <>
      <rect x="4" y="5" width="16" height="14" rx="2" />
      <circle cx="9" cy="10" r="1.5" />
      <path d="M20 16l-5-5-9 8" />
    </>
  ),
};

export function Glyph(props: { name: GlyphName; plain?: boolean }): JSX.Element {
  return (
    <span class={props.plain ? "ico plain" : `ico tint ${props.name}`}>
      <svg viewBox="0 0 24 24" aria-hidden="true">
        {GLYPHS[props.name]()}
      </svg>
    </span>
  );
}

export function AiIcon(): JSX.Element {
  return (
    <span class="ico tint ai">
      <svg viewBox="0 0 24 24" aria-hidden="true">
        <path d={SPARKLE} fill="currentColor" />
      </svg>
    </span>
  );
}

export function Brand(props: { id: keyof typeof BRANDS }): JSX.Element {
  const brand = () => BRANDS[props.id];
  return (
    <span class="ico brand" style={{ "--bg": brand().background, "--fg": brand().color }}>
      <svg viewBox="0 0 24 24" aria-hidden="true">
        <path d={brand().path} />
      </svg>
    </span>
  );
}

export function NoMatch(props: { things: string; typed: string }): JSX.Element {
  return (
    <div class="none">
      {`No ${props.things} match “${props.typed}”`}
      <span>Press Esc to clear the search.</span>
    </div>
  );
}

export function Keys(props: { keys: string }): JSX.Element {
  return (
    <span class="keys">
      <For each={props.keys.split(" ")}>{(key) => <kbd>{key}</kbd>}</For>
    </span>
  );
}

export function MenuIcon(props: { src: string | undefined }): JSX.Element {
  return (
    <span class="aico">
      <Show when={props.src}>{(src) => <img src={src()} alt="" />}</Show>
    </span>
  );
}

export function Check(): JSX.Element {
  return (
    <svg class="check" viewBox="0 0 16 16" role="img" aria-label="In use">
      <path d="M3.5 8.5l3 3 6-7" />
    </svg>
  );
}

export function Done(): JSX.Element {
  return (
    <svg class="done" viewBox="0 0 24 24" aria-hidden="true">
      <path d="M5 12.5l4.5 4.5L19 7.5" />
    </svg>
  );
}

export function Shown(props: { then: () => void }): JSX.Element {
  onMount(props.then);
  return null;
}
