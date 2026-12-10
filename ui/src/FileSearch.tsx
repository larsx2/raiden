import { For, Match, Show, Switch, type JSX } from "solid-js";
import type { Mode, Screen } from "../../extensions/frame";
import {
  FILE_SEARCH_HEADLINE,
  FILE_SEARCH_ID,
  FILE_SEARCH_TITLE,
  READS_NAMES_ONLY,
  folderNames,
  nextStep,
  stateLabel,
  type FileAccess,
} from "./fileAccess";
import { Done, Glyph } from "./parts";

type Icon = (path: string) => string | undefined;

export type LeavingScreen = Screen & { leaving?: () => string };

export const fileSearchMode = (screen: LeavingScreen): Mode => ({
  id: FILE_SEARCH_ID,
  title: FILE_SEARCH_TITLE,
  placeholder: "",
  attachmentKind: "",
  icon: () => <Glyph name="file" />,
  create: () => screen,
});

export function FileSearchView(props: { access: FileAccess; icon: Icon }): JSX.Element {
  const view = () => props.access.view();
  return (
    <div class="access" aria-label={FILE_SEARCH_TITLE}>
      <Show when={view()?.folderIcon}>
        {(path) => (
          <Show when={props.icon(path())} fallback={<span class="big" />}>
            {(url) => <img class="big" alt="" src={url()} />}
          </Show>
        )}
      </Show>
      <div class="lead">{FILE_SEARCH_HEADLINE}</div>
      <Show when={!view()?.folders.every((row) => row.state === "allowed")}>
        <div class="tell">
          {`Files in ${folderNames(view())} can be slow to show or missing until you allow Raiden to read their names.`}
        </div>
      </Show>
      <div class="folders" role="list">
        <For each={view()?.folders ?? []}>
          {(row) => (
            <div
              class="f"
              classList={{ asking: row.state === "asking" }}
              role="listitem"
              data-folder={row.folder}
            >
              <Show when={props.icon(row.path)} fallback={<span class="fico" />}>
                {(url) => <img alt="" src={url()} />}
              </Show>
              {row.name}
              <span
                class="state"
                classList={{ ok: row.state === "allowed", warn: row.state === "declined" }}
              >
                <Switch fallback={stateLabel(row.state)}>
                  <Match when={row.state === "allowed"}>
                    <Done />
                    {stateLabel(row.state)}
                  </Match>
                  <Match when={row.state === "asking"}>
                    <span class="recording">{stateLabel(row.state)}</span>
                  </Match>
                </Switch>
              </span>
            </div>
          )}
        </For>
      </div>
      <div class="tell next">{nextStep(view())}</div>
      <div class="tell small">{READS_NAMES_ONLY}</div>
    </div>
  );
}

export function createFileSearch(options: { access: FileAccess; icon: Icon }): LeavingScreen {
  const { access } = options;
  const nothing = () => undefined;
  return {
    show: async () => {
      await access.load();
      void access.follow();
    },
    hide: nothing,
    view: () => <FileSearchView access={access} icon={options.icon} />,
    query: () => "",
    filter: nothing,
    clear: nothing,
    back: access.back,
    chip: () => null,
    busy: () => false,
    status: access.context,
    primary: access.primary,
    consent: () => true,
    menu: () => {
      const action = access.primary();
      return { title: FILE_SEARCH_TITLE, actions: action ? [action] : [] };
    },
    shortcut: () => false,
    movable: () => false,
    move: nothing,
    page: nothing,
    edge: nothing,
    tab: nothing,
    leaving: access.leaving,
  };
}
