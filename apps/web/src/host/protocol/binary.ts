/**
 * 高频 60Hz 行情与五档盘口紧凑二进制线协议解码器（ADR-0048，SMG1 v1）。
 *
 * 与 Rust 端 `packages/engine/src/session/protocol/binary.rs` 逐字节对齐：
 * - 零外部依赖、全 Little-Endian `DataView` 解码；
 * - `Money` 经 `getBigInt64` 直接还原为 ADR-0031 规范十进制分字符串，绝不经 `f64` 截断；
 * - 任何魔数错误、版本不匹配、截断、尾随字节、重复键或未知 tag 均显式抛出 `ProtocolError`。
 */

import type { AuctionPoint } from "../../types/generated/AuctionPoint.ts";
import type { ContinuousPoint } from "../../types/generated/ContinuousPoint.ts";
import type { DailyCandle } from "../../types/generated/DailyCandle.ts";
import type { EntityTag } from "../../types/generated/EntityTag.ts";
import type { EventStableKey } from "../../types/generated/EventStableKey.ts";
import type { MarketSnap } from "../../types/generated/MarketSnap.ts";
import type { TradingPhase } from "../../types/generated/TradingPhase.ts";
import type { WireTickTimeseriesPayload } from "./stock-identity.ts";
import { ProtocolError } from "./types.ts";

export const BINARY_MAGIC = [0x53, 0x4d, 0x47, 0x31] as const; // "SMG1"
export const BINARY_VERSION = 1;
export const BINARY_KIND_TICK_TIMESERIES = 1;
export const BINARY_KIND_MARKET_SNAP = 2;
export const BINARY_KIND_TICK_BATCH_ENVELOPE = 3;

const UTF8_DECODER = new TextDecoder("utf-8", { fatal: true });

const MAX_SAFE_BIGINT = BigInt(Number.MAX_SAFE_INTEGER);
const TRADING_PHASES: readonly TradingPhase[] = [
  "CallAuction",
  "PreOpen",
  "Continuous",
  "ClosingAuction",
];
const EVENT_SOURCES = [
  "Sealed",
  "QuoteExpiry",
  "PriceTick",
  "DayEnd",
  "Session",
] as const;

function malformed(path: string, message: string): never {
  throw new ProtocolError("PROTOCOL_MALFORMED", path, message);
}

class BinaryReader {
  private readonly view: DataView;
  private readonly length: number;
  private pos = 0;

  constructor(bytes: Uint8Array, expectedKind: number, path: string) {
    this.view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    this.length = bytes.byteLength;
    this.require(6, path);
    if (
      this.view.getUint8(0) !== BINARY_MAGIC[0]
      || this.view.getUint8(1) !== BINARY_MAGIC[1]
      || this.view.getUint8(2) !== BINARY_MAGIC[2]
      || this.view.getUint8(3) !== BINARY_MAGIC[3]
    ) {
      malformed(path, "二进制帧魔数无效，期望 SMG1");
    }
    const version = this.view.getUint8(4);
    if (version !== BINARY_VERSION) {
      malformed(path, `不支持的二进制线协议版本：${version}`);
    }
    const kind = this.view.getUint8(5);
    if (kind !== expectedKind) {
      malformed(path, `二进制载荷类型不匹配：期望 ${expectedKind}，实际 ${kind}`);
    }
    this.pos = 6;
  }

  finish(path: string): void {
    const remaining = this.length - this.pos;
    if (remaining !== 0) {
      malformed(path, `二进制载荷末尾存在 ${remaining} 字节未消费的尾随数据`);
    }
  }

  private require(needed: number, path: string): void {
    const remaining = this.length - this.pos;
    if (remaining < needed) {
      malformed(path, `二进制载荷被截断，需要 ${needed} 字节但仅剩 ${remaining} 字节`);
    }
  }

  readSlice(bytes: Uint8Array, len: number, path: string): Uint8Array {
    this.require(len, path);
    const slice = bytes.subarray(this.pos, this.pos + len);
    this.pos += len;
    return slice;
  }

  readU8(path: string): number {
    this.require(1, path);
    const value = this.view.getUint8(this.pos);
    this.pos += 1;
    return value;
  }

  readU32(path: string): number {
    this.require(4, path);
    const value = this.view.getUint32(this.pos, true);
    this.pos += 4;
    return value;
  }

  readSafeU64(path: string): number {
    this.require(8, path);
    const raw = this.view.getBigUint64(this.pos, true);
    this.pos += 8;
    if (raw > MAX_SAFE_BIGINT) {
      malformed(path, `${path} 超出 JS 安全整数上限`);
    }
    return Number(raw);
  }

  readSafeI64(path: string): number {
    this.require(8, path);
    const raw = this.view.getBigInt64(this.pos, true);
    this.pos += 8;
    if (raw > MAX_SAFE_BIGINT || raw < -MAX_SAFE_BIGINT) {
      malformed(path, `${path} 超出 JS 有符号安全整数范围`);
    }
    return Number(raw);
  }

  readU64Decimal(path: string): string {
    this.require(8, path);
    const raw = this.view.getBigUint64(this.pos, true);
    this.pos += 8;
    return raw.toString();
  }

  readMoney(path: string): string {
    this.require(8, path);
    const raw = this.view.getBigInt64(this.pos, true);
    this.pos += 8;
    return raw.toString();
  }

  readOptMoney(path: string): string | null {
    const tag = this.readU8(path);
    if (tag === 0) return null;
    if (tag === 1) return this.readMoney(path);
    malformed(path, `未知选项标签：${tag}`);
  }

  readPhase(path: string): TradingPhase {
    const tag = this.readU8(path);
    const phase = TRADING_PHASES[tag];
    if (phase === undefined) malformed(path, `未知 TradingPhase 标签：${tag}`);
    return phase;
  }

  readDepth(path: string): Array<[string, number]> {
    const len = this.readU32(path);
    const out: Array<[string, number]> = new Array(len);
    for (let i = 0; i < len; i += 1) {
      const price = this.readMoney(`${path}[${i}][0]`);
      const qty = this.readSafeU64(`${path}[${i}][1]`);
      out[i] = [price, qty];
    }
    return out;
  }

  readStockMap<V>(path: string, readVal: (key: string) => V): Record<string, V> {
    const len = this.readU32(path);
    const out: Record<string, V> = {};
    for (let i = 0; i < len; i += 1) {
      const id = this.readU32(`${path}[${i}].stock_id`);
      const key = String(id);
      if (Object.hasOwn(out, key)) {
        malformed(path, `二进制映射中存在重复键：StockId(${id})`);
      }
      out[key] = readVal(key);
    }
    return out;
  }
}

function readMarketSnapBody(reader: BinaryReader, path: string): MarketSnap {
  return {
    last_price: reader.readMoney(`${path}.last_price`),
    last_close: reader.readMoney(`${path}.last_close`),
    best_bid: reader.readOptMoney(`${path}.best_bid`),
    best_ask: reader.readOptMoney(`${path}.best_ask`),
    bids: reader.readDepth(`${path}.bids`),
    asks: reader.readDepth(`${path}.asks`),
  };
}

function readDailyCandleBody(reader: BinaryReader, path: string): DailyCandle {
  const time = reader.readSafeI64(`${path}.time`);
  const open = reader.readMoney(`${path}.open`);
  const high = reader.readMoney(`${path}.high`);
  const low = reader.readMoney(`${path}.low`);
  const close = reader.readMoney(`${path}.close`);
  const volume = reader.readSafeU64(`${path}.volume`);
  const statsTag = reader.readU8(`${path}.trade_stats`);
  if (statsTag === 0) {
    return { time, open, high, low, close, volume };
  }
  if (statsTag === 1) {
    const turnover_cents = reader.readU64Decimal(`${path}.trade_stats.turnover_cents`);
    const trade_count = reader.readSafeU64(`${path}.trade_stats.trade_count`);
    return { time, open, high, low, close, volume, trade_stats: { turnover_cents, trade_count } };
  }
  malformed(`${path}.trade_stats`, `未知 DailyCandle.trade_stats 标签：${statsTag}`);
}

function readStableKey(reader: BinaryReader, path: string): EventStableKey {
  const phase_rank = reader.readU8(`${path}.phase_rank`);
  const entityTag = reader.readU8(`${path}.entity`);
  let entity: EntityTag;
  if (entityTag === 0) {
    entity = "Session";
  } else if (entityTag === 1) {
    entity = { Stock: reader.readU32(`${path}.entity.Stock`) };
  } else if (entityTag === 2) {
    entity = { Account: reader.readU64Decimal(`${path}.entity.Account`) };
  } else {
    malformed(`${path}.entity`, `未知 EntityTag 标签：${entityTag}`);
  }
  const sourceTag = reader.readU8(`${path}.source`);
  const source = EVENT_SOURCES[sourceTag];
  if (source === undefined) {
    malformed(`${path}.source`, `未知 EventSourceIndex 标签：${sourceTag}`);
  }
  const local_event_index = reader.readSafeU64(`${path}.local_event_index`);
  return { phase_rank, entity, source, local_event_index };
}

function readAuctionPointBody(reader: BinaryReader, path: string): AuctionPoint {
  const key = readStableKey(reader, `${path}.key`);
  const tick = reader.readSafeU64(`${path}.tick`);
  const kindTag = reader.readU8(`${path}.kind`);
  let kind: AuctionPoint["kind"];
  if (kindTag === 0) kind = "Indication";
  else if (kindTag === 1) kind = "Completion";
  else malformed(`${path}.kind`, `未知 AuctionPointKind 标签：${kindTag}`);
  const phase = reader.readPhase(`${path}.phase`);
  const indicative_price = reader.readOptMoney(`${path}.indicative_price`);
  const matched_volume = reader.readSafeU64(`${path}.matched_volume`);
  const imbalanceTag = reader.readU8(`${path}.imbalance`);
  let imbalance: number | null;
  if (imbalanceTag === 0) imbalance = null;
  else if (imbalanceTag === 1) imbalance = reader.readSafeU64(`${path}.imbalance`);
  else malformed(`${path}.imbalance`, `未知 AuctionPoint.imbalance 标签：${imbalanceTag}`);
  return { key, tick, kind, phase, indicative_price, matched_volume, imbalance };
}

function readContinuousPointBody(reader: BinaryReader, path: string): ContinuousPoint {
  const tick = reader.readSafeU64(`${path}.tick`);
  const phase = reader.readPhase(`${path}.phase`);
  const last_price = reader.readMoney(`${path}.last_price`);
  const cumulative_volume = reader.readSafeU64(`${path}.cumulative_volume`);
  const bids = reader.readDepth(`${path}.bids`);
  const asks = reader.readDepth(`${path}.asks`);
  const iopv = reader.readOptMoney(`${path}.iopv`);
  const sharesTag = reader.readU8(`${path}.etf_issued_shares`);
  let etfIssuedShares: number | null = null;
  if (sharesTag === 1) etfIssuedShares = reader.readSafeU64(`${path}.etf_issued_shares`);
  else if (sharesTag !== 0) malformed(`${path}.etf_issued_shares`, `未知 ContinuousPoint.etf_issued_shares 标签：${sharesTag}`);
  return {
    tick,
    phase,
    last_price,
    cumulative_volume,
    bids,
    asks,
    ...(iopv === null ? {} : { iopv }),
    ...(etfIssuedShares === null ? {} : { etf_issued_shares: etfIssuedShares }),
  };
}

/** 从 SMG1 v1 紧凑二进制帧严格解码 `WireTickTimeseriesPayload`。 */
export function decodeTickTimeseriesPayload(
  bytes: Uint8Array,
  path = "BinaryTickTimeseriesPayload",
): WireTickTimeseriesPayload {
  const reader = new BinaryReader(bytes, BINARY_KIND_TICK_TIMESERIES, path);
  const markets = reader.readStockMap(`${path}.markets`, (key) =>
    readMarketSnapBody(reader, `${path}.markets[${key}]`),
  );
  const active_daily_candles = reader.readStockMap(`${path}.active_daily_candles`, (key) =>
    readDailyCandleBody(reader, `${path}.active_daily_candles[${key}]`),
  );
  const closed_daily_candles = reader.readStockMap(`${path}.closed_daily_candles`, (key) =>
    readDailyCandleBody(reader, `${path}.closed_daily_candles[${key}]`),
  );
  const auction_points = reader.readStockMap(`${path}.auction_points`, (key) => {
    const len = reader.readU32(`${path}.auction_points[${key}]`);
    const list: AuctionPoint[] = new Array(len);
    for (let i = 0; i < len; i += 1) {
      list[i] = readAuctionPointBody(reader, `${path}.auction_points[${key}][${i}]`);
    }
    return list;
  });
  const continuous_points = reader.readStockMap(`${path}.continuous_points`, (key) =>
    readContinuousPointBody(reader, `${path}.continuous_points[${key}]`),
  );
  reader.finish(path);
  return {
    markets,
    active_daily_candles,
    closed_daily_candles,
    auction_points,
    continuous_points,
  };
}

/** 从 SMG1 v1 紧凑二进制帧严格解码单个 `MarketSnap`（含五档盘口）。 */
export function decodeMarketSnap(
  bytes: Uint8Array,
  path = "BinaryMarketSnap",
): MarketSnap {
  const reader = new BinaryReader(bytes, BINARY_KIND_MARKET_SNAP, path);
  const snap = readMarketSnapBody(reader, path);
  reader.finish(path);
  return snap;
}

/**
 * 解包跨宿主统一 `KIND_TICK_BATCH_ENVELOPE` 二进制帧（Server WS `Message::Binary` / Tauri Channel Raw）：
 * 解析外层 JSON 元数据并将每帧的 `SMG1 v1` 字节切片零拷贝挂载回 `frames[i].timeseries_payload`，
 * 供下游 `parseRemoteMessage` / `parseTauriEventPayload` / `parseEngineUpdate` 走同一套严格校验与解码。
 */
export function decodeTickBatchEnvelope(
  raw: Uint8Array | ArrayBuffer,
  path = "BinaryTickBatchEnvelope",
): unknown {
  const bytes = raw instanceof ArrayBuffer ? new Uint8Array(raw) : raw;
  const reader = new BinaryReader(bytes, BINARY_KIND_TICK_BATCH_ENVELOPE, path);
  const metaLen = reader.readU32(`${path}.meta_len`);
  const metaBytes = reader.readSlice(bytes, metaLen, `${path}.meta_json`);
  let metaText: string;
  try {
    metaText = UTF8_DECODER.decode(metaBytes);
  } catch (error) {
    malformed(path, `二进制信封元数据不是合法 UTF-8：${error instanceof Error ? error.message : String(error)}`);
  }
  let envelope: unknown;
  try {
    envelope = JSON.parse(metaText);
  } catch (error) {
    malformed(path, `二进制信封元数据不是合法 JSON：${error instanceof Error ? error.message : String(error)}`);
  }
  const frameCount = reader.readU32(`${path}.frame_count`);
  const payloads: Uint8Array[] = new Array(frameCount);
  for (let i = 0; i < frameCount; i += 1) {
    const len = reader.readU32(`${path}.payloads[${i}].len`);
    payloads[i] = reader.readSlice(bytes, len, `${path}.payloads[${i}]`);
  }
  reader.finish(path);

  attachBinaryPayloads(envelope, payloads, path);
  return envelope;
}

function attachBinaryPayloads(
  envelope: unknown,
  payloads: readonly Uint8Array[],
  path: string,
): void {
  if (envelope === null || typeof envelope !== "object" || Array.isArray(envelope)) {
    malformed(path, "二进制信封元数据根必须是对象");
  }
  const root = envelope as Record<string, unknown>;
  // 兼容 Remote WS (`PublisherFrame.update.TickBatch`)、Tauri Channel (`update.TickBatch`) 与直接 `TickBatch` 三种顶层信封形态。
  const updateObj = Object.hasOwn(root, "PublisherFrame")
    ? (root.PublisherFrame as Record<string, unknown> | null | undefined)?.update
    : Object.hasOwn(root, "update")
      ? root.update
      : root;
  if (
    updateObj === null
    || typeof updateObj !== "object"
    || Array.isArray(updateObj)
    || !Object.hasOwn(updateObj, "TickBatch")
  ) {
    malformed(path, "二进制信封元数据缺少 TickBatch");
  }
  const batch = (updateObj as Record<string, unknown>).TickBatch;
  if (
    batch === null
    || typeof batch !== "object"
    || Array.isArray(batch)
    || !Array.isArray((batch as Record<string, unknown>).frames)
  ) {
    malformed(path, "二进制信封元数据缺少 TickBatch.frames");
  }
  const frames = (batch as { frames: unknown[] }).frames;
  if (frames.length !== payloads.length) {
    malformed(path, `二进制信封帧数不匹配：元数据 ${frames.length} 帧，载荷 ${payloads.length} 帧`);
  }
  for (let i = 0; i < frames.length; i += 1) {
    const frame = frames[i];
    if (frame === null || typeof frame !== "object" || Array.isArray(frame)) {
      malformed(`${path}.frames[${i}]`, "二进制信封帧必须是对象");
    }
    (frame as Record<string, unknown>).timeseries_payload = payloads[i]!;
  }
}
