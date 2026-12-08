import type { RedmineIssue } from "@/types";

/** The issue number a query asks for, with or without `#`, as the service reads it. */
export function searchedNumber(query: string): number | undefined {
  const digits = /^#?(\d+)$/.exec(query.trim())?.[1];
  return digits === undefined ? undefined : Number(digits);
}

/** Without case and accents; `đ` has no accent to strip. */
function plain(text: string): string {
  return text.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase().replaceAll("đ", "d");
}

/** Whether a saved card has the text in its number or subject, or in those of its parent. */
export function matchesSearch({ id, subject, parent }: RedmineIssue, query: string): boolean {
  const wanted = plain(query.trim());
  const number = searchedNumber(query);
  // A whole number names one issue: #3177 is not #31770.
  const matches = (issueId: number, text: string) =>
    (number === undefined ? `#${issueId}`.includes(wanted) : issueId === number) ||
    plain(text).includes(wanted);
  return matches(id, subject) || (parent !== undefined && matches(parent.id, parent.subject));
}
