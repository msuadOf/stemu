import assert from "node:assert/strict";
import { test } from "vitest";
import { host_clock_now, hostClockDegradation } from "./engine-clock-env.ts";

// host 时钟门面 bootstrap（R4a 阶段 1，设计 §7.3.2/§8.3）：
// 唯一合法时间 import env.host_clock_now 的 JS 侧实现合同。

test("时钟 bootstrap 返回绝对毫秒且随调用单调非递减", () => {
  const first = host_clock_now();
  let previous = first;
  for (let index = 0; index < 32; index += 1) {
    const current = host_clock_now();
    assert.ok(current >= previous, `时钟回退：${current} < ${previous}`);
    previous = current;
  }
  // 有 timeOrigin 的环境（Node ≥ 24 基线）返回绝对时间线值（epoch ms 量级）。
  assert.ok(first > 1e12, `绝对时间线值应为 epoch 级毫秒，实际 ${first}`);
});

test("时钟绑定成功加载时导出的降级状态为 none", () => {
  assert.equal(hostClockDegradation, "none");
});
