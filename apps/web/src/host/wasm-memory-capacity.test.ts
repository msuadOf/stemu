import assert from "node:assert/strict";
import { test } from "vitest";
import {
  WASM_PRODUCT_MEMORY_CAPACITY,
  WASM_PRODUCT_MEMORY_CAPACITY_BYTES,
  WASM_PRODUCT_MEMORY_CAPACITY_PAGES,
  WASM_PRODUCT_MEMORY_INITIAL_BYTES,
  WASM_PRODUCT_MEMORY_INITIAL_PAGES,
} from "./wasm-memory-capacity.ts";

test("产品共享 memory 容量使用发布包导入声明的完整容量", () => {
  assert.equal(WASM_PRODUCT_MEMORY_CAPACITY_BYTES, 2 * 1024 * 1024 * 1024);
  assert.equal(WASM_PRODUCT_MEMORY_CAPACITY_PAGES, 32768);
  assert.equal(WASM_PRODUCT_MEMORY_INITIAL_BYTES, 64 * 1024 * 1024);
  assert.equal(WASM_PRODUCT_MEMORY_INITIAL_PAGES, 1024);
  assert.deepEqual(WASM_PRODUCT_MEMORY_CAPACITY, {
    kind: "enforced-capacity",
    initialPages: 1024,
    maximumPages: 32768,
    liveUpperBoundBytes: 2 * 1024 * 1024 * 1024,
  });
  assert.equal(Object.isFrozen(WASM_PRODUCT_MEMORY_CAPACITY), true);
  assert.equal(WASM_PRODUCT_MEMORY_CAPACITY.liveUpperBoundBytes, WASM_PRODUCT_MEMORY_CAPACITY_BYTES);
});
