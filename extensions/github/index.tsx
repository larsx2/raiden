import type { Action, Frame, Mode, Screen } from "../frame";
import { GitHubMark } from "./GitHubMark";
import { PullsList } from "./PullsList";
import {
  ORGS_KEYS,
  PULLS_PLACEHOLDER,
  PULLS_TITLE,
  REPOS_KEYS,
  SHOW_ONLY,
  createPulls,
  tabAfter,
} from "./pulls";
import "./style.css";

const PULLS_PER_PAGE = 6;
const PULL_HEIGHT = 49;

function pullRequests(frame: Frame): Screen {
  const pulls = createPulls(frame);
  const ready = () => pulls.loaded() && pulls.gate() === null;

  const picker = (title: string, noun: string, actions: Action[]) =>
    frame.showMenu({ title, noun, actions, tall: true, primary: SHOW_ONLY });
  const organizations = () =>
    picker("Show only an organization", "organizations", pulls.organizationActions());
  const repositories = () =>
    picker("Show only a repository", "repositories", pulls.repositoryActions());

  const askAboutThese = () => {
    if (!ready() || !pulls.canAsk()) {
      return;
    }
    pulls.ask().then(
      (context) => {
        if (context) {
          frame.ask({ label: context.label, text: context.text });
        }
      },
      (error: unknown) => pulls.setNotice(String(error)),
    );
  };

  const outsideOnly = () =>
    !pulls.lost() &&
    pulls.query().trim() !== "" &&
    pulls.shown().length === 0 &&
    pulls.outside() > 0;

  return {
    show: pulls.show,
    hide: pulls.hide,
    view: () => (
      <PullsList
        pulls={pulls}
        menuOpen={frame.menuOpen()}
        onPick={(at) => {
          pulls.select(at);
          frame.pick();
        }}
      />
    ),
    query: pulls.query,
    filter: pulls.filter,
    clear: () => {
      if (outsideOnly()) {
        frame.setQuery(pulls.query());
        pulls.narrow(null);
      } else {
        pulls.filter("");
      }
    },
    back: () => {
      if (!pulls.only()) {
        return false;
      }
      pulls.narrow(null);
      return true;
    },
    chip: () => {
      const label = pulls.onlyLabel();
      return label ? { label, clear: () => pulls.narrow(null) } : null;
    },
    busy: pulls.reading,
    status: pulls.context,
    primary: pulls.primary,
    consent: () => pulls.gate() === "allow",
    menu: () => {
      const pull = pulls.selectedPull();
      return {
        title: pull ? `#${pull.number} ${pull.title}` : PULLS_TITLE,
        actions: pulls.actions({ organizations, repositories, ask: askAboutThese }),
        tall: true,
      };
    },
    shortcut: (keys) => {
      if (ready() && keys === ORGS_KEYS) {
        organizations();
        return true;
      }
      if (ready() && keys === REPOS_KEYS) {
        repositories();
        return true;
      }
      return pulls.shortcut(keys);
    },
    movable: () => ready() && pulls.shown().length > 0,
    move: pulls.move,
    page: (direction) => pulls.page(direction * frame.rowsPerPage(PULLS_PER_PAGE, PULL_HEIGHT)),
    edge: (last) => pulls.page(last ? pulls.shown().length : -pulls.shown().length),
    tab: (step) => {
      if (!ready()) {
        return;
      }
      const next = tabAfter(pulls.tab(), step);
      if (next !== pulls.tab()) {
        pulls.showTab(next);
      }
    },
  };
}

export const mode: Mode = {
  id: "raiden:pull-requests",
  plugin: "github",
  title: PULLS_TITLE,
  placeholder: PULLS_PLACEHOLDER,
  attachmentKind: "pulls",
  icon: GitHubMark,
  create: pullRequests,
};
