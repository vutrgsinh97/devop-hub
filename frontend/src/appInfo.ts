export const APP_NAME = "devops-hub";
export const APP_VERSION = "v0.0.1";
export const SERVICE_PORT = 7788;
export const SERVICE_ADDRESS = `127.0.0.1:${SERVICE_PORT}`;
export const DATA_FOLDER = "~/Library/Application Support/devops-hub/";
export const START_COMMAND = "cargo run -p hub-daemon";
export const OFFLINE_MESSAGE = `Background service is not running — start it with \`${START_COMMAND}\``;
