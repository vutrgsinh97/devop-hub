import { FormError } from "@/components/FormError";
import { canSave, toDrafts, type ScannedSource } from "@/components/serviceRows";
import { SuggestionList } from "@/components/SuggestionList";
import { Button } from "@/components/ui/button";
import { DialogFooter } from "@/components/ui/dialog";
import type { SaveSources } from "@/hooks/useSaveSources";

interface ReviewSourcesProps {
  sources: ScannedSource[];
  /** Takes an update, as rows can be edited while a save is running. */
  onChange: (update: (current: ScannedSource[]) => ScannedSource[]) => void;
  saving: SaveSources;
  onCancel: () => void;
  onBack: () => void;
  /** Called after a save with the paths that were saved. */
  onSaved?: (paths: string[]) => void;
}

/** The suggestions of several folders, saved together. */
export function ReviewSources({
  sources,
  onChange,
  saving,
  onCancel,
  onBack,
  onSaved,
}: ReviewSourcesProps) {
  async function saveAll() {
    const saved = await saving.save(toDrafts(sources));
    // After a partial failure only the unsaved sources are left to correct and retry.
    onChange((current) => current.filter((source) => !saved.includes(source.path)));
    onSaved?.(saved);
  }

  return (
    <>
      <div className="flex min-h-0 flex-col gap-4 overflow-auto">
        {sources.map((source) => (
          <section key={source.path} aria-label={source.path} className="grid gap-2">
            <h3 className="font-mono text-xs break-all">{source.path}</h3>
            <SuggestionList
              tickable
              rows={source.rows}
              onChange={(rows) =>
                onChange((current) =>
                  current.map((item) => (item.path === source.path ? { ...item, rows } : item)),
                )
              }
            />
            {!source.rows.some((row) => row.ticked) && (
              <p className="text-sm text-muted-foreground">
                Nothing ticked: this folder will not be added.
              </p>
            )}
          </section>
        ))}
      </div>
      <FormError message={saving.error} />
      <DialogFooter>
        <Button variant="outline" disabled={saving.busy} onClick={onCancel}>
          Cancel
        </Button>
        <Button variant="outline" disabled={saving.busy} onClick={onBack}>
          Back
        </Button>
        <Button disabled={saving.busy || !canSave(sources)} onClick={() => void saveAll()}>
          {saving.busy ? "Saving…" : "Save all"}
        </Button>
      </DialogFooter>
    </>
  );
}
