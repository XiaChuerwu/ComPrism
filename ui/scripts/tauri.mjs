import { spawnSync } from "node:child_process";
import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath } from "node:url";

const require = createRequire(import.meta.url);
const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const desktopDir = path.resolve(scriptDir, "..", "..", "crates", "desktop");
const tauriCliBin = require.resolve("@tauri-apps/cli/tauri.js");

const result = spawnSync(
  process.execPath,
  [tauriCliBin, ...process.argv.slice(2)],
  {
    cwd: desktopDir,
    stdio: "inherit",
    env: process.env,
  },
);

if (result.error) {
  console.error(result.error);
  process.exit(1);
}

process.exit(result.status ?? 1);
