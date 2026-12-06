import { useEffect, useState } from "react";
import { errorMessage } from "@/api/client";
import { FormError } from "@/components/FormError";
import { ListSearch } from "@/components/ListSearch";
import { LockableDialog, useDialogLock } from "@/components/LockableDialog";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { gitKey, quickBranch } from "@/git";
import { useRequest } from "@/hooks/useRequest";
import { cn } from "@/lib/utils";
import type { GitBranch, GitTarget } from "@/types";

interface CheckoutDialogProps {
  /** The repository to check out a branch of; the dialog is open while it is set. */
  target: GitTarget | undefined;
  /** Keys of the repositories with a Git action running; see `gitKey`. */
  busyKeys: ReadonlySet<string>;
  /** Branches by repository key, as last loaded. */
  branches: Record<string, GitBranch[]>;
  onLoadBranches: (target: GitTarget) => Promise<void>;
  /** Rejects with a message for the dialog. */
  onCheckout: (target: GitTarget, branch: string) => Promise<void>;
  onClose: () => void;
}

export function CheckoutDialog({
  target,
  busyKeys,
  branches,
  onLoadBranches,
  onCheckout,
  onClose,
}: CheckoutDialogProps) {
  return (
    <LockableDialog open={target !== undefined} onClose={onClose} className="sm:max-w-md">
      {target && (
        <CheckoutForm
          key={gitKey(target)}
          target={target}
          sourceBusy={busyKeys.has(gitKey(target))}
          branches={branches[gitKey(target)]}
          onLoadBranches={onLoadBranches}
          onCheckout={onCheckout}
          onClose={onClose}
        />
      )}
    </LockableDialog>
  );
}

interface CheckoutFormProps {
  target: GitTarget;
  sourceBusy: boolean;
  branches: GitBranch[] | undefined;
  onLoadBranches: (target: GitTarget) => Promise<void>;
  onCheckout: (target: GitTarget, branch: string) => Promise<void>;
  onClose: () => void;
}

function CheckoutForm({
  target,
  sourceBusy,
  branches,
  onLoadBranches,
  onCheckout,
  onClose,
}: CheckoutFormProps) {
  const [query, setQuery] = useState("");
  const [selected, setSelected] = useState<string>();
  const [loadError, setLoadError] = useState<string>();
  const request = useRequest();
  useDialogLock(request.busy);

  // Branches may have changed since the menu loaded them; what is cached shows meanwhile.
  useEffect(() => {
    onLoadBranches(target).catch((error) => setLoadError(errorMessage(error)));
  }, [onLoadBranches, target]);

  const needle = query.trim().toLowerCase();
  const shown = branches?.filter((branch) => branch.name.toLowerCase().includes(needle));
  const quick = quickBranch(branches);
  const current = branches?.find((branch) => branch.current);
  // Includes the dialog's own checkout and an action started from the menu meanwhile.
  const blocked = request.busy || sourceBusy;

  function checkout(branch: string) {
    void request.run(
      () => onCheckout(target, branch),
      () => onClose(),
    );
  }

  function choose(branch: string) {
    request.reset();
    setSelected(branch);
  }

  function list() {
    if (!shown) return <p className="text-muted-foreground">Loading branches…</p>;
    if (shown.length === 0) return <p className="text-muted-foreground">No branches match</p>;
    return shown.map((branch) => (
      <Button
        key={branch.name}
        variant="ghost"
        className={cn(
          "h-auto justify-start gap-2 py-1.5 font-mono",
          branch.name === selected && "bg-accent",
        )}
        aria-pressed={branch.name === selected}
        disabled={branch.current || blocked}
        onClick={() => choose(branch.name)}
      >
        <span className="truncate">{branch.name}</span>
        {branch.current && <Badge variant="secondary">current</Badge>}
        {branch.remote && <Badge variant="outline">origin</Badge>}
      </Button>
    ));
  }

  return (
    <>
      <DialogHeader>
        <DialogTitle className="break-all">Checkout — {target.name}</DialogTitle>
        <DialogDescription className="break-words">
          {current ? `Now on ${current.name}.` : "Pick an existing branch."} Only possible without
          uncommitted changes.
        </DialogDescription>
      </DialogHeader>
      <div className="grid min-w-0 gap-3">
        {quick && (
          <Button variant="outline" disabled={blocked} onClick={() => checkout(quick.name)}>
            Checkout {quick.name}
          </Button>
        )}
        <ListSearch
          value={query}
          onChange={setQuery}
          placeholder="Search branches"
          label="Search branches"
        />
        <div className="grid max-h-64 gap-1 overflow-auto">{list()}</div>
        <FormError message={request.error ?? loadError} />
      </div>
      <DialogFooter>
        <Button variant="outline" disabled={request.busy} onClick={onClose}>
          Cancel
        </Button>
        <Button
          disabled={blocked || selected === undefined}
          onClick={() => selected && checkout(selected)}
        >
          {request.busy ? "Checking out…" : "Checkout"}
        </Button>
      </DialogFooter>
    </>
  );
}
