import { useEffect, useState } from "react";
import { FormError } from "@/components/FormError";
import { ReviewSources } from "@/components/ReviewSources";
import { scanSource, type ScannedSource } from "@/components/serviceRows";
import { Button } from "@/components/ui/button";
import { DialogFooter } from "@/components/ui/dialog";
import { useRequest } from "@/hooks/useRequest";
import type { SaveSources } from "@/hooks/useSaveSources";
import { alreadyAddedMessage, findSourceOwner } from "@/sources";
import type { Workspace } from "@/types";

interface PickedFoldersProps {
  /** The folders ticked in the folder browser. */
  folders: string[];
  workspaces: Workspace[];
  saving: SaveSources;
  onCancel: () => void;
  onBack: () => void;
}

/** Scans the picked folders and lets their suggestions be reviewed and saved. */
export function PickedFolders({
  folders,
  workspaces,
  saving,
  onCancel,
  onBack,
}: PickedFoldersProps) {
  // Decided once: saved folders must not turn into "already added" ones during the review.
  const [{ fresh, taken }] = useState(() => {
    const checked = folders.map((path) => ({ path, owner: findSourceOwner(workspaces, path) }));
    return {
      fresh: checked.filter((item) => !item.owner).map((item) => item.path),
      taken: checked.flatMap(({ path, owner }) => (owner ? [{ path, owner }] : [])),
    };
  });
  const [review, setReview] = useState<ScannedSource[]>();
  const scanning = useRequest();

  function scan() {
    void scanning.run(() => Promise.all(fresh.map(scanSource)), setReview);
  }

  // Scans once when the folders arrive; later scans are retries.
  useEffect(scan, []);

  return (
    <>
      {taken.map(({ path, owner }) => (
        <p key={path} className="text-sm text-muted-foreground">
          <span className="font-mono text-xs break-all">{path}</span> is left out.{" "}
          {alreadyAddedMessage(owner)}
        </p>
      ))}
      {review ? (
        <ReviewSources
          sources={review}
          onChange={(update) => setReview((current) => current && update(current))}
          saving={saving}
          onCancel={onCancel}
          onBack={onBack}
        />
      ) : (
        <>
          {scanning.busy && <p className="text-sm text-muted-foreground">Scanning…</p>}
          <FormError message={scanning.error} />
          <DialogFooter>
            <Button variant="outline" onClick={onCancel}>
              Cancel
            </Button>
            <Button variant="outline" onClick={onBack}>
              Back
            </Button>
            {scanning.error && <Button onClick={scan}>Retry</Button>}
          </DialogFooter>
        </>
      )}
    </>
  );
}
