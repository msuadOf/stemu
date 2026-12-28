import assert from "node:assert/strict";
import { test, vi } from "vitest";
import { commandHostFixture } from "../app/command-host-test-fixture.ts";
import { checkpointMirror } from "./checkpoint-mirror.ts";
import { DayEndPersistence } from "./day-end-persistence.ts";
import { currentSaveFixture, withSettledDay } from "./current-save-fixture.ts";

test("日终文件同一序号不重复写，旧会话失败不会覆盖新会话提示", async () => {
  const slot = withSettledDay(currentSaveFixture(), "2030-01-01", "2030-01-02");
  (slot.snapshot as Record<string, unknown>).seq = 1;
  const save = vi.fn(async (): Promise<unknown> => slot);
  const host = commandHostFixture({ save });
  const persistence = new DayEndPersistence();
  const target = { write: vi.fn(async () => {}) };
  const notice = vi.fn();
  const mirror = checkpointMirror(host, persistence, () => target, () => host, notice);
  const ref = { seq: 1, settledDate: "2030-01-01" };
  mirror.install("1");
  save.mockRejectedValueOnce(new Error("过期请求"));
  mirror.mirror("1", ref);
  mirror.install("2");
  mirror.mirror("2", ref);
  mirror.mirror("2", ref);
  await persistence.idle();
  mirror.mirror("2", ref);
  assert.equal(save.mock.calls.length, 2);
  assert.equal(target.write.mock.calls.length, 1);
  assert.deepEqual(notice.mock.calls, [["已更新日终存档的授权文件副本"]]);
});
