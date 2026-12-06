import { Loader, TriangleAlert } from "lucide-react";
import { plural } from "@/sources";
import type { GitStatus } from "@/types";

interface GitMarksProps {
  status: GitStatus | null | undefined;
  /** A Git action is running for the source. */
  busy: boolean;
  /** The repository exists but its status could not be read. */
  unavailable?: boolean;
}

/** Ahead, behind and uncommitted changes of a source, next to its branch. */
export function GitMarks({ status, busy, unavailable = false }: GitMarksProps) {
  const ahead = status?.upstream ? status.ahead : 0;
  const behind = status?.upstream ? status.behind : 0;
  const changes = status?.changes ?? 0;
  const changedItems = `${changes} changed or untracked ${changes === 1 ? "item" : "items"}`;
  if (!busy && !unavailable && !ahead && !behind && !changes) return null;

  return (
    <span className="flex shrink-0 items-center gap-2">
      {unavailable && (
        <span title="Git could not read this repository's status (it may have timed out)">
          <TriangleAlert aria-hidden className="size-3" />
          <span className="sr-only">Git status unavailable</span>
        </span>
      )}
      {busy && (
        <span title="Git action running">
          <Loader aria-hidden className="size-3 animate-spin" />
          <span className="sr-only">Git action running</span>
        </span>
      )}
      {ahead > 0 && (
        <span className="font-mono" title={`${plural(ahead, "commit")} to push`}>
          <span aria-hidden>↑{ahead}</span>
          <span className="sr-only">{plural(ahead, "commit")} to push</span>
        </span>
      )}
      {behind > 0 && (
        <span
          className="font-mono"
          title={`${plural(behind, "commit")} to pull (as of last fetch)`}
        >
          <span aria-hidden>↓{behind}</span>
          <span className="sr-only">{plural(behind, "commit")} to pull (as of last fetch)</span>
        </span>
      )}
      {changes > 0 && (
        <span
          className="inline-flex items-center gap-1"
          title={changedItems}
        >
          <span aria-hidden className="size-1.5 rounded-full bg-amber-500" />
          <span aria-hidden>{plural(changes, "change")}</span>
          <span className="sr-only">{changedItems}</span>
        </span>
      )}
    </span>
  );
}
