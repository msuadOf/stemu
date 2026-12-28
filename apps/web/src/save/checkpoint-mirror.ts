import type { EngineHost } from "../host/engine-host.ts";
import type { DayEndFileTarget } from "./save-file.ts";
import type { DayEndPersistence } from "./day-end-persistence.ts";
import { validateDayEndCandidate, type DayEndSaveReference } from "./day-end-candidate.ts";

/** 每个协议连接持有独立的文件写入进度。宿主快速槽仍由各自的归档流程管理。 */
export function checkpointMirror(
  host: EngineHost,
  persistence: DayEndPersistence,
  file: () => DayEndFileTarget | null,
  currentHost: () => EngineHost | null,
  notice: (text: string) => void,
) {
  let generation: string | null = null;
  let lastWritten = -1;
  let pending = new Set<number>();

  function install(next: string) {
    if (generation === next) return;
    generation = next;
    lastWritten = -1;
    pending = new Set();
    persistence.install(next);
  }

  function mirror(expected: string, reference: DayEndSaveReference) {
    const target = file();
    const batch = pending;
    if (
      !target ||
      expected !== generation ||
      reference.seq <= lastWritten ||
      Array.from(batch).some((seq) => seq >= reference.seq)
    )
      return;
    const current = () => host === currentHost() && batch === pending && target === file();
    batch.add(reference.seq);
    const candidate = host.save(reference).then((slot) => validateDayEndCandidate(slot, reference));
    void persistence
      .completed(expected, candidate, (slot, isCurrent) => target.write(slot, () => isCurrent() && current()))
      .then(
        (saved) => {
          if (!saved || !current()) return;
          lastWritten = Math.max(lastWritten, reference.seq);
          notice("已更新日终存档的授权文件副本");
        },
        (error: unknown) => {
          if (current())
            notice(`日终存档的授权文件副本更新失败：${error instanceof Error ? error.message : String(error)}`);
        },
      )
      .finally(() => {
        batch.delete(reference.seq);
      });
  }

  return { install, mirror, matches: (expected: string) => expected === generation };
}
