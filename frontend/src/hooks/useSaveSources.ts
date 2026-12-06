import { useState } from "react";
import { errorMessage } from "@/api/client";
import type { Source, SourceDraft } from "@/types";

export interface SaveSources {
  busy: boolean;
  error: string | undefined;
  reset: () => void;
  /** Resolves to the paths that were saved. */
  save: (drafts: SourceDraft[]) => Promise<string[]>;
}

/**
 * Saves sources one by one, as the API takes one at a time. It stops at the first refusal;
 * `onSaved` is called only when all of them were saved.
 */
export function useSaveSources(
  addSource: (draft: SourceDraft) => Promise<Source>,
  onSaved: (added: Source[]) => void,
): SaveSources {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();

  async function save(drafts: SourceDraft[]) {
    setBusy(true);
    setError(undefined);
    const added: Source[] = [];
    for (const draft of drafts) {
      try {
        added.push(await addSource(draft));
      } catch (failure) {
        setBusy(false);
        setError(`${draft.path}: ${errorMessage(failure)}`);
        return drafts.slice(0, added.length).map((saved) => saved.path);
      }
    }
    setBusy(false);
    onSaved(added);
    return drafts.map((saved) => saved.path);
  }

  return { busy, error, reset: () => setError(undefined), save };
}
