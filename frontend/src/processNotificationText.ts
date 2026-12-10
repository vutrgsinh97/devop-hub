import type { ProcessNotification } from "@/types";

/** How the service or the build command ended. */
export function exitDetail({ detail }: ProcessNotification): string {
  if (detail && "signal" in detail) return `signal ${detail.signal}`;
  return `code ${detail?.code}`;
}

/** What the bell and the macOS notification say. */
export function processNotificationText(notification: ProcessNotification): string {
  const { kind, serviceName, ticket } = notification;
  if (kind === "job_awaiting_approval") return `#${ticket} waits for approval`;
  if (kind === "job_failed") return `#${ticket} job failed`;
  if (kind === "build_failed") return `${serviceName} build failed`;
  return `${serviceName} stopped unexpectedly (${exitDetail(notification)})`;
}
