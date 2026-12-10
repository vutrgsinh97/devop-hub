import { idleRuntime, isActive } from "./serviceActions";
import { servicesOf } from "./sources";
import type { Service, ServiceRuntime, Workspace } from "./types";

export type Runtimes = Record<string, ServiceRuntime>;

export function runtimeOf(runtimes: Runtimes, service: Service): ServiceRuntime {
  return runtimes[service.id] ?? idleRuntime;
}

/** "Running" in counts and lists means the service has a process, whatever its status. */
export function runningServices(services: Service[], runtimes: Runtimes): Service[] {
  return services.filter((service) => isActive(runtimeOf(runtimes, service)));
}

export function workspaceServices(workspace: Workspace): Service[] {
  return servicesOf(workspace).map((item) => item.service);
}

/** Whether some service has a process, or a job holding it, and is not stopping already. */
export function canStopWorkspace(workspace: Workspace, runtimes: Runtimes): boolean {
  return workspaceServices(workspace).some((service) => {
    const runtime = runtimeOf(runtimes, service);
    return runtime.status.state !== "stopping" && (isActive(runtime) || Boolean(runtime.heldBy));
  });
}

export function formatCpu(percent: number): string {
  return `${percent.toFixed(1)}%`;
}

export function formatRam(megabytes: number): string {
  return `${Math.round(megabytes)} MB`;
}
