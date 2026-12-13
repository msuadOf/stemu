import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "vitest";

test("公共生命周期与存档命令不依赖平台实现", () => {
  for (const file of ["useSessionHostLifecycle.ts", "useSaveCommands.ts"]) {
    const source = readFileSync(new URL(file, import.meta.url), "utf8");
    assert.doesNotMatch(source, /WasmDocumentMemory|WasmMemoryAdmission|WasmMemoryStorageError|VITE_ENGINE_HOST|VITE_REMOTE_BASE_URL|["'](?:wasm|tauri)["']/, file);
  }
});
