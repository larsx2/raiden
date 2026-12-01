declare global {
  interface Window {
    finishRefresh?: () => void;
    signInToGh?: () => void;
  }
}

export {};
