import type { JSX } from "solid-js";

export type Call = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;

export type Action = {
  title: string;
  keys: string;
  hides: boolean;
  run: () => void;
  sub?: string;
  about?: string;
  section?: string;
  note?: string;
  app?: string;
  image?: string;
  checked?: boolean;
  off?: boolean;
};

export type Menu = {
  title: string;
  actions: Action[];
  noun?: string;
  tall?: boolean;
  primary?: string;
};

export type Attachment = { label: string; text: string };

export type Picked = { query: string; row: number };

export type Start = { tab?: string; only?: string | null; query?: string; menu?: boolean };

export type Chip = { label: string; clear: () => void };

export type Frame = {
  call: Call;
  openLink: (url: string) => Promise<void>;
  copyText: (text: string) => Promise<void>;
  setQuery: (text: string) => void;
  menuOpen: () => boolean;
  showMenu: (menu: Menu) => void;
  pick: () => void;
  ask: (attachment: Attachment) => void;
  rowsPerPage: (rows: number, rowHeight: number) => number;
};

export type Screen = {
  show: (start?: Start, picked?: Picked) => Promise<void>;
  hide: () => void;
  view: () => JSX.Element;
  query: () => string;
  filter: (text: string) => void;
  clear: () => void;
  back: () => boolean;
  chip: () => Chip | null;
  busy: () => boolean;
  status: () => string;
  primary: () => Action | undefined;
  consent: () => boolean;
  menu: () => Menu;
  shortcut: (keys: string) => boolean;
  movable: () => boolean;
  move: (step: 1 | -1) => void;
  page: (direction: 1 | -1) => void;
  edge: (last: boolean) => void;
  tab: (step: 1 | -1) => void;
};

export type Mode = {
  id: string;
  plugin: string;
  title: string;
  placeholder: string;
  attachmentKind: string;
  icon: () => JSX.Element;
  create: (frame: Frame) => Screen;
};
