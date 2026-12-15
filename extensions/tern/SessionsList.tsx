import { For, Index, Match, Show, Switch, createEffect, type JSX } from "solid-js";
import { AgentMark, TERMINAL_ICONS } from "./AgentMark";
import {
  TERMINAL_NAMES,
  extraOf,
  programOf,
  scopeName,
  tabCount,
  titleOf,
  type Line,
  type Scope,
  type Sessions,
} from "./sessions";
import { TernMark } from "./TernMark";

function Running(props: { line: Line }): JSX.Element {
  const tab = () => props.line.tab;
  return (
    <div class="tn-meta">
      <Switch
        fallback={
          <>
            <b>{programOf(tab())}</b> in {tab().shown}
          </>
        }
      >
        <Match when={tab().agent === "shell"}>
          A shell in <b>{tab().shown}</b>
        </Match>
      </Switch>
    </div>
  );
}

function Detail(props: { line: Line; screen: string[] }): JSX.Element {
  return (
    <div class="tn-det">
      <div class="tn-title">{titleOf(props.line.tab)}</div>
      <Running line={props.line} />
      <div class="tn-meta">{`Tab ${props.line.tab.number} of the ${props.line.group.name} session`}</div>
      <div class="tn-screen" aria-label="The tab's last screen">
        <For each={props.screen}>{(text) => <div>{text || " "}</div>}</For>
      </div>
    </div>
  );
}

function Empty(props: { title: string; text: string }): JSX.Element {
  return (
    <div class="tn-empty">
      <TernMark />
      <div class="tn-et">{props.title}</div>
      <div class="tn-ep">{props.text}</div>
    </div>
  );
}

export function SessionsList(props: {
  sessions: Sessions;
  menuOpen: boolean;
  onPick: (at: number) => void;
}): JSX.Element {
  const sessions = () => props.sessions;
  const name = () => {
    const scope = sessions().scope() ?? "all";
    return scope === "all" ? "your terminals" : TERMINAL_NAMES[scope];
  };
  const countOf = (scope: Scope): number | null => {
    const counted = (sessions().views() ?? []).filter(
      (view) => (scope === "all" || view.terminal === scope) && view.state === "open",
    );
    return counted.length > 0 ? counted.reduce((sum, view) => sum + tabCount(view), 0) : null;
  };
  const warnings = () =>
    (sessions().views() ?? []).filter(
      (view) =>
        view.problem &&
        (sessions().scope() === "all" ||
          (view.terminal === sessions().scope() && view.groups.length > 0)),
    );
  const closedText = () =>
    sessions().scope() === "herdr"
      ? "Start Herdr in a terminal and its sessions show up here."
      : "Press Enter to open it. Your sessions come back as you left them.";
  let pointer: string | undefined;

  const hover = (event: MouseEvent, at: number) => {
    const where = `${event.screenX},${event.screenY}`;
    if (
      pointer !== undefined &&
      pointer !== where &&
      !props.menuOpen &&
      at !== sessions().selected()
    ) {
      sessions().select(at);
    }
    pointer = where;
  };

  return (
    <Show
      when={sessions().loaded()}
      fallback={
        <Show when={sessions().unread()}>
          {(text) => (
            <div class="tn-full">
              <div class="none">{text()}</div>
            </div>
          )}
        </Show>
      }
    >
      <Show when={sessions().scopes().length > 1}>
        <div class="tn-scopes" role="tablist" aria-label="Terminals">
          <For each={sessions().scopes()}>
            {(scope) => (
              <span
                class="tn-sc"
                classList={{ on: sessions().scope() === scope }}
                role="tab"
                aria-selected={sessions().scope() === scope}
                onMouseDown={(event) => event.preventDefault()}
                onClick={() => sessions().switchTo(scope)}
              >
                <Show when={scope !== "all" && scope}>
                  {(terminal) => <img class="tn-sci" src={TERMINAL_ICONS[terminal()]} alt="" />}
                </Show>
                {scopeName(scope)}
                <Show when={countOf(scope)}>{(count) => <span class="n">{count()}</span>}</Show>
              </span>
            )}
          </For>
          <span class="tn-sk">
            <kbd>⌘</kbd>
            <kbd>1</kbd>…<kbd>⌘</kbd>
            <kbd>{sessions().scopes().length}</kbd>
          </span>
        </div>
      </Show>
      <For each={warnings()}>{(view) => <div class="tn-warn">{view.problem}</div>}</For>
      <Switch>
        <Match when={sessions().view()?.groups.length === 0 && sessions().view()?.problem}>
          {(text) => (
            <div class="tn-full">
              <div class="none">{text()}</div>
            </div>
          )}
        </Match>
        <Match when={sessions().state() === "closed"}>
          <Empty title={`${name()} is closed`} text={closedText()} />
        </Match>
        <Match when={sessions().lines().length === 0}>
          <div class="tn-full">
            <Show
              when={sessions().query().trim()}
              fallback={<div class="none">{`No tabs are open in ${name()}.`}</div>}
            >
              {(typed) => (
                <div class="none">
                  {`No session matches “${typed()}”.`}
                  <span>Press Esc to clear the search.</span>
                </div>
              )}
            </Show>
          </div>
        </Match>
        <Match when={sessions().selectedLine()}>
          {(chosen) => (
            <div class="tn-split">
              <div class="tn-list" role="listbox" aria-label="Sessions">
                <Index each={sessions().lines()}>
                  {(line, at) => {
                    const picked = () => sessions().selected() === at;
                    const first = () => {
                      const before = sessions().lines()[at - 1];
                      return (
                        before?.terminal !== line().terminal || before.group.id !== line().group.id
                      );
                    };
                    const note = () =>
                      [
                        sessions().scope() === "all" ? TERMINAL_NAMES[line().terminal] : "",
                        line().group.onScreen ? "on screen" : "",
                      ]
                        .filter(Boolean)
                        .join(", ");
                    const extra = () => extraOf(line().tab, line().group);
                    return (
                      <>
                        <Show when={first()}>
                          <div class="tn-sec" role="presentation">
                            <span>{line().group.name}</span>
                            <Show when={note()}>
                              <span class="tn-on">{note()}</span>
                            </Show>
                          </div>
                        </Show>
                        <div
                          ref={(element) =>
                            createEffect(() => {
                              if (picked()) {
                                element.scrollIntoView({ block: "nearest" });
                              }
                            })
                          }
                          class="tn-row"
                          classList={{ selected: picked() }}
                          role="option"
                          aria-selected={picked()}
                          onMouseMove={(event) => hover(event, at)}
                          onMouseDown={(event) => event.preventDefault()}
                          onClick={() => props.onPick(at)}
                        >
                          <AgentMark tab={line().tab} terminal={line().terminal} />
                          <span class="tn-name">{titleOf(line().tab)}</span>
                          <Show when={extra()}>
                            <span class="tn-extra">{extra()}</span>
                          </Show>
                        </div>
                      </>
                    );
                  }}
                </Index>
              </div>
              <Detail line={chosen()} screen={sessions().screenLines()} />
            </div>
          )}
        </Match>
      </Switch>
    </Show>
  );
}
