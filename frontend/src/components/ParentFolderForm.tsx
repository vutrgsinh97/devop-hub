import { useState } from "react";
import { findRepos } from "@/api/client";
import { FormError } from "@/components/FormError";
import { PathField, relativePathError } from "@/components/PathField";
import { ReviewSources } from "@/components/ReviewSources";
import { scanSource, type ScannedSource } from "@/components/serviceRows";
import { Button } from "@/components/ui/button";
import { DialogFooter } from "@/components/ui/dialog";
import { useRequest } from "@/hooks/useRequest";
import type { SaveSources } from "@/hooks/useSaveSources";
import { alreadyAddedMessage, findSourceOwner, normalizePath, plural, relativeCwd } from "@/sources";
import type { Workspace } from "@/types";

interface ParentFolderFormProps {
  workspaces: Workspace[];
  onCancel: () => void;
  saving: SaveSources;
  onAddFolders: (folders: string[]) => void;
}

interface Found {
  parent: string;
  repos: string[];
}

/** Steps: find repos under the folder, tick some, scan them, review, save all. */
export function ParentFolderForm({
  workspaces,
  onCancel,
  saving,
  onAddFolders,
}: ParentFolderFormProps) {
  const [path, setPath] = useState("");
  const [found, setFound] = useState<Found>();
  const [ticked, setTicked] = useState<string[]>([]);
  const [review, setReview] = useState<ScannedSource[]>();
  const search = useRequest();
  const scanning = useRequest();

  const repos = (found?.repos ?? []).map((full) => {
    const relative = relativeCwd(found?.parent ?? "", full);
    return {
      // The parent can be a repo itself.
      label: relative === "." ? full : relative,
      full,
      owner: findSourceOwner(workspaces, full),
    };
  });

  function clearResults() {
    saving.reset();
    scanning.reset();
    setFound(undefined);
    setTicked([]);
    setReview(undefined);
  }

  function changePath(next: string) {
    setPath(next);
    search.reset();
    // The repo list belongs to the searched folder.
    clearResults();
  }

  function submit() {
    const folder = normalizePath(path);
    if (!folder.startsWith("/")) return search.setError(relativePathError);
    clearResults();
    void search.run(
      () => findRepos(folder),
      (list) => setFound({ parent: folder, repos: list }),
    );
  }

  // A repo can become a source while it is ticked or under review, e.g. through the
  // folder browser; it is then left out.
  const chosen = repos.filter((repo) => !repo.owner && ticked.includes(repo.full));
  const reviewed = review?.filter((source) => !findSourceOwner(workspaces, source.path));

  function tick(full: string, checked: boolean) {
    scanning.reset();
    setTicked((current) => (checked ? [...current, full] : current.filter((item) => item !== full)));
  }

  function scanTicked() {
    // In list order, whatever the order of ticking.
    void scanning.run(() => Promise.all(chosen.map((repo) => scanSource(repo.full))), setReview);
  }

  function back() {
    saving.reset();
    setReview(undefined);
  }

  return (
    <>
      <PathField
        label="Parent folder path"
        submitLabel="Find repos"
        value={path}
        error={search.error}
        busy={search.busy}
        disabled={saving.busy}
        placeholder="/Users/me/code"
        onChange={changePath}
        onSubmit={submit}
        onAddFolders={onAddFolders}
      />
      {reviewed ? (
        <ReviewSources
          sources={reviewed}
          onChange={(update) => setReview((current) => current && update(current))}
          saving={saving}
          onCancel={onCancel}
          onBack={back}
          onSaved={(saved) =>
            setTicked((current) => current.filter((item) => !saved.includes(item)))
          }
        />
      ) : (
        <>
          {found && (
            // The wrapper scrolls: a fieldset does not shrink reliably as a flex item.
            <div className="min-h-0 overflow-auto">
              <fieldset className="grid min-w-0 gap-1">
                <legend className="mb-2 text-sm text-muted-foreground">
                  {plural(repos.length, "repo")} found under{" "}
                  <span className="break-all">{found.parent}</span>
                </legend>
                {repos.map(({ label, full, owner }) => (
                  <label key={full} className="flex items-start gap-3 rounded-lg border p-2 text-sm">
                    <input
                      type="checkbox"
                      className="mt-0.5 size-4 shrink-0 accent-primary"
                      checked={!owner && ticked.includes(full)}
                      disabled={owner !== undefined}
                      onChange={(event) => tick(full, event.target.checked)}
                    />
                    <span className="grid min-w-0 gap-0.5">
                      <span className="font-mono text-xs break-all">{label}</span>
                      {owner && (
                        <span className="text-destructive">{alreadyAddedMessage(owner)}</span>
                      )}
                    </span>
                  </label>
                ))}
              </fieldset>
            </div>
          )}
          <FormError message={scanning.error} />
          <DialogFooter>
            <Button variant="outline" onClick={onCancel}>
              Cancel
            </Button>
            <Button disabled={scanning.busy || chosen.length === 0} onClick={scanTicked}>
              {scanning.busy ? "Scanning…" : "Scan"}
              {!scanning.busy && chosen.length > 0 && ` ${plural(chosen.length, "repo")}`}
            </Button>
          </DialogFooter>
        </>
      )}
    </>
  );
}
