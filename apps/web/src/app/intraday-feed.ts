import type { PricePoint } from "../components/PriceChart.tsx";
import type { AuctionPoint } from "../mobile/market-model.ts";

/** 当前选中证券的日内分时序列快照；数组不可变，序列有变化时整体替换。 */
export interface IntradayFrame {
  readonly code: string;
  readonly minutePoints: readonly PricePoint[];
  readonly auctionPoints: readonly AuctionPoint[];
  /** 每次序列内容变化递增；同一引用重复发布不递增。 */
  readonly revision: number;
}

/** 结构键：证券、分钟数、最新分钟时刻、竞价点数。键变化表示需要 React 重新布局（换股、换分钟、新竞价点）。 */
export function intradayStructureKey(frame: Pick<IntradayFrame, "code" | "minutePoints" | "auctionPoints">): string {
  return `${frame.code}|${frame.minutePoints.length}|${frame.minutePoints.at(-1)?.time ?? -1}|${frame.auctionPoints.length}`;
}

/**
 * 分时行情帧通道：协议批次到达时同步写入最新序列，Canvas 订阅后在下一动画帧绘制，
 * 不经过 React 状态。只有结构键变化时才需要通知 React（publish 返回 true）。
 * 同一分钟内最新价、成交量的高频变化只走本通道。
 */
export class IntradayFeed {
  private frame: IntradayFrame = { code: "", minutePoints: [], auctionPoints: [], revision: 0 };
  private readonly listeners = new Set<() => void>();

  current(): IntradayFrame { return this.frame; }

  /** 发布序列；返回结构键是否变化。 */
  publish(code: string, minutePoints: readonly PricePoint[], auctionPoints: readonly AuctionPoint[]): boolean {
    if (code.length === 0) throw new Error("分时行情帧必须指定证券代码");
    const previous = this.frame;
    if (previous.code === code && previous.minutePoints === minutePoints && previous.auctionPoints === auctionPoints) return false;
    const structural = intradayStructureKey(previous) !== intradayStructureKey({ code, minutePoints, auctionPoints });
    this.frame = { code, minutePoints, auctionPoints, revision: previous.revision + 1 };
    this.listeners.forEach(listener => listener());
    return structural;
  }

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };
}
