import { useCallback, useEffect, useRef, useState } from "react";
import { readChartPalette, type Canvas2D, type CanvasSize, type ChartPalette } from "./intraday-canvas-renderer.ts";
import { chartRenderMeter, type RenderFrameMeter } from "./render-frame-meter.ts";

/** frameTime 为本动画帧时间戳；同一帧的多个图层相同，可用于共享本帧计算结果。 */
export type CanvasPaint = (ctx: Canvas2D, size: CanvasSize, palette: ChartPalette, frameTime: number) => void;

interface Props {
  readonly className: string;
  /** 每次场景变化时传入新的绘制函数；同一动画帧内的多次变化只绘制最后一次。 */
  readonly paint: CanvasPaint;
  readonly meter?: RenderFrameMeter;
  /** 外部数据源：通知时在下一动画帧重绘（不经过 React 渲染）。 */
  readonly subscribe?: (listener: () => void) => () => void;
  readonly title?: string;
  readonly onPointerMove?: (percentX: number) => void;
  readonly onPointerLeave?: () => void;
}

/**
 * 高频图层：用 requestAnimationFrame 合并重绘，按 devicePixelRatio 维护清晰的后备缓冲区。
 * 画布本身对辅助技术隐藏；可访问描述由同位置的 SVG / DOM 刻度层提供。
 * 绘制异常在下一次 render 中重新抛出，交给最近的错误边界展示，不静默吞掉。
 */
export function CanvasLayer({ className, paint, meter = chartRenderMeter, subscribe, title, onPointerMove, onPointerLeave }: Props) {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const paintRef = useRef(paint);
  paintRef.current = paint;
  const frameRef = useRef<number | null>(null);
  const sizeRef = useRef<CanvasSize | null>(null);
  const paletteRef = useRef<ChartPalette | null>(null);
  const [failure, setFailure] = useState<Error | null>(null);
  if (failure !== null) throw failure;

  const draw = useCallback((frameTime: number) => {
    frameRef.current = null;
    const canvas = canvasRef.current, size = sizeRef.current;
    if (canvas === null || size === null || size.width === 0 || size.height === 0) return;
    try {
      const ctx = canvas.getContext("2d");
      if (ctx === null) throw new Error("当前浏览器无法创建分时图 Canvas 2D 上下文");
      paletteRef.current ??= readChartPalette(getComputedStyle(canvas));
      paintRef.current(ctx, size, paletteRef.current, frameTime);
      meter.record(frameTime);
      canvas.dataset.renderFrames = String(meter.frames());
    } catch (error) {
      setFailure(error instanceof Error ? error : new Error(String(error)));
    }
  }, [meter]);

  const schedule = useCallback(() => {
    if (frameRef.current === null) frameRef.current = requestAnimationFrame(draw);
  }, [draw]);

  useEffect(() => { schedule(); }, [paint, schedule]);
  useEffect(() => subscribe === undefined ? undefined : subscribe(schedule), [subscribe, schedule]);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (canvas === null) throw new Error("分时图画布尚未挂载");
    const resize = () => {
      const rect = canvas.getBoundingClientRect();
      const dpr = window.devicePixelRatio || 1;
      const width = Math.max(0, rect.width), height = Math.max(0, rect.height);
      const backingWidth = Math.round(width * dpr), backingHeight = Math.round(height * dpr);
      if (canvas.width !== backingWidth) canvas.width = backingWidth;
      if (canvas.height !== backingHeight) canvas.height = backingHeight;
      sizeRef.current = { width, height, dpr };
      schedule();
    };
    resize();
    const observer = new ResizeObserver(resize);
    observer.observe(canvas);
    // 主题切换改变 CSS 变量：作废调色板缓存并重绘。
    const themeRoot = canvas.closest("[data-theme]") ?? document.documentElement;
    const themeObserver = new MutationObserver(() => { paletteRef.current = null; schedule(); });
    themeObserver.observe(themeRoot, { attributes: true, attributeFilter: ["data-theme"] });
    return () => {
      observer.disconnect();
      themeObserver.disconnect();
      if (frameRef.current !== null) cancelAnimationFrame(frameRef.current);
      frameRef.current = null;
    };
  }, [schedule]);

  return <canvas
    ref={canvasRef}
    className={className}
    aria-hidden="true"
    title={title}
    onPointerMove={onPointerMove === undefined ? undefined : (event) => {
      const rect = event.currentTarget.getBoundingClientRect();
      if (rect.width > 0) onPointerMove((event.clientX - rect.left) / rect.width * 100);
    }}
    onPointerLeave={onPointerLeave}
  />;
}
