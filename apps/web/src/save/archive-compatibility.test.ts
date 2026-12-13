import { expect, test } from "vitest";
import { commandDayEndArchiveFixture } from "../app/command-host-test-fixture.ts";
import { validateDayEndArchive } from "./day-end-candidate.ts";

test("三端共用的日终档兼容性检查拒绝旧格式和非法 seed", () => {
  const slot = commandDayEndArchiveFixture();
  expect(() => validateDayEndArchive(Object.assign({}, slot, { schema_version: 2 }))).toThrow(/schema_version/);
  expect(() => validateDayEndArchive({ ...slot, seed: "坏seed" })).toThrow(/seed/);
  expect(() => validateDayEndArchive({ ...slot, civil_clock: { ...slot.civil_clock, settled_through: null } })).toThrow(/没有已完成的日终结算/);
});

test("已解码的日终档兼容性检查在 100 ms 内完成且不读取历史正文", () => {
  const slot = commandDayEndArchiveFixture();
  Object.defineProperty(slot, "retained_market_days", { enumerable: true, get() { throw new Error("不得重新读取历史"); } });
  const start = performance.now();
  const result = validateDayEndArchive(slot);
  const elapsed = performance.now() - start;
  expect(result).toBe(slot);
  expect(elapsed).toBeLessThan(100);
});
