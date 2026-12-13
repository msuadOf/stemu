// 所有平台共用这一入口；仅无显示器的 Linux 桌面验收需要虚拟显示器。
import { spawnSync } from "node:child_process";
import { availableParallelism } from "node:os";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
const web = resolve(root, "apps/web");
const dist = resolve(web, ".tmp/smoke/dist");
const [target, ...args] = process.argv.slice(2);
const projects = {
  days: ["wasm-days", "remote-days"],
  wasm: ["startup", "wasm"],
  remote: ["remote"],
  browser: ["startup", "wasm", "remote"],
  desktop: ["desktop"],
  all: ["startup", "wasm", "remote", "desktop"],
};
if (!Object.hasOwn(projects, target)) throw new Error("请选择 days、wasm、remote、browser、desktop 或 all");
const selected = projects[target];
const desktop = selected.includes("desktop");
const env = { ...process.env, SMOKE_TARGET: target, CARGO_TARGET_DIR: resolve(root, "target") };
if (env.SMOKE_SERVER_BIN) env.SMOKE_SERVER_BIN = resolve(env.SMOKE_SERVER_BIN);

function run(command, argv, cwd = root, overrides = {}) {
  const result = spawnSync(command, argv, { cwd, env: { ...env, ...overrides }, stdio: "inherit" });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(`${command} 退出，状态 ${result.status}，信号 ${result.signal}`);
}

run(process.execPath, ["node_modules/vite/bin/vite.js", "build", "--mode", "production", "--outDir", dist], web);
const jobs = Math.min(12, availableParallelism());
const cargo = ["build", "--locked", "--profile", "smoke", "--jobs", String(jobs)];
if (selected.some(name => name === "remote" || name === "remote-days") && !env.SMOKE_SERVER_BIN) {
  console.log(`Server 编译并发数 ${jobs}`);
  run("cargo", [...cargo, "-p", "server", "--bin", "server"]);
}
if (desktop) {
  console.log(`Tauri 编译并发数 ${jobs}`);
  run("cargo", [...cargo, "--manifest-path", "apps/desktop/ui-smoke/Cargo.toml"], root, {
    TAURI_CONFIG: JSON.stringify({ build: { frontendDist: dist } }),
  });
}

const command = [process.execPath, "node_modules/@playwright/test/cli.js", "test", "--config", "playwright.smoke.config.ts",
  ...selected.map(name => "--project=" + name), ...args];
if (desktop && process.platform === "linux" && !env.DISPLAY && !env.WAYLAND_DISPLAY) {
  env.WEBKIT_DISABLE_DMABUF_RENDERER = "1";
  command.unshift("xvfb-run", "-a", "/usr/bin/dbus-run-session", "--dbus-daemon=/usr/bin/dbus-daemon", "--");
}
run(command[0], command.slice(1), web);
