import { Cpu, FolderKanban, MemoryStick, Play, type LucideIcon } from "lucide-react";
import { PageHeading } from "@/components/PageHeading";
import { PortLinks } from "@/components/PortLinks";
import { ServiceActions } from "@/components/ServiceActions";
import { StatusBadge } from "@/components/StatusBadge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { usePressLock } from "@/hooks/usePressLock";
import { formatCpu, formatRam, runtimeOf, type Runtimes } from "@/metrics";
import type { Navigate } from "@/navigation";
import { isActive } from "@/serviceActions";
import { serviceLabel, servicesOf } from "@/sources";
import type { Service, ServiceAction, Workspace } from "@/types";

interface OverviewPageProps {
  workspaces: Workspace[];
  runtimes: Runtimes;
  onNavigate: Navigate;
  onAction: (service: Service, action: ServiceAction) => void;
}

export function OverviewPage({ workspaces, runtimes, onNavigate, onAction }: OverviewPageProps) {
  const all = workspaces.flatMap((workspace) =>
    servicesOf(workspace).map((item) => ({
      ...item,
      workspace,
      runtime: runtimeOf(runtimes, item.service),
    })),
  );
  const running = all.filter((row) => isActive(row.runtime));
  // A row that leaves or joins the list moves another service's Stop under the pointer.
  const listLock = usePressLock(running.map((row) => row.service.id).join());
  const totalCpu = running.reduce((sum, row) => sum + row.runtime.cpuPercent, 0);
  const totalRam = running.reduce((sum, row) => sum + row.runtime.ramMb, 0);

  return (
    <>
      <PageHeading title="Overview" description="All workspaces on this Mac." />
      <div className="grid gap-4 sm:grid-cols-2 xl:grid-cols-4">
        <StatCard label="Workspaces" value={String(workspaces.length)} icon={FolderKanban} />
        <StatCard label="Services running" value={`${running.length} / ${all.length}`} icon={Play} />
        <StatCard label="Total CPU" value={formatCpu(totalCpu)} icon={Cpu} />
        <StatCard label="Total RAM" value={formatRam(totalRam)} icon={MemoryStick} />
      </div>
      <Card className="shrink-0">
        <CardHeader>
          <CardTitle>Running services</CardTitle>
        </CardHeader>
        <CardContent>
          {running.length === 0 ? (
            <p className="text-muted-foreground">No service is running.</p>
          ) : (
            <Table aria-label="Running services">
              <TableHeader>
                <TableRow>
                  <TableHead>Service</TableHead>
                  <TableHead>Workspace</TableHead>
                  <TableHead>Status</TableHead>
                  <TableHead>Ports</TableHead>
                  <TableHead className="text-right">CPU</TableHead>
                  <TableHead className="text-right">RAM</TableHead>
                  <TableHead className="text-right">Actions</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {running.map(({ workspace, source, service, runtime }) => (
                  <TableRow key={service.id}>
                    <TableCell className="font-medium">{serviceLabel(source, service)}</TableCell>
                    <TableCell>
                      <Button
                        variant="link"
                        className="px-0"
                        onClick={() =>
                          onNavigate({
                            kind: "workspace",
                            workspaceId: workspace.id,
                            focus: { sourceId: source.id, serviceId: service.id },
                          })
                        }
                      >
                        {workspace.name}
                      </Button>
                    </TableCell>
                    <TableCell>
                      <StatusBadge runtime={runtime} />
                    </TableCell>
                    <TableCell className="font-mono">
                      <PortLinks ports={runtime.ports} />
                    </TableCell>
                    <TableCell className="text-right tabular-nums">
                      {formatCpu(runtime.cpuPercent)}
                    </TableCell>
                    <TableCell className="text-right tabular-nums">
                      {formatRam(runtime.ramMb)}
                    </TableCell>
                    <TableCell>
                      <ServiceActions
                        service={service}
                        name={serviceLabel(source, service)}
                        runtime={runtime}
                        onAction={onAction}
                        listLock={listLock}
                      />
                    </TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          )}
        </CardContent>
      </Card>
    </>
  );
}

function StatCard({ label, value, icon: Icon }: { label: string; value: string; icon: LucideIcon }) {
  return (
    <Card size="sm" className="shrink-0">
      <CardHeader className="flex items-center justify-between">
        <CardTitle className="text-sm text-muted-foreground">{label}</CardTitle>
        <Icon className="size-4 text-muted-foreground" />
      </CardHeader>
      <CardContent className="text-2xl font-semibold tabular-nums">{value}</CardContent>
    </Card>
  );
}
