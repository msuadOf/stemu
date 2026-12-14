/**
 * 渲染帧计量：记录 Canvas 实际完成绘制的时间戳，按最近 1 秒窗口计算帧率。
 * 只统计真实绘制，不统计空闲的 requestAnimationFrame 回调，避免把“回调次数”冒充“绘制帧数”。
 */
export class RenderFrameMeter {
  private readonly windowMs: number;
  private readonly stamps: number[] = [];
  private total = 0;
  private readonly listeners = new Set<() => void>();

  constructor(windowMs = 1000) {
    if (!Number.isFinite(windowMs) || windowMs <= 0) throw new Error("帧率统计窗口必须为正的有限毫秒数");
    this.windowMs = windowMs;
  }

  /**
   * 记录一次绘制。now 应为 requestAnimationFrame 回调的帧时间戳：同一动画帧内多个图层
   * （主图与副图）共享同一时间戳，只计一帧，避免把图层数乘进帧率。
   */
  record(now: number): void {
    if (!Number.isFinite(now)) throw new Error("绘制时间戳必须为有限数");
    const last = this.stamps.at(-1);
    if (last !== undefined && now < last) throw new Error(`绘制时间戳倒退：${now} < ${last}`);
    if (last === now) return;
    this.stamps.push(now);
    this.total += 1;
    this.trim(now);
  }

  /** 最近窗口内的绘制帧率（帧/秒）；窗口内少于 2 帧时返回 0。 */
  fps(now: number): number {
    this.trim(now);
    if (this.stamps.length < 2) return 0;
    const first = this.stamps[0]!;
    const span = Math.max(now - first, this.stamps.at(-1)! - first);
    return span <= 0 ? 0 : (this.stamps.length - 1) * 1000 / span;
  }

  /** 自创建以来的累计绘制帧数，供诊断与性能脚本读取。 */
  frames(): number { return this.total; }

  subscribe(listener: () => void): () => void {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  }

  notify(): void { this.listeners.forEach(listener => listener()); }

  private trim(now: number) {
    while (this.stamps.length > 0 && now - this.stamps[0]! > this.windowMs) this.stamps.shift();
  }
}

/** 全应用共享的行情图绘制计量；状态栏读取它显示渲染帧率。 */
export const chartRenderMeter = new RenderFrameMeter();
