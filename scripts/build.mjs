// Builds the Windows installer.
// If the updater signing key is available (env TAURI_SIGNING_PRIVATE_KEY, or the file
// %USERPROFILE%\.locruss\updater.key), the installer is also signed for in-app updates.
// Without a key it still builds, just without the update signature.
import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";

const env = { ...process.env };
const args = ["tauri", "build"];
const keyFile = join(homedir(), ".locruss", "updater.key");

if (!env.TAURI_SIGNING_PRIVATE_KEY && existsSync(keyFile)) {
  env.TAURI_SIGNING_PRIVATE_KEY = keyFile; // the Tauri CLI accepts a path here
  env.TAURI_SIGNING_PRIVATE_KEY_PASSWORD ??= "";
}
if (env.TAURI_SIGNING_PRIVATE_KEY) {
  console.log("Updater signing key found: the installer will be signed for in-app updates.");
} else {
  console.warn("No updater signing key: building without the update signature.");
  args.push("--config", join("src-tauri", "tauri.nosign.conf.json"));
}

const r = spawnSync("npx", args, { stdio: "inherit", env, shell: process.platform === "win32" });
process.exit(r.status ?? 1);
