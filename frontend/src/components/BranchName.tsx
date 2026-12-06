import { GitBranch } from "lucide-react";

interface BranchNameProps {
  branch: string | null;
  owner: "Source" | "Service";
}

/** The checked-out branch of a source or a service; nothing when there is none to show. */
export function BranchName({ branch, owner }: BranchNameProps) {
  if (!branch) return null;
  return (
    // The fixed maximum also keeps a long name from widening a table column.
    <span
      className="inline-flex max-w-48 min-w-0 items-center gap-1 font-mono"
      // A row can show both, and they look alike.
      title={`${owner} branch: ${branch}`}
    >
      <GitBranch aria-hidden className="size-3 shrink-0" />
      <span className="sr-only">{owner} branch </span>
      <span className="truncate">{branch}</span>
    </span>
  );
}
