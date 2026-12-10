import { useState } from "react";
import { FolderKanban, Loader, ServerOff } from "lucide-react";
import { OFFLINE_MESSAGE } from "@/appInfo";
import { AddSourceDialog } from "@/components/AddSourceDialog";
import { AppHeader } from "@/components/AppHeader";
import { AppSidebar } from "@/components/AppSidebar";
import { EmptyState } from "@/components/EmptyState";
import { ManageDialog } from "@/components/ManageDialog";
import { NewWorkspaceDialog } from "@/components/NewWorkspaceDialog";
import { Notices } from "@/components/Notices";
import { NotificationBell } from "@/components/NotificationBell";
import { SidebarInset, SidebarProvider } from "@/components/ui/sidebar";
import { useHub } from "@/hooks/useHub";
import { useNotifications } from "@/hooks/useNotifications";
import { useTasks } from "@/hooks/useTasks";
import type { ManageRequest, Page } from "@/navigation";
import { LogsPage } from "@/pages/LogsPage";
import { OverviewPage } from "@/pages/OverviewPage";
import { QueuePage } from "@/pages/QueuePage";
import { SettingsPage } from "@/pages/SettingsPage";
import { TasksPage } from "@/pages/TasksPage";
import { WorkspacePage } from "@/pages/WorkspacePage";
import { WorkspacesPage } from "@/pages/WorkspacesPage";
import { WorktreesPage } from "@/pages/WorktreesPage";
import type { ProcessNotification, Source, TaskSourceName } from "@/types";

export default function App() {
  const notifications = useNotifications(openService);
  const hub = useHub(notifications.reload, notifications.receive, notifications.jobChanged);
  const { runtimes, connection, runAction } = hub;
  const tasks = useTasks(connection === "online", openTasks);
  const workspaces = hub.workspaces ?? [];
  const loaded = hub.workspaces !== undefined;
  // The visit number remounts the workspace page, so a new navigation applies its focus.
  const [{ page, visit }, setLocation] = useState<{ page: Page; visit: number }>({
    page: { kind: "overview" },
    visit: 0,
  });
  const [creating, setCreating] = useState(false);
  const [addingTo, setAddingTo] = useState<string>();
  const [managing, setManaging] = useState<ManageRequest>();
  const openNewWorkspace = () => setCreating(true);

  async function removeWorkspace(workspaceId: string) {
    await hub.removeWorkspace(workspaceId);
    navigate({ kind: "workspaces" });
  }

  function navigate(next: Page) {
    setLocation((current) => ({ page: next, visit: current.visit + 1 }));
  }

  /** The drawer took the requested issue; drop it, so that a remount cannot open it again. */
  function consumeIssue() {
    setLocation((current) =>
      current.page.kind === "tasks" && current.page.issue
        ? { page: { ...current.page, issue: undefined }, visit: current.visit }
        : current,
    );
  }

  function openTasks(tab: TaskSourceName) {
    navigate({ kind: "tasks", tab });
  }

  function openIssue(issue: string) {
    navigate({ kind: "tasks", tab: "redmine", issue });
  }

  /**
   * Opens what the event is about: the job in the queue, or else the details drawer of the
   * service, unless that was removed since.
   */
  function openService({ kind, jobId, workspaceId, serviceId }: ProcessNotification) {
    if (kind === "job_awaiting_approval" || kind === "job_failed") {
      navigate({ kind: "queue", jobId });
      return;
    }
    const workspace = workspaces.find((item) => item.id === workspaceId);
    const source = workspace?.sources.find(({ services }) =>
      services.some((service) => service.id === serviceId),
    );
    if (!source) return;
    navigate({ kind: "workspace", workspaceId, focus: { sourceId: source.id, serviceId } });
  }

  async function createWorkspace(name: string) {
    const added = await hub.addWorkspace(name);
    navigate({ kind: "workspace", workspaceId: added.id });
  }

  function showAdded(workspaceId: string, [first]: Source[]) {
    navigate({ kind: "workspace", workspaceId, focus: first && { sourceId: first.id } });
  }

  function renderPage() {
    if (page.kind === "settings") return <SettingsPage info={hub.info} />;
    if (page.kind === "worktrees") {
      return <WorktreesPage runtimes={runtimes} onChanged={() => void hub.refresh()} />;
    }
    if (page.kind === "tasks") {
      return (
        <TasksPage
          tasks={tasks}
          tab={page.tab}
          issue={page.issue}
          visit={visit}
          onIssueConsumed={consumeIssue}
          // A tab change drops the issue, so that it does not open again.
          onTabChange={(tab) => navigate({ kind: "tasks", tab })}
        />
      );
    }
    if (!loaded) {
      return connection === "offline" ? (
        <EmptyState icon={ServerOff} title="Cannot reach devops-hub" description={OFFLINE_MESSAGE} />
      ) : (
        <EmptyState
          icon={Loader}
          title="Loading"
          description="Connecting to the background service…"
        />
      );
    }
    if (workspaces.length === 0) {
      return (
        <EmptyState
          icon={FolderKanban}
          title="No workspaces yet"
          description="Create a workspace, then add source folders to run, stop or build their services."
          actionLabel="New workspace"
          onAction={openNewWorkspace}
        />
      );
    }

    switch (page.kind) {
      case "overview":
        return (
          <OverviewPage
            workspaces={workspaces}
            runtimes={runtimes}
            onNavigate={navigate}
            onAction={runAction}
          />
        );
      case "queue":
        return (
          <QueuePage
            key={visit}
            workspaces={workspaces}
            jobId={page.jobId}
            revision={hub.jobsRevision}
            onWorkspacesChanged={hub.refresh}
          />
        );
      case "logs":
        return <LogsPage workspaces={workspaces} log={hub.log} onWatchLog={hub.watchLog} />;
      case "workspace": {
        const workspace = workspaces.find((item) => item.id === page.workspaceId);
        if (workspace) {
          return (
            <WorkspacePage
              key={visit}
              workspace={workspace}
              focus={page.focus}
              runtimes={runtimes}
              log={hub.log}
              onWatchLog={hub.watchLog}
              onAction={runAction}
              onStopWorkspace={hub.stopWorkspace}
              onAddSource={() => setAddingTo(workspace.id)}
              onManage={setManaging}
              onGitChanged={() => void hub.refresh()}
              onGitFailed={hub.failDoing}
            />
          );
        }
      }
    }
    return (
      <WorkspacesPage
        workspaces={workspaces}
        runtimes={runtimes}
        onNavigate={navigate}
        onNewWorkspace={openNewWorkspace}
      />
    );
  }

  return (
    <SidebarProvider className="h-svh">
      <AppSidebar
        page={page}
        connection={connection}
        info={hub.info}
        workspaces={workspaces}
        runtimes={runtimes}
        unseenTasks={tasks.unseen}
        onNavigate={navigate}
        onNewWorkspace={openNewWorkspace}
      />
      {/* From the 2xl breakpoint (window ≥ 1536px) the page is pushed aside while the drawer is open.
          Below it the drawer overlays the page: narrow windows cannot fit the table beside it. */}
      <SidebarInset className="min-w-0 overflow-hidden [body:has([data-service-drawer][data-state=open])_&]:2xl:pr-[min(50vw,var(--container-3xl))]">
        <AppHeader
          page={page}
          workspaces={workspaces}
          bell={
            <NotificationBell
              tasks={tasks}
              notifications={notifications}
              onOpenTasks={openTasks}
              onOpenIssue={openIssue}
              onOpenService={openService}
            />
          }
          onNavigate={navigate}
          onNewWorkspace={openNewWorkspace}
        />
        <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-auto p-4 md:p-6">
          {loaded && connection === "offline" && (
            <p role="alert" className="shrink-0 rounded-lg border border-destructive/50 p-3 text-sm">
              {OFFLINE_MESSAGE}. What is shown may be out of date.
            </p>
          )}
          <Notices notices={hub.notices} workspaces={workspaces} onDismiss={hub.dismiss} />
          {renderPage()}
        </div>
      </SidebarInset>
      <NewWorkspaceDialog open={creating} onOpenChange={setCreating} onCreate={createWorkspace} />
      <AddSourceDialog
        workspace={workspaces.find((item) => item.id === addingTo)}
        workspaces={workspaces}
        onClose={() => setAddingTo(undefined)}
        onAddSource={hub.addSource}
        onSaved={showAdded}
      />
      <ManageDialog
        request={managing}
        workspaces={workspaces}
        actions={{
          renameWorkspace: hub.renameWorkspace,
          removeWorkspace,
          updateServices: hub.updateServices,
          removeSource: hub.removeSource,
          saveSharedEnv: hub.saveSharedEnv,
        }}
        onClose={() => setManaging(undefined)}
      />
    </SidebarProvider>
  );
}
