import { useState } from "react";
import { LogViewer } from "@/components/LogViewer";
import { PageHeading } from "@/components/PageHeading";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { serviceLabel, servicesOf } from "@/sources";
import type { ServiceLog, Workspace } from "@/types";

interface LogsPageProps {
  workspaces: Workspace[];
  log: ServiceLog | undefined;
  onWatchLog: (serviceId: string | undefined) => void;
}

export function LogsPage({ workspaces, log, onWatchLog }: LogsPageProps) {
  const [workspaceId, setWorkspaceId] = useState<string>();
  const [serviceId, setServiceId] = useState<string>();
  const workspace = workspaces.find((item) => item.id === workspaceId) ?? workspaces[0];
  const services = workspace
    ? servicesOf(workspace).map(({ source, service }) => ({
        id: service.id,
        name: serviceLabel(source, service),
        service,
      }))
    : [];
  const selected = services.find((item) => item.id === serviceId) ?? services[0];

  return (
    <>
      <PageHeading title="Logs" description="Output of one service.">
        <div className="flex flex-wrap gap-2">
          <Picker
            label="Workspace"
            value={workspace?.id}
            options={workspaces}
            onChange={setWorkspaceId}
          />
          <Picker label="Service" value={selected?.id} options={services} onChange={setServiceId} />
        </div>
      </PageHeading>
      <LogViewer
        service={selected?.service}
        title={selected?.name}
        log={log}
        onWatch={onWatchLog}
        className="min-h-72 flex-1"
      />
    </>
  );
}

interface PickerProps {
  label: string;
  value: string | undefined;
  options: { id: string; name: string }[];
  onChange: (id: string) => void;
}

function Picker({ label, value, options, onChange }: PickerProps) {
  return (
    <Select value={value ?? ""} onValueChange={onChange}>
      <SelectTrigger className="w-56" aria-label={label}>
        <SelectValue placeholder={label} />
      </SelectTrigger>
      <SelectContent>
        {options.map((option) => (
          <SelectItem key={option.id} value={option.id}>
            {option.name}
          </SelectItem>
        ))}
      </SelectContent>
    </Select>
  );
}
