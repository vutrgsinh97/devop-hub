import type { Service, ServiceAction, ServiceRuntime } from "./types";

export const idleRuntime: ServiceRuntime = {
  status: { state: "stopped" },
  ports: [],
  cpuPercent: 0,
  ramMb: 0,
};

export const actionLabels: Record<ServiceAction, string> = {
  run: "Run",
  stop: "Stop",
  restart: "Restart",
  build: "Build",
  buildRestart: "Build + Restart",
};

export function isActive(runtime: ServiceRuntime): boolean {
  return runtime.pid !== undefined;
}

/** The background service refuses to remove a service unless it is stopped or exited. */
export function canRemove(runtime: ServiceRuntime): boolean {
  const { state } = runtime.status;
  return state === "stopped" || state === "exited";
}

/** Why a held service cannot be started. */
export function heldText({ ticket }: { ticket: number }): string {
  return `Held by job #${ticket}`;
}

export function canRunAction(
  action: ServiceAction,
  service: Service,
  runtime: ServiceRuntime,
): boolean {
  const { state } = runtime.status;
  // The background service refuses to start or build what a job holds. Its Stop fails the
  // job, so it also applies during a build and without a process.
  if (runtime.heldBy) return action === "stop" && state !== "stopping";
  if (state === "stopping" || state === "building") return false;
  if (state === "starting") return action === "stop";

  switch (action) {
    case "run":
      return !isActive(runtime) && service.run !== "";
    case "stop":
    case "restart":
      return isActive(runtime);
    case "build":
      return Boolean(service.build);
    case "buildRestart":
      return Boolean(service.build) && service.run !== "";
  }
}
