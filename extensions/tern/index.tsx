import type { Frame, Mode, Screen } from "../frame";
import { SessionsList } from "./SessionsList";
import { SESSIONS_PLACEHOLDER, SESSIONS_TITLE, createSessions, titleOf } from "./sessions";
import { TernMark } from "./TernMark";
import "./style.css";

const ROWS_PER_PAGE = 8;
const ROW_HEIGHT = 34;

function sessionsScreen(frame: Frame): Screen {
  const sessions = createSessions(frame);
  const count = () => sessions.lines().length;

  return {
    show: sessions.show,
    hide: sessions.hide,
    view: () => (
      <SessionsList
        sessions={sessions}
        menuOpen={frame.menuOpen()}
        onPick={(at) => {
          sessions.select(at);
          frame.pick();
        }}
      />
    ),
    query: sessions.query,
    filter: sessions.filter,
    clear: () => sessions.filter(""),
    back: () => false,
    chip: () => null,
    busy: () => !sessions.loaded() && sessions.unread() === null,
    status: sessions.context,
    primary: sessions.primary,
    consent: () => false,
    menu: () => {
      const line = sessions.selectedLine();
      return {
        title: line ? titleOf(line.tab) : SESSIONS_TITLE,
        actions: sessions.actions(),
      };
    },
    shortcut: sessions.shortcut,
    movable: () => sessions.state() === "open" && count() > 0,
    move: sessions.move,
    page: (direction) => sessions.page(direction * frame.rowsPerPage(ROWS_PER_PAGE, ROW_HEIGHT)),
    edge: (last) => sessions.page(last ? count() : -count()),
    tab: (step) => sessions.tab(step),
  };
}

export const mode: Mode = {
  id: "raiden:tern-sessions",
  title: SESSIONS_TITLE,
  placeholder: SESSIONS_PLACEHOLDER,
  attachmentKind: "tern",
  icon: TernMark,
  create: sessionsScreen,
};
