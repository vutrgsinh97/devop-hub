import { useState } from "react";
import { FormError } from "@/components/FormError";
import { PathField, relativePathError } from "@/components/PathField";
import { canSave, scanSource, toDrafts, type ScannedSource } from "@/components/serviceRows";
import { SuggestionList } from "@/components/SuggestionList";
import { Button } from "@/components/ui/button";
import { DialogFooter } from "@/components/ui/dialog";
import { useRequest } from "@/hooks/useRequest";
import type { SaveSources } from "@/hooks/useSaveSources";
import { alreadyAddedMessage, findSourceOwner, normalizePath } from "@/sources";
import type { Workspace } from "@/types";

interface OneFolderFormProps {
  workspaces: Workspace[];
  onCancel: () => void;
  saving: SaveSources;
  onAddFolders: (folders: string[]) => void;
}

export function OneFolderForm({ workspaces, onCancel, saving, onAddFolders }: OneFolderFormProps) {
  const [path, setPath] = useState("");
  const [scanned, setScanned] = useState<ScannedSource>();
  const request = useRequest();

  function changePath(next: string) {
    setPath(next);
    request.reset();
    saving.reset();
    // Suggestions belong to the scanned path.
    setScanned(undefined);
  }

  function scan() {
    const folder = normalizePath(path);
    if (!folder.startsWith("/")) return request.setError(relativePathError);
    const owner = findSourceOwner(workspaces, folder);
    if (owner) return request.setError(alreadyAddedMessage(owner));
    saving.reset();
    setScanned(undefined);
    void request.run(() => scanSource(folder), setScanned);
  }

  return (
    <>
      <PathField
        label="Folder path"
        submitLabel="Scan"
        value={path}
        error={request.error}
        busy={request.busy}
        disabled={saving.busy}
        placeholder="/Users/me/code/app"
        onChange={changePath}
        onSubmit={scan}
        onAddFolders={onAddFolders}
      />
      {scanned && (
        <div className="flex min-h-0 flex-col gap-3 overflow-auto">
          <SuggestionList
            tickable
            rows={scanned.rows}
            onChange={(rows) => setScanned({ ...scanned, rows })}
          />
        </div>
      )}
      <FormError message={saving.error} />
      <DialogFooter>
        <Button variant="outline" disabled={saving.busy} onClick={onCancel}>
          Cancel
        </Button>
        <Button
          disabled={saving.busy || !scanned || !canSave([scanned])}
          onClick={() => scanned && void saving.save(toDrafts([scanned]))}
        >
          {saving.busy ? "Saving…" : "Save"}
        </Button>
      </DialogFooter>
    </>
  );
}
