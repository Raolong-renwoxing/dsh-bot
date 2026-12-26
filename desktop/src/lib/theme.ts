import { useCallback, useEffect, useSyncExternalStore } from "react";

export type EyeCareTheme = "warm-dark" | "warm-light";

const THEME_KEY = "chaobot_ui_theme";

function readInitialTheme(): EyeCareTheme {
  if (typeof window === "undefined") return "warm-dark";
  try {
    const saved = window.localStorage.getItem(THEME_KEY);
    if (saved === "warm-light" || saved === "warm-dark") return saved;
  } catch {
    return "warm-dark";
  }
  return "warm-dark";
}

let currentTheme: EyeCareTheme = readInitialTheme();
const listeners = new Set<() => void>();

function applyTheme(next: EyeCareTheme) {
  currentTheme = next;
  if (typeof document !== "undefined") {
    document.documentElement.setAttribute("data-theme", next);
  }
  try {
    window.localStorage.setItem(THEME_KEY, next);
  } catch {
    void next;
  }
  listeners.forEach((listener) => listener());
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

function getSnapshot(): EyeCareTheme {
  return currentTheme;
}

export function useEyeCareTheme() {
  const theme = useSyncExternalStore(subscribe, getSnapshot, getSnapshot);

  useEffect(() => {
    document.documentElement.setAttribute("data-theme", theme);
  }, [theme]);

  const setTheme = useCallback(
    (next: EyeCareTheme | ((prev: EyeCareTheme) => EyeCareTheme)) => {
      const resolved = typeof next === "function" ? next(currentTheme) : next;
      applyTheme(resolved);
    },
    []
  );

  const toggleTheme = useCallback(() => {
    applyTheme(currentTheme === "warm-dark" ? "warm-light" : "warm-dark");
  }, []);

  return { theme, setTheme, toggleTheme };
}
