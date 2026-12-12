import { defineConfig } from "vitest/config";

export default defineConfig({
  test: {
    include: ["{src,config}/**/*.test.{ts,tsx,mjs}"],
    server: { deps: { external: [/\/import-worker\.test-support\.ts$/] } },
    testTimeout: 10_000,
    hookTimeout: 10_000,
    maxWorkers: 4,
  },
});
