import type { RedmineParent } from "@/types";

/** `Epic #12 · Subject`; "Parent" while the tracker is not known. */
export function parentLabel({ id, subject, tracker }: RedmineParent): string {
  const name = `${tracker ?? "Parent"} #${id}`;
  return subject ? `${name} · ${subject}` : name;
}
