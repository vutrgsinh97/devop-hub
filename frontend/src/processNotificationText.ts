import type { ProcessNotification } from "@/types";

/** What the bell and the macOS notification say. */
export function processNotificationText({ kind, serviceName, detail }: ProcessNotification): string {
  if (kind === "build_failed") return `${serviceName} build lỗi`;
  const how = detail?.signal ? `signal ${detail.signal}` : `code ${detail?.code}`;
  return `${serviceName} dừng bất ngờ (${how})`;
}
