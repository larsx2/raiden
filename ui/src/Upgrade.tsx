import { For, Show, type JSX } from "solid-js";
import type { Mode } from "../../extensions/frame";
import type { LeavingScreen } from "./FileSearch";
import { Done, Glyph } from "./parts";
import {
  RESTARTING,
  STEPS,
  UPGRADE_TITLE,
  UPGRADE_VIEW,
  headline,
  stepState,
  subline,
  type Upgrade,
} from "./upgrading";

type Icon = (path: string) => string | undefined;

export const upgradeMode = (screen: LeavingScreen): Mode => ({
  id: UPGRADE_VIEW,
  title: "Upgrade",
  placeholder: "",
  attachmentKind: "",
  icon: () => <Glyph name="upgrade" />,
  create: () => screen,
});

const NOTE_LABEL = { new: "New", fixed: "Fixed" } as const;

export function UpgradeView(props: { upgrade: Upgrade; icon: Icon }): JSX.Element {
  const view = () => props.upgrade.view();
  const stepping = () => view()?.phase === "working" || view()?.phase === "failed";
  return (
    <div class="up-pane" aria-label={UPGRADE_TITLE}>
      <Show when={view()}>
        {(shown) => (
          <>
            <div class="up-head">
              <Show when={props.icon(shown().app)} fallback={<Glyph name="upgrade" />}>
                {(url) => <img alt="" src={url()} />}
              </Show>
              <div>
                <div class="up-title">{headline(shown())}</div>
                <div class="up-sub">{subline(shown(), Date.now())}</div>
              </div>
            </div>
            <Show when={props.upgrade.changed()}>
              <div class="up-sec">The available version changed. Press Enter to review it.</div>
            </Show>
            <Show
              when={
                !props.upgrade.changed() &&
                shown().phase === "available" &&
                shown().notes.length > 0
              }
            >
              <div class="up-sec">What's new</div>
              <ul class="up-notes">
                <For each={shown().notes}>
                  {(note) => (
                    <li>
                      <span class={`up-tag ${note.kind}`}>{NOTE_LABEL[note.kind]}</span>
                      <span>{note.text}</span>
                    </li>
                  )}
                </For>
              </ul>
            </Show>
            <Show when={!stepping() && shown().phase === "available"}>
              <div class="up-safe">
                <div>
                  <Done />
                  Only a download that matches the locked release and is signed by Raiden's
                  developer is installed
                </div>
                <div>
                  <Done />
                  If verification fails, Raiden keeps your current copy
                </div>
              </div>
            </Show>
            <Show when={stepping()}>
              <div class="up-steps">
                <For each={STEPS}>
                  {(label, at) => (
                    <>
                      <div class={`up-step ${stepState(shown(), at())}`}>
                        <span class="dot" />
                        {label}
                        <Show when={at() === 0 && stepState(shown(), 0) === "now"}>
                          <span class="q">{`${shown().percent}%`}</span>
                        </Show>
                      </div>
                      <Show when={at() === 0 && shown().phase === "working" && shown().step === 0}>
                        <div class="up-bar">
                          <i style={{ width: `${shown().percent}%` }} />
                        </div>
                      </Show>
                    </>
                  )}
                </For>
              </div>
            </Show>
            <Show when={shown().phase === "failed" && shown().problem}>
              {(problem) => (
                <div class="up-fail">
                  <b>
                    {shown().step >= RESTARTING
                      ? "Raiden couldn't restart."
                      : "Raiden didn't install the new version."}
                  </b>
                  {problem()}
                </div>
              )}
            </Show>
            <Show when={shown().phase === "available" && shown().problem}>
              {(problem) => <div class="up-fail">{problem()}</div>}
            </Show>
            <Show when={props.upgrade.starting()}>
              {(problem) => <div class="up-fail">{problem()}</div>}
            </Show>
          </>
        )}
      </Show>
    </div>
  );
}

export function createUpgradeScreen(options: { upgrade: Upgrade; icon: Icon }): LeavingScreen {
  const { upgrade } = options;
  const nothing = () => undefined;
  return {
    show: upgrade.show,
    hide: upgrade.hide,
    view: () => <UpgradeView upgrade={upgrade} icon={options.icon} />,
    query: () => "",
    filter: nothing,
    clear: nothing,
    back: () => false,
    chip: () => null,
    busy: () => upgrade.view()?.phase === "checking",
    status: () => "",
    primary: upgrade.primary,
    consent: () => true,
    menu: () => {
      const action = upgrade.primary();
      const actions = action ? [action] : [];
      const secondary = upgrade.secondary();
      if (secondary) {
        actions.push(secondary);
      }
      return { title: UPGRADE_TITLE, actions };
    },
    shortcut: () => false,
    movable: () => false,
    move: nothing,
    page: nothing,
    edge: nothing,
    tab: nothing,
  };
}
