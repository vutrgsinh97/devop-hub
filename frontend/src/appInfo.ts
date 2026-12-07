import type { ServiceInfo } from "@/types";

export const APP_NAME = "devops-hub";
const FALLBACK_VERSION = "v0.0.3";
// Shown only until the service has told its own folder.
export const DATA_FOLDER = "~/Library/Application Support/devops-hub/";
export const START_COMMAND = "cargo run -p hub-daemon";
export const OFFLINE_MESSAGE = `Background service is not running — start it with \`${START_COMMAND}\``;

export function versionLabel(info: ServiceInfo | undefined): string {
  if (!info) return FALLBACK_VERSION;
  return info.version.startsWith("v") ? info.version : `v${info.version}`;
}

/** The service's own address once known, else the host serving this page. */
export function serviceAddress(info: ServiceInfo | undefined): string {
  return info ? `127.0.0.1:${info.port}` : window.location.host;
}

export function servicePort(info: ServiceInfo | undefined): string {
  return info ? String(info.port) : window.location.port || "—";
}
