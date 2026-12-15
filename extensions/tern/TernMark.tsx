import type { JSX } from "solid-js";

export function TernMark(): JSX.Element {
  return (
    <span class="ico tern">
      <svg viewBox="0 0 24 24" aria-hidden="true">
        <rect x="2.75" y="4.25" width="18.5" height="15.5" rx="3.5" />
        <path d="M2.75 8.75h18.5M7.25 12.5l2.5 2.25-2.5 2.25M12 17h4.5" />
      </svg>
    </span>
  );
}
