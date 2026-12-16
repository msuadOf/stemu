import type { IntradayScene, IntradaySecondaryScene, ScenePoint } from "./intraday-scene.ts";

/** 主图动态层需要的场景字段（桌面与移动分时共用）。 */
export type PriceLayerScene = Pick<IntradayScene, "auctionLine" | "auctionUpdates" | "sessionJoin" | "priceLine" | "averageLine"> & {
  readonly iopvLine?: readonly ScenePoint[];
};

/** 宽基 ETF 参考净值（IOPV）分时叠加线颜色（紫色）。 */
export const IOPV_LINE_COLOR = "#8b5cf6";

/** 绘制所需的最小 2D 上下文能力；单测可用记录器替身实现。 */
export interface Canvas2D {
  lineWidth: number;
  strokeStyle: string | CanvasGradient | CanvasPattern;
  fillStyle: string | CanvasGradient | CanvasPattern;
  lineJoin: CanvasLineJoin;
  lineCap: CanvasLineCap;
  setTransform(a: number, b: number, c: number, d: number, e: number, f: number): void;
  clearRect(x: number, y: number, width: number, height: number): void;
  fillRect(x: number, y: number, width: number, height: number): void;
  strokeRect(x: number, y: number, width: number, height: number): void;
  beginPath(): void;
  moveTo(x: number, y: number): void;
  lineTo(x: number, y: number): void;
  arc(x: number, y: number, radius: number, start: number, end: number): void;
  stroke(): void;
  fill(): void;
}

export interface CanvasSize {
  /** CSS 像素宽高。 */
  readonly width: number;
  readonly height: number;
  readonly dpr: number;
}

/** 由 CSS 变量解析出的颜色；Canvas 不能直接使用 var()。 */
export interface ChartPalette {
  readonly line: string;
  readonly rise: string;
  readonly fall: string;
  readonly average: string;
}

export const PRICE_LINE_WIDTH = 1.5;
export const VOLUME_BAR_WIDTH = 1.5;
export const AUCTION_POINT_RADIUS = 1.5;

export function assertCanvasSize(size: CanvasSize): void {
  if (!(size.width >= 0) || !(size.height >= 0) || !Number.isFinite(size.width) || !Number.isFinite(size.height)) {
    throw new Error(`分时画布尺寸必须为非负有限数，收到 ${size.width}×${size.height}`);
  }
  if (!Number.isFinite(size.dpr) || size.dpr <= 0) throw new Error(`设备像素比必须为正的有限数，收到 ${size.dpr}`);
}

/** 重置变换并清空画布；之后所有坐标都以 CSS 像素表示。 */
export function beginFrame(ctx: Canvas2D, size: CanvasSize): void {
  assertCanvasSize(size);
  ctx.setTransform(size.dpr, 0, 0, size.dpr, 0, 0);
  ctx.clearRect(0, 0, size.width, size.height);
}

function polyline(ctx: Canvas2D, points: readonly ScenePoint[], size: CanvasSize, color: string, width: number) {
  if (points.length === 0) return;
  ctx.beginPath();
  ctx.strokeStyle = color;
  ctx.lineWidth = width;
  ctx.lineJoin = "round";
  ctx.lineCap = "round";
  points.forEach((point, index) => {
    const x = point.x / 100 * size.width, y = point.y / 100 * size.height;
    if (index === 0) ctx.moveTo(x, y); else ctx.lineTo(x, y);
  });
  // 单点折线在 SVG 中不可见；Canvas 中同样不补画线段，只由竞价更新点等显式标记表示。
  if (points.length > 1) ctx.stroke();
}

/** 主图动态层：竞价线、竞价更新点、09:30 连接线、分钟价格线与均价线。 */
/** 折线线宽（CSS 像素）；移动端沿用原 SVG 的 1.15。 */
export interface PriceLayerWidths { readonly price: number; readonly average: number }
const DESKTOP_WIDTHS: PriceLayerWidths = { price: PRICE_LINE_WIDTH, average: 1 };

export function drawPriceLayer(ctx: Canvas2D, scene: PriceLayerScene, size: CanvasSize, palette: ChartPalette, widths: PriceLayerWidths = DESKTOP_WIDTHS): void {
  beginFrame(ctx, size);
  polyline(ctx, scene.auctionLine, size, palette.line, widths.price);
  if (scene.auctionUpdates.length > 0) {
    ctx.fillStyle = palette.line;
    for (const point of scene.auctionUpdates) {
      ctx.beginPath();
      ctx.arc(point.x / 100 * size.width, point.y / 100 * size.height, AUCTION_POINT_RADIUS, 0, Math.PI * 2);
      ctx.fill();
    }
  }
  polyline(ctx, scene.sessionJoin, size, palette.line, widths.price);
  polyline(ctx, scene.priceLine, size, palette.line, widths.price);
  if (scene.iopvLine !== undefined && scene.iopvLine.length > 0) {
    polyline(ctx, scene.iopvLine, size, IOPV_LINE_COLOR, widths.price);
  }
  polyline(ctx, scene.averageLine, size, palette.average, widths.average);
}

function bar(ctx: Canvas2D, x: number, y0: number, y1: number, size: CanvasSize, color: string) {
  const top = Math.min(y0, y1) / 100 * size.height, bottom = Math.max(y0, y1) / 100 * size.height;
  ctx.fillStyle = color;
  ctx.fillRect(x / 100 * size.width - VOLUME_BAR_WIDTH / 2, top, VOLUME_BAR_WIDTH, Math.max(bottom - top, 0));
}

/** 副图动态层：量柱（红买绿卖）或 MACD / KDJ 指标线与柱。 */
export function drawSecondaryLayer(ctx: Canvas2D, secondary: IntradaySecondaryScene, size: CanvasSize, palette: ChartPalette): void {
  beginFrame(ctx, size);
  if (secondary.kind === "volume") {
    for (const mark of secondary.marks) {
      if (mark.height <= 0) continue;
      bar(ctx, mark.x, 100, 100 - mark.height, size, mark.buy ? palette.rise : palette.fall);
    }
    return;
  }
  if (secondary.kind === "indicator") {
    for (const item of secondary.histogram) bar(ctx, item.x, item.y0, item.y1, size, item.positive ? palette.rise : palette.fall);
    for (const line of secondary.lines) polyline(ctx, line.points, size, line.color, PRICE_LINE_WIDTH);
  }
}

/** 从元素的计算样式解析调色板；缺失变量显式失败，不静默使用默认色。 */
export function readChartPalette(style: Pick<CSSStyleDeclaration, "getPropertyValue">): ChartPalette {
  const read = (name: string) => {
    const value = style.getPropertyValue(name).trim();
    if (value.length === 0) throw new Error(`分时画布缺少 CSS 变量 ${name}`);
    return value;
  };
  return { line: read("--chart-line"), rise: read("--up"), fall: read("--down"), average: read("--chart-average") };
}

/** 移动分时量柱：一律按 DESIGN.md 上涨红色空心、下跌绿色实心；横向位置与高度为 0–100 百分比。 */
export interface MobileVolumeBar { readonly x: number; readonly height: number; readonly buy: boolean }
export const MOBILE_VOLUME_BAR_WIDTH = 0.5;

export function drawMobileVolumeLayer(ctx: Canvas2D, bars: readonly MobileVolumeBar[], size: CanvasSize, palette: ChartPalette): void {
  beginFrame(ctx, size);
  ctx.lineWidth = 1;
  for (const bar of bars) {
    if (bar.height <= 0) continue;
    const x = bar.x / 100 * size.width - MOBILE_VOLUME_BAR_WIDTH / 2, top = (100 - bar.height) / 100 * size.height, height = bar.height / 100 * size.height;
    if (bar.buy) { ctx.strokeStyle = palette.rise; ctx.strokeRect(x, top, MOBILE_VOLUME_BAR_WIDTH, height); }
    else { ctx.fillStyle = palette.fall; ctx.fillRect(x, top, MOBILE_VOLUME_BAR_WIDTH, height); }
  }
}
