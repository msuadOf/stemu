import assert from "node:assert/strict";
import { test } from "vitest";
import { map } from "./primitives.ts";

test("map 不为每个映射分配 tuple 数组或二次调用 Object.fromEntries", { timeout: 10000 }, () => {
  const original = Object.fromEntries;
  let calls = 0;
  Reflect.set(Object, "fromEntries", (entries: Iterable<readonly [PropertyKey, unknown]>) => {
    calls += 1;
    return original(entries);
  });
  try {
    assert.deepEqual(map({ a: "1", b: "2" }, "root", () => {}, Number), { a: 1, b: 2 });
    assert.equal(calls, 0, "map 应直接写入结果对象，不再经过 Object.fromEntries");
  } finally {
    Reflect.set(Object, "fromEntries", original);
  }
});

test("map 保持普通对象原型、属性描述符、特殊键与 getter 读取顺序", { timeout: 10000 }, () => {
  const reads: string[] = [];
  const input = Object.defineProperties({}, {
    first: { enumerable: true, get() { reads.push("first"); return "1"; } },
    ["__proto__"]: { enumerable: true, get() { reads.push("__proto__"); return "2"; } },
    constructor: { enumerable: true, get() { reads.push("constructor"); return "3"; } },
  });
  const result = map(input, "root", (key) => { reads.push(`key:${key}`); }, (value, path) => {
    reads.push(`value:${path}`);
    return Number(value);
  });
  assert.equal(Object.getPrototypeOf(result), Object.prototype);
  assert.deepEqual(Object.keys(result), ["first", "__proto__", "constructor"]);
  assert.deepEqual(reads, [
    "first", "__proto__", "constructor",
    "key:first", "value:root.first",
    "key:__proto__", "value:root.__proto__",
    "key:constructor", "value:root.constructor",
  ]);
  assert.equal(Object.getOwnPropertyDescriptor(result, "__proto__")?.value, 2);
  assert.equal(Object.getOwnPropertyDescriptor(result, "__proto__")?.enumerable, true);
  assert.equal(Object.getOwnPropertyDescriptor(result, "__proto__")?.writable, true);
  assert.equal(Object.getOwnPropertyDescriptor(result, "__proto__")?.configurable, true);
  assert.equal(result.constructor, 3);
});
