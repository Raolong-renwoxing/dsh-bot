import { useCallback, useEffect, useState } from "react";

export type EyeCareTheme = "warm-dark" | "warm-light";

const THEME_KEY = "chaobot_ui_theme";

function readInitialTheme(): EyeCareTheme {
  if (typeof window === "undefined") return "warm-dark";
  try {
    const saved = window.localStorage.getItem(THEME_KEY);
    if (saved === "warm-light" || saved === "warm-dark") return saved;
  } catch {
    // Ignore storage access errors
  }
  return "warm-dark";
}

export function useEyeCareTheme() {
  const [theme, setTheme] = useState<EyeCareTheme>(readInitialTheme);

  useEffect(() => {
    document.documentElement.setAttribute("data-theme", theme);
    try {
      window.localStorage.setItem(THEME_KEY, theme);
    } catch {
      // Ignore storage errors
    }
  }, [theme]);

  const toggleTheme = useCallback(() => {
    setTheme((prev) => (prev === "warm-dark" ? "warm-light" : "warm-dark"));
  }, []);

  return { theme, setTheme, toggleTheme };
}
