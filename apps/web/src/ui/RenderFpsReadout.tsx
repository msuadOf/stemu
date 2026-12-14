import { useEffect, useState } from "react";
import { chartRenderMeter, type RenderFrameMeter } from "../components/render-frame-meter.ts";

/**
 * 状态栏的行情图绘制帧率读数：每 500ms 采样一次真实 Canvas 绘制帧数。
 * 行情图未在绘制（暂停、切到无图页面）时显示“—”，不把空闲回调冒充帧率。
 */
export function RenderFpsReadout({ meter = chartRenderMeter, intervalMs = 500 }: { meter?: RenderFrameMeter; intervalMs?: number }) {
  const [fps, setFps] = useState(0);
  useEffect(() => {
    const timer = window.setInterval(() => setFps(meter.fps(performance.now())), intervalMs);
    return () => window.clearInterval(timer);
  }, [meter, intervalMs]);
  const rounded = Math.round(fps);
  const level = rounded === 0 ? "idle" : rounded >= 55 ? "smooth" : rounded >= 30 ? "fair" : "slow";
  return <output className="render-fps" data-level={level} title="行情图最近 1 秒实际完成的 Canvas 绘制次数；行情无变化或暂停时不绘制">
    绘制 {rounded === 0 ? "—" : `${rounded} fps`}
  </output>;
}
