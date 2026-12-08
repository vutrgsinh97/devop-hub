import { scan } from "@/api/client";
import { repeatedKeys, toEntries } from "@/env";
import { relativeCwd } from "@/sources";
import type { EditedService, Source, SourceDraft } from "@/types";

/**
 * An editable service; the key keeps inputs stable when a row is removed. Only ticked rows
 * are saved; rows of a saved source are always ticked.
 */
export type Row = EditedService & {
  key: number;
  ticked: boolean;
  /** Unticked for lack of a run command: typing the first one ticks the row. */
  awaitsRun?: boolean;
};

export interface ScannedSource {
  path: string;
  rows: Row[];
}

export async function scanSource(path: string): Promise<ScannedSource> {
  const drafts = await scan(path);
  return {
    path,
    // A suggestion without a run command cannot be saved as it is.
    rows: drafts.map((draft, key) => {
      const runnable = draft.run.trim() !== "";
      return { ...draft, key, ticked: runnable, awaitsRun: !runnable };
    }),
  };
}

export function changeRow(row: Row, change: Partial<Row>): Row {
  const next = { ...row, ...change };
  if (!row.awaitsRun || !change.run?.trim()) return next;
  return { ...next, ticked: true, awaitsRun: false };
}

export function savedRows(source: Source): Row[] {
  return source.services.map(({ id, env, name, cwd, run, build }, key) => ({
    key,
    ticked: true,
    saved: { id },
    name,
    cwd: relativeCwd(source.path, cwd),
    run,
    build: build ?? "",
    env: toEntries(env),
  }));
}

/** A row for the user to type a service the scan did not suggest. */
export function emptyRow(rows: Row[]): Row {
  const key = Math.max(-1, ...rows.map((row) => row.key)) + 1;
  return { key, ticked: true, name: "", cwd: ".", run: "", build: "", env: [] };
}

function tickedRows(rows: Row[]): Row[] {
  return rows.filter((row) => row.ticked);
}

/**
 * The background service refuses a service without a name or a run command. A variable
 * name used twice never reaches it: only one of the values would be sent.
 */
function isComplete(row: Row): boolean {
  return row.name.trim() !== "" && row.run.trim() !== "" && repeatedKeys(row.env).size === 0;
}

export function canSaveRows(rows: Row[]): boolean {
  const ticked = tickedRows(rows);
  return ticked.length > 0 && ticked.every(isComplete);
}

/** Something has to be ticked, and everything ticked has to be complete. */
export function canSave(sources: ScannedSource[]): boolean {
  const ticked = sources.flatMap(({ rows }) => tickedRows(rows));
  return ticked.length > 0 && ticked.every(isComplete);
}

/** A folder with nothing ticked is not added. */
export function toDrafts(sources: ScannedSource[]): SourceDraft[] {
  return sources
    .map(({ path, rows }) => ({ path, services: tickedRows(rows) }))
    .filter((draft) => draft.services.length > 0);
}
