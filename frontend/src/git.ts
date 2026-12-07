import { ArrowDownToLine, GitBranch as GitBranchIcon, RefreshCw } from "lucide-react";
import type { MenuEntry } from "@/components/ActionMenu";
import { plural } from "@/sources";
import type { GitBranch, GitStatus, GitTarget } from "@/types";

const QUICK_BRANCH = "uat";
const DIRTY_HINT = "commit or stash first";

/** Key of a repository in busy and branch lists; a source and a service never collide. */
export function gitKey({ kind, id }: Pick<GitTarget, "kind" | "id">): string {
  return `${kind}:${id}`;
}

/** The quick-checkout branch, if it exists (local or on origin) and is not checked out. */
export function quickBranch(branches: GitBranch[] | undefined): GitBranch | undefined {
  return branches?.find((branch) => branch.name === QUICK_BRANCH && !branch.current);
}

/** "Git · main ↑1 ↓2 · 3 changes"; ahead and behind count only against an upstream. */
function menuHeading(title: string, status: GitStatus | null | undefined): string {
  if (!status) return title;
  const ahead = status.upstream && status.ahead ? ` ↑${status.ahead}` : "";
  const behind = status.upstream && status.behind ? ` ↓${status.behind}` : "";
  const changes = status.changes ? ` · ${plural(status.changes, "change")}` : "";
  return `${title} · ${status.branch}${ahead}${behind}${changes}`;
}

interface GitMenuOptions {
  /** Whose repository it is: tells apart the Git groups of one menu. */
  target: Pick<GitTarget, "kind" | "id">;
  status: GitStatus | null | undefined;
  /** The repository exists but its status could not be read. */
  statusUnknown?: boolean;
  busy: boolean;
  branches: GitBranch[] | undefined;
  onFetch: () => void;
  onPull: () => void;
  onCheckoutDialog: () => void;
  onCheckout: (branch: string) => void;
}

/** Git entries of a source's menu; none for a source without a repository. */
export function gitMenu({
  target,
  status,
  statusUnknown = false,
  busy,
  branches,
  onFetch,
  onPull,
  onCheckoutDialog,
  onCheckout,
}: GitMenuOptions): MenuEntry[] {
  // A repository whose status could not be read still gets its menu, minus what needs the status.
  if (!status && !statusUnknown) return [];
  const dirty = (status?.changes ?? 0) > 0;
  const checkoutHint = dirty ? ` (${DIRTY_HINT})` : "";
  const quick = quickBranch(branches);

  let pullLabel = "Pull";
  if (dirty) pullLabel = `Pull (${DIRTY_HINT})`;
  else if (!status) pullLabel = "Pull (status unknown)";
  else if (!status.upstream) pullLabel = "Pull (no upstream)";

  const entries: MenuEntry[] = [
    { label: "Fetch", icon: RefreshCw, disabled: busy, onSelect: onFetch },
    {
      label: pullLabel,
      icon: ArrowDownToLine,
      disabled: busy || dirty || !status?.upstream,
      onSelect: onPull,
    },
    {
      label: `Checkout…${checkoutHint}`,
      icon: GitBranchIcon,
      disabled: busy || dirty,
      onSelect: onCheckoutDialog,
    },
  ];
  if (quick) {
    entries.push({
      label: `Checkout ${quick.name}${checkoutHint}`,
      icon: GitBranchIcon,
      disabled: busy || dirty,
      onSelect: () => onCheckout(quick.name),
    });
  }
  const group = {
    id: gitKey(target),
    label: menuHeading("Git", status),
    distinctLabel: menuHeading(`Git (${target.kind})`, status),
  };
  return entries.map((entry) => ({ ...entry, group }));
}
