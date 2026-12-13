import { scheduleDeadline } from "../../../../packages/libos/browser/browser-transport.ts";
import { monotonicNow } from "../../../../packages/libos/browser/host-time.ts";
export type InitializationPhase = "package" | "engine" | "restore";
const phases: readonly InitializationPhase[] = ["package", "engine", "restore"];
const labels: Record<InitializationPhase, string> = { package: "正在校验行情引擎", engine: "正在初始化行情引擎", restore: "正在建立市场会话" };
type Timers = { now(): number; schedule: typeof scheduleDeadline };
const timers: Timers = { now: monotonicNow, schedule: scheduleDeadline };
const INITIALIZATION_TIMEOUT_MS = 120_000;
/** 宿主统一负责初始化超时，阶段仅报告进度。 */
export class InitializationDeadline {
  private phase: InitializationPhase | undefined;
  private disposed = false;
  private readonly cancelTotal: () => void;
  private readonly totalAt: number;
  private readonly fail: (phase: string) => void;
  private readonly progress: (label: string) => void;
  private readonly clock: Timers;
  constructor(fail: (phase: string) => void, progress: (label: string) => void, clock: Timers = timers) {
    this.fail = fail; this.progress = progress; this.clock = clock;
    this.totalAt = clock.now() + INITIALIZATION_TIMEOUT_MS;
    this.cancelTotal = clock.schedule(INITIALIZATION_TIMEOUT_MS, () => this.expire());
  }
  advance(phase: InitializationPhase): void {
    if (this.disposed) throw new Error("初始化 deadline 已关闭");
    if (this.clock.now() >= this.totalAt) throw new Error(`初始化在${this.expire()}超时`);
    const index = phases.indexOf(phase);
    if (index < 0 || index !== (this.phase === undefined ? 0 : phases.indexOf(this.phase) + 1)) throw new Error("初始化阶段顺序无效");
    this.phase = phase;
    this.progress(labels[phase]);
  }
  private expire(): string {
    const phase = this.phase === undefined ? "启动" : labels[this.phase];
    if (!this.disposed) {
      this.dispose();
      this.fail(phase);
    }
    return phase;
  }
  complete(): boolean {
    if (this.disposed) return false;
    if (this.clock.now() >= this.totalAt) {
      this.expire();
      return false;
    }
    this.dispose();
    return true;
  }
  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.cancelTotal();
  }
}
