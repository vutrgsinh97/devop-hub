import { useRef, useState, type ReactNode, type RefObject } from "react";
import { Check, ExternalLink, Loader } from "lucide-react";
import { redminePrompt } from "@/agentPrompt";
import { CopyPromptButton } from "@/components/CopyPromptButton";
import { ErrorBanner } from "@/components/ErrorBanner";
import { Markdown } from "@/components/Markdown";
import { TaskItemRow } from "@/components/TaskItemRow";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Sheet,
  SheetContent,
  SheetDescription,
  SheetHeader,
  SheetTitle,
} from "@/components/ui/sheet";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { usePageDrawer } from "@/hooks/usePageDrawer";
import { useRedmineIssue, type Tasks } from "@/hooks/useTasks";
import { parentLabel } from "@/parentLabel";
import { deadline, formatDate, timeAgo } from "@/taskTime";
import type { RedmineIssue, RedmineIssueDetails, RedmineNote } from "@/types";

/** `unsaved`: found by a search, so there is nothing to mark seen. */
export type DrawerIssue = RedmineIssue & { unsaved?: boolean };

interface RedmineDrawerProps {
  /** Missing: the drawer is closed. */
  issue: DrawerIssue | undefined;
  /** The saved Redmine address. */
  server: string | undefined;
  tasks: Tasks;
  /** The element the issue was last opened from. */
  opener: RefObject<HTMLElement | null>;
  onClose: () => void;
}

/** One issue beside the list, read from Redmine while it is open. */
export function RedmineDrawer({ issue, server, tasks, opener, onClose }: RedmineDrawerProps) {
  // The content stays while the drawer slides out.
  const lastIssue = useRef(issue);
  if (issue) lastIssue.current = issue;
  const shown = issue ?? lastIssue.current;
  const drawer = usePageDrawer(() => {
    // A card and a search result can share an address, so the element itself comes first.
    if (opener.current?.isConnected) {
      opener.current.focus();
      return;
    }
    if (!shown) return;
    const selector = `[data-issue-url="${CSS.escape(shown.url)}"]`;
    document.querySelector<HTMLElement>(selector)?.focus();
  });

  return (
    <Sheet modal={false} open={Boolean(issue)} onOpenChange={(open) => !open && onClose()}>
      <SheetContent {...drawer}>
        {shown && (
          // Keyed: the chosen tab and what was loaded belong to one issue.
          <DrawerBody
            key={shown.url}
            issue={shown}
            // Only the server that is connected now can be asked.
            live={shown.url === `${server}/issues/${shown.id}`}
            tasks={tasks}
          />
        )}
      </SheetContent>
    </Sheet>
  );
}

interface DrawerBodyProps {
  issue: DrawerIssue;
  live: boolean;
  tasks: Tasks;
}

function DrawerBody({ issue, live, tasks }: DrawerBodyProps) {
  const [marks, setMarks] = useState(0);
  const [marking, setMarking] = useState(false);
  // Not `tasks.revision`: it also counts up on window focus, and each load asks Redmine.
  const revision = `${marks}:${issue.newNotes}:${issue.updatedOn}`;
  const { data: details, error } = useRedmineIssue(live ? issue.id : undefined, revision);
  const tracker = details?.tracker ?? issue.tracker;

  async function markNotesSeen(newestShown: number) {
    setMarking(true);
    await tasks.markNotesSeen(issue.id, newestShown);
    setMarking(false);
    // A note written after the last refetch changes nothing on the issue when marked.
    setMarks((current) => current + 1);
  }

  const pending = error ? (
    <ErrorBanner message={error} />
  ) : (
    <p className="flex items-center gap-2 text-muted-foreground">
      <Loader aria-hidden className="size-4 animate-spin" />
      Loading…
    </p>
  );
  const activity = issue.items.length > 0 && (
    <ul className="divide-y border-t">
      {issue.items.map((item) => (
        <TaskItemRow
          key={item.id}
          item={item}
          onSeen={() => void tasks.markSeen("redmine", [item.id])}
        />
      ))}
    </ul>
  );

  return (
    <>
      <SheetHeader className="items-start gap-2 pr-12">
        <SheetTitle className="[overflow-wrap:anywhere]">
          {tracker && `${tracker} `}#{issue.id} {details?.subject ?? issue.subject}
        </SheetTitle>
        <SheetDescription className="sr-only">Details of the Redmine issue</SheetDescription>
        <div className="flex flex-wrap gap-2">
          <Button variant="outline" size="sm" asChild>
            <a href={issue.url} target="_blank" rel="noreferrer">
              <ExternalLink />
              Open in Redmine
            </a>
          </Button>
          <CopyPromptButton text={redminePrompt(issue)} />
        </div>
      </SheetHeader>
      <div className="@container min-h-0 flex-1 overflow-auto px-4 pb-4">
        {live ? (
          <Tabs defaultValue="info">
            <TabsList aria-label="Issue">
              <TabsTrigger value="info">Info</TabsTrigger>
              <TabsTrigger value="notes">Notes</TabsTrigger>
            </TabsList>
            <TabsContent value="info">
              {details ? <Details details={details} url={issue.url} /> : pending}
              {activity}
            </TabsContent>
            <TabsContent value="notes">
              {details ? (
                <Notes
                  notes={details.notes}
                  marking={marking}
                  onMarkSeen={issue.unsaved ? undefined : markNotesSeen}
                />
              ) : (
                pending
              )}
            </TabsContent>
          </Tabs>
        ) : (
          activity
        )}
      </div>
    </>
  );
}

function Field({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="flex gap-2">
      <dt className="w-28 shrink-0 text-muted-foreground">{label}</dt>
      <dd className="min-w-0 [overflow-wrap:anywhere]">{children ?? "—"}</dd>
    </div>
  );
}

function DueDate({ date }: { date: string }) {
  const { past, distance } = deadline(date);
  return (
    <span className={past ? "text-destructive" : undefined}>
      {formatDate(date)} ({distance})
    </span>
  );
}

function Details({ details, url }: { details: RedmineIssueDetails; url: string }) {
  const { parent, startDate, dueDate, doneRatio, estimatedHours } = details;
  return (
    <>
      {parent && (
        <p className="[overflow-wrap:anywhere]">
          <a
            href={url.replace(/\d+$/, String(parent.id))}
            target="_blank"
            rel="noreferrer"
            className="underline-offset-4 hover:underline"
          >
            {parentLabel(parent)}
          </a>
        </p>
      )}
      <p className="text-muted-foreground">
        Added by {details.author}{" "}
        <time dateTime={new Date(details.createdOn).toISOString()}>
          {timeAgo(details.createdOn)}
        </time>
        {" · Updated "}
        <time dateTime={new Date(details.updatedOn).toISOString()}>
          {timeAgo(details.updatedOn)}
        </time>
      </p>
      <div className="grid gap-x-6 gap-y-2 @md:grid-cols-2">
        <dl className="flex flex-col gap-2">
          <Field label="Status">{details.status}</Field>
          <Field label="Priority">{details.priority}</Field>
          <Field label="Assignee">{details.assignee}</Field>
          <Field label="Category">{details.category}</Field>
          <Field label="Target version">{details.targetVersion}</Field>
        </dl>
        <dl className="flex flex-col gap-2">
          <Field label="Start date">{startDate && formatDate(startDate)}</Field>
          <Field label="Due date">{dueDate && <DueDate date={dueDate} />}</Field>
          <Field label="% Done">{doneRatio !== undefined ? `${doneRatio}%` : undefined}</Field>
          <Field label="Estimated time">
            {estimatedHours !== undefined ? `${estimatedHours} h` : undefined}
          </Field>
        </dl>
      </div>
      <dl>
        <Field label="Project">{details.project}</Field>
      </dl>
      {details.description && <Markdown text={details.description} />}
    </>
  );
}

interface NotesProps {
  notes: RedmineNote[];
  marking: boolean;
  /** Takes the id of the newest note shown. Missing: nothing can be marked. */
  onMarkSeen: ((noteId: number) => void) | undefined;
}

function Notes({ notes, marking, onMarkSeen }: NotesProps) {
  return (
    <>
      {notes.length === 0 ? (
        <p className="text-muted-foreground">No notes.</p>
      ) : (
        <ul className="divide-y">
          {notes.map((note) => (
            <li key={note.id} className="py-2 first:pt-0">
              <div className="flex flex-wrap items-center gap-2">
                <span className="font-medium">{note.author}</span>
                <time
                  className="text-muted-foreground"
                  dateTime={new Date(note.createdOn).toISOString()}
                >
                  {timeAgo(note.createdOn)}
                </time>
                {note.isNew && <Badge>New</Badge>}
              </div>
              <Markdown text={note.text} />
            </li>
          ))}
        </ul>
      )}
      {onMarkSeen && (
        <Button
          variant="outline"
          size="sm"
          className="self-start"
          disabled={marking || !notes.some((note) => note.isNew)}
          onClick={() => onMarkSeen(Math.max(...notes.map((note) => note.id)))}
        >
          <Check />
          Mark notes seen
        </Button>
      )}
    </>
  );
}
