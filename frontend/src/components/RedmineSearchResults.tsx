import { useState } from "react";
import { ChevronRight } from "lucide-react";
import { ErrorBanner } from "@/components/ErrorBanner";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { useRedmineChildren, useRedmineSearch } from "@/hooks/useTasks";
import { searchedNumber } from "@/redmineSearch";
import type { RedmineIssue, RedmineIssueInfo } from "@/types";

interface RowActions {
  /** The saved cards by address, hidden ones too. */
  saved: ReadonlyMap<string, RedmineIssue>;
  onOpen: (issue: RedmineIssueInfo, opener: HTMLElement) => void;
}

interface RedmineSearchResultsProps extends RowActions {
  query: string;
}

/** What Redmine itself finds, as a tree that is read level by level. */
export function RedmineSearchResults({ query, ...actions }: RedmineSearchResultsProps) {
  const { data: found, error } = useRedmineSearch(query);

  function results() {
    if (error) return <ErrorBanner message={error} />;
    if (!found) return <p className="text-sm text-muted-foreground">Searching…</p>;
    if (found.length === 0) {
      return <p className="text-sm text-muted-foreground">No matching tickets</p>;
    }
    // A searched number comes with its children, so its row starts open.
    const number = searchedNumber(query);
    const root = found.find((issue) => issue.id === number);
    if (root) {
      const children = found.filter((issue) => issue !== root);
      return (
        <ul>
          <ResultRow issue={root} foundChildren={children} {...actions} />
        </ul>
      );
    }
    return (
      <ul>
        {found.map((issue) => (
          <ResultRow key={issue.id} issue={issue} {...actions} />
        ))}
      </ul>
    );
  }

  return (
    <section aria-label="From Redmine" className="flex flex-col gap-2">
      <h2 className="font-medium [overflow-wrap:anywhere]">From Redmine: "{query}"</h2>
      {results()}
    </section>
  );
}

interface ResultRowProps extends RowActions {
  issue: RedmineIssueInfo;
  /** Already read; the row then starts open. */
  foundChildren?: RedmineIssueInfo[];
}

function ResultRow({ issue, foundChildren, ...actions }: ResultRowProps) {
  const [open, setOpen] = useState(foundChildren !== undefined);
  const card = actions.saved.get(issue.url);
  const unreadNotes = Boolean(card && card.newNotes > 0);

  return (
    <li>
      <div className="flex items-start gap-1 rounded-md py-0.5 hover:bg-muted/50">
        <Button
          variant="ghost"
          size="icon-sm"
          aria-expanded={open}
          aria-label={`Subtasks of #${issue.id}`}
          onClick={() => setOpen(!open)}
        >
          <ChevronRight className={open ? "rotate-90" : undefined} />
        </Button>
        <button
          type="button"
          data-issue-url={issue.url}
          className="flex min-w-0 flex-1 flex-wrap items-center gap-x-2 gap-y-1 rounded-md py-1 text-left outline-none [overflow-wrap:anywhere] focus-visible:ring-3 focus-visible:ring-ring/50"
          onClick={(event) => actions.onOpen(issue, event.currentTarget)}
        >
          {unreadNotes && <span aria-hidden className="size-2 shrink-0 rounded-full bg-primary" />}
          <span>
            {unreadNotes && <span className="sr-only">Chưa đọc: </span>}
            {issue.tracker && `${issue.tracker} `}#{issue.id} {issue.subject}
          </span>
          {issue.status && <Badge variant="secondary">{issue.status}</Badge>}
          {issue.assignee && <span className="text-muted-foreground">{issue.assignee}</span>}
          {card && <Badge variant="outline">Saved</Badge>}
        </button>
      </div>
      {open && (
        <div className="pl-6">
          {foundChildren ? (
            <Subtasks issues={foundChildren} {...actions} />
          ) : (
            <LoadedSubtasks issueId={issue.id} {...actions} />
          )}
        </div>
      )}
    </li>
  );
}

/** The subtask tree of one issue, also shown under a saved card. */
export function LoadedSubtasks({ issueId, ...actions }: RowActions & { issueId: number }) {
  const { data: children, error } = useRedmineChildren(issueId);

  if (error) return <ErrorBanner message={error} />;
  if (!children) return <p className="py-1 text-sm text-muted-foreground">Loading…</p>;
  return <Subtasks issues={children} {...actions} />;
}

function Subtasks({ issues, ...actions }: RowActions & { issues: RedmineIssueInfo[] }) {
  if (issues.length === 0) {
    return <p className="py-1 text-sm text-muted-foreground">No subtasks</p>;
  }
  return (
    <ul>
      {issues.map((issue) => (
        <ResultRow key={issue.id} issue={issue} {...actions} />
      ))}
    </ul>
  );
}
