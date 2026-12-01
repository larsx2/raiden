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
