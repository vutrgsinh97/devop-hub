import type { ProcessNotification } from "@/types";

/** How the service or the build command ended. */
export function exitDetail({ detail }: ProcessNotification): string {
  return detail?.signal ? `signal ${detail.signal}` : `code ${detail?.code}`;
}

/** What the bell and the macOS notification say. */
export function processNotificationText(notification: ProcessNotification): string {
  const { kind, serviceName } = notification;
  if (kind === "build_failed") return `${serviceName} build failed`;
  return `${serviceName} stopped unexpectedly (${exitDetail(notification)})`;
}
