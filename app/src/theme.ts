// SPDX-License-Identifier: AGPL-3.0-or-later
// Light, dark, or whatever the system uses. The choice is kept on this computer and applied
// before the first paint, so the window does not flash in the wrong colours.

export type Theme = "system" | "light" | "dark";
const KEY = "zf.theme";

export function storedTheme(): Theme {
  try {
    const saved = localStorage.getItem(KEY);
    return saved === "light" || saved === "dark" ? saved : "system";
  } catch {
    return "system";
  }
}

export function applyTheme(theme: Theme, remember = true): void {
  const root = document.documentElement;
  if (theme === "system") delete root.dataset.theme;
  else root.dataset.theme = theme;
  if (!remember) return;
  try {
    if (theme === "system") localStorage.removeItem(KEY);
    else localStorage.setItem(KEY, theme);
  } catch {
    // The choice then lasts until the app is closed.
  }
}
