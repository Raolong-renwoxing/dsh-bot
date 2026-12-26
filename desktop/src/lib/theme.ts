import { useCallback, useEffect, useSyncExternalStore } from "react";

export type EyeCareTheme = "warm-dark" | "warm-light";

const THEME_KEY = "chaobot_ui_theme";

function readInitialTheme(): EyeCareTheme {
  if (typeof window === "undefined") return "warm-dark";
  const attr = document.documentElement.getAttribute("data-theme");
  if (attr === "warm-light" || attr === "warm-dark") return attr;
  try {
    const saved = window.localStorage.getItem(THEME_KEY);
    if (saved === "warm-light" || saved === "warm-dark") return saved;
  } catch {
    return "warm-dark";
  }
  return window.matchMedia?.("(prefers-color-scheme: light)").matches
    ? "warm-light"
    : "warm-dark";
}

let currentTheme: EyeCareTheme = readInitialTheme();
const listeners = new Set<() => void>();

function syncDocumentTheme(next: EyeCareTheme) {
  if (typeof document === "undefined") return;
  document.documentElement.setAttribute("data-theme", next);
  const meta = document.querySelector('meta[name="color-scheme"]');
  if (meta) {
    meta.setAttribute("content", next === "warm-light" ? "light" : "dark");
  }
}

function applyTheme(next: EyeCareTheme, persist = true) {
  currentTheme = next;
  syncDocumentTheme(next);
  if (persist) {
    try {
      window.localStorage.setItem(THEME_KEY, next);
    } catch {
      void next;
    }
  }
  listeners.forEach((listener) => listener());
}

if (typeof window !== "undefined") {
  window.addEventListener("storage", (event) => {
    if (event.key !== THEME_KEY) return;
    if (event.newValue === "warm-light" || event.newValue === "warm-dark") {
      applyTheme(event.newValue, false);
    }
  });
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
    syncDocumentTheme(theme);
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
