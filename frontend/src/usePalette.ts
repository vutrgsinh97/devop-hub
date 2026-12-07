import { useEffect, useState } from "react";

export type Palette = "frost" | "tempest";

const STORAGE_KEY = "devops-hub-palette";

function toPalette(value: string | null | undefined): Palette {
  return value === "tempest" ? "tempest" : "frost";
}

// Storage can be blocked by the browser; the palette is then Frost again on reload.
function readPalette(): Palette {
  try {
    return toPalette(window.localStorage.getItem(STORAGE_KEY));
  } catch {
    return "frost";
  }
}

function savePalette(palette: Palette) {
  try {
    window.localStorage.setItem(STORAGE_KEY, palette);
  } catch {
    return;
  }
}

/** Applies the saved palette at startup; the picker is only mounted on the Settings page. */
export function initPalette() {
  document.documentElement.dataset.theme = readPalette();
}

export function usePalette() {
  // The attribute, not storage, is what is on screen, also when storage is blocked.
  const [palette, setPalette] = useState<Palette>(() =>
    toPalette(document.documentElement.dataset.theme),
  );

  useEffect(() => {
    document.documentElement.dataset.theme = palette;
    savePalette(palette);
  }, [palette]);

  return [palette, setPalette] as const;
}
