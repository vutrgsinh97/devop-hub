import type { RedmineIssue, TaskItem } from "@/types";

// The short texts the user pastes into an agent chat. Their wording is Vietnamese on purpose.

function counted(count: number, noun: string, authors: string[]): string {
  const names = authors.length > 0 ? ` (${authors.join(", ")})` : "";
  return `${count} ${noun}${names}`;
}

/** What the unseen items say, oldest first; the comments are counted as one entry. */
function newsOf(items: TaskItem[]): string[] {
  const unseen = items.filter((item) => !item.seenAt).sort((a, b) => a.occurredAt - b.occurredAt);
  const comments = unseen.filter((item) => item.kind === "comment");
  const authors = [...new Set(comments.flatMap((item) => item.actor ?? []))];
  return unseen.flatMap((item) => {
    if (item.kind !== "comment") return [item.reason];
    return item === comments[0] ? [counted(comments.length, "comment", authors)] : [];
  });
}

function promptText(title: string, url: string, news: string[]): string {
  const lines = [title, url];
  if (news.length > 0) lines.push(`New: ${news.join(", ")}`);
  return lines.join("\n");
}

export function redminePrompt(issue: RedmineIssue): string {
  const { id, url, subject, tracker, status, newNotes, newNoteAuthors, items } = issue;
  const news = newsOf(items);
  if (newNotes > 0) news.push(counted(newNotes, "note", newNoteAuthors));
  // The status of an issue that is new to the user is left out.
  const isNew = items.some((item) => !item.seenAt && item.reason === "New issue");
  const kind = tracker ? ` [${tracker}]` : "";
  const state = status && !isNew ? ` — ${status}` : "";
  return promptText(`Redmine #${id}${kind} ${subject}${state}`, url, news);
}

/** `url` is the merge request's address; `items` are its rows, newest first. */
export function gitlabPrompt(url: string, items: TaskItem[]): string {
  const iid = /\/merge_requests\/(\d+)$/.exec(url)?.[1];
  const number = iid ? ` !${iid}` : "";
  // The newest item has the current title.
  return promptText(`GitLab MR${number}: ${items[0]?.title ?? ""}`, url, newsOf(items));
}
