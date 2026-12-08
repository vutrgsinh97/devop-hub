import type { EnvEntry } from "@/types";

let lastEntryId = 0;

export function emptyEntry(): EnvEntry {
  return { id: (lastEntryId += 1), key: "", value: "" };
}

export function toEntries(env: Record<string, string> = {}): EnvEntry[] {
  return Object.entries(env).map(([key, value]) => ({ ...emptyEntry(), key, value }));
}

/** A row left blank is not a variable. */
export function toEnv(entries: EnvEntry[]): Record<string, string> {
  return Object.fromEntries(
    entries
      .filter((entry) => entry.key.trim() !== "" || entry.value !== "")
      .map((entry) => [entry.key.trim(), entry.value]),
  );
}

/** Names typed twice: saving them would silently keep only one value. */
export function repeatedKeys(entries: { key: string }[]): Set<string> {
  const keys = entries.map((entry) => entry.key.trim()).filter((key) => key !== "");
  return new Set(keys.filter((key, index) => keys.indexOf(key) !== index));
}

/** The rule of the background service for a variable name. */
export function isEnvKey(key: string): boolean {
  return /^[A-Za-z_][A-Za-z0-9_]*$/.test(key);
}
