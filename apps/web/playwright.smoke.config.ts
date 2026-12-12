import { defineConfig } from "@playwright/test";
import config from "./playwright.config.ts";

const port = process.env.PLAYWRIGHT_PORT ?? "4183";
const baseURL = `http://127.0.0.1:${port}`;
const outDir = ".tmp/smoke/dist";

// 使用正式入口和默认模拟规模，避免 e2e 模式自动跳过启动选择。
export default defineConfig({
  ...config,
  testDir: "./e2e-smoke",
  projects: [
    { name: "startup", testMatch: "startup.spec.ts" },
    { name: "wasm", testMatch: "player.spec.ts" },
    { name: "remote", testMatch: "player.spec.ts" },
    { name: "desktop", testMatch: "desktop.spec.ts" },
  ],
  timeout: 10_000,
  retries: 0,
  outputDir: ".tmp/smoke/results",
  reporter: [["list"], ["html", { outputFolder: ".tmp/smoke/report", open: "never" }]],
  use: { ...config.use, baseURL, screenshot: "only-on-failure" },
  webServer: process.env.SMOKE_TARGET === "desktop" ? undefined : {
    command: `node node_modules/vite/bin/vite.js preview --outDir ${outDir} --host 127.0.0.1 --port ${port} --strictPort`,
    url: baseURL,
    reuseExistingServer: false,
    timeout: 180_000,
  },
});
