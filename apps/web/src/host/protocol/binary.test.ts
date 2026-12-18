import { describe, expect, it } from "vitest";
import {
  BINARY_KIND_MARKET_SNAP,
  BINARY_KIND_TICK_BATCH_ENVELOPE,
  BINARY_KIND_TICK_TIMESERIES,
  BINARY_MAGIC,
  BINARY_VERSION,
  decodeMarketSnap,
  decodeTickBatchEnvelope,
  decodeTickTimeseriesPayload,
} from "./binary.ts";
import { parseEngineUpdate } from "./parse.ts";
import { parseRemoteMessage } from "../remote-wire.ts";
import { ProtocolError } from "./types.ts";

/** 由 Rust `packages/engine/src/session/protocol/binary.rs` 真实编码产出的 492 字节 Golden 载荷。 */
const RUST_GOLDEN_HEX =
  "534d473101010100000000000000d204000000000000b00400000000000001d10400000000000001d30400000000000005000000d104000000000000dc05000000000000d004000000000000f00a000000000000cf040000000000000410000000000000ce040000000000007017000000000000cd04000000000000f02300000000000005000000d3040000000000004c04000000000000d404000000000000480d000000000000d5040000000000008813000000000000d604000000000000201c000000000000d704000000000000c422000000000000010000000000000080d8db7000000000b504000000000000d804000000000000ae04000000000000d204000000000000a0ea0100000000000140f73c09000000009c0100000000000001000000000000000087da7000000000a604000000000000ba04000000000000a104000000000000b004000000000000d07e010000000000000100000000000000010000000401000000000207000000000000000500000000000000000001b504000000000000e02e00000000000001b80b00000000000001000000000000002a0000000000000002d204000000000000a0ea01000000000001000000d104000000000000dc0500000000000001000000d3040000000000004c0400000000000001d10400000000000000";

const RUST_GOLDEN_JSON =
  '{"markets":{"0":{"last_price":"1234","last_close":"1200","best_bid":"1233","best_ask":"1235","bids":[["1233",1500],["1232",2800],["1231",4100],["1230",6000],["1229",9200]],"asks":[["1235",1100],["1236",3400],["1237",5000],["1238",7200],["1239",8900]]}},"active_daily_candles":{"0":{"time":1893456000,"open":"1205","high":"1240","low":"1198","close":"1234","volume":125600,"trade_stats":{"turnover_cents":"154990400","trade_count":412}}},"closed_daily_candles":{"0":{"time":1893369600,"open":"1190","high":"1210","low":"1185","close":"1200","volume":98000}},"auction_points":{"0":[{"key":{"phase_rank":4,"entity":{"Stock":0},"source":"PriceTick","local_event_index":7},"tick":5,"kind":"Indication","phase":"CallAuction","indicative_price":"1205","matched_volume":12000,"imbalance":3000}]},"continuous_points":{"0":{"tick":42,"phase":"Continuous","last_price":"1234","cumulative_volume":125600,"bids":[["1233",1500]],"asks":[["1235",1100]],"iopv":"1233"}}}';

function hexToBytes(hex: string): Uint8Array {
  const out = new Uint8Array(hex.length / 2);
  for (let i = 0; i < out.length; i += 1) {
    out[i] = Number.parseInt(hex.slice(i * 2, i * 2 + 2), 16);
  }
  return out;
}

describe("ADR-0048 二进制行情线协议（SMG1 v1）", () => {
  it("TS 解码 Rust Golden 字节与 JSON 权威形态 100% 逐字段一致", () => {
    const bytes = hexToBytes(RUST_GOLDEN_HEX);
    const decoded = decodeTickTimeseriesPayload(bytes);
    const expected = JSON.parse(RUST_GOLDEN_JSON);
    expect(decoded).toEqual(expected);
  });

  it("单个 MarketSnap 完整保留超过 Number.MAX_SAFE_INTEGER 的 i64 金额精度", () => {
    const buf = new ArrayBuffer(6 + 8 + 8 + 1 + 1 + 8 + 4 + 4 + 16);
    const view = new DataView(buf);
    view.setUint8(0, BINARY_MAGIC[0]);
    view.setUint8(1, BINARY_MAGIC[1]);
    view.setUint8(2, BINARY_MAGIC[2]);
    view.setUint8(3, BINARY_MAGIC[3]);
    view.setUint8(4, BINARY_VERSION);
    view.setUint8(5, BINARY_KIND_MARKET_SNAP);
    let pos = 6;
    view.setBigInt64(pos, 9_007_199_254_740_993n, true); pos += 8;
    view.setBigInt64(pos, 100n, true); pos += 8;
    view.setUint8(pos, 0); pos += 1;
    view.setUint8(pos, 1); pos += 1;
    view.setBigInt64(pos, 9_007_199_254_740_999n, true); pos += 8;
    view.setUint32(pos, 0, true); pos += 4;
    view.setUint32(pos, 1, true); pos += 4;
    view.setBigInt64(pos, 9_007_199_254_740_999n, true); pos += 8;
    view.setBigUint64(pos, 500n, true);

    const snap = decodeMarketSnap(new Uint8Array(buf));
    expect(snap).toEqual({
      last_price: "9007199254740993",
      last_close: "100",
      best_bid: null,
      best_ask: "9007199254740999",
      bids: [],
      asks: [["9007199254740999", 500]],
    });
  });

  it("显式拒绝魔数错、版本错、载荷类型错、截断与尾随垃圾字节", () => {
    const valid = hexToBytes(RUST_GOLDEN_HEX);

    const badMagic = valid.slice();
    badMagic[0] = 0x58;
    expect(() => decodeTickTimeseriesPayload(badMagic)).toThrow(ProtocolError);

    const badVersion = valid.slice();
    badVersion[4] = 99;
    expect(() => decodeTickTimeseriesPayload(badVersion)).toThrow("不支持的二进制线协议版本");

    expect(() => decodeMarketSnap(valid)).toThrow(
      `二进制载荷类型不匹配：期望 ${BINARY_KIND_MARKET_SNAP}，实际 ${BINARY_KIND_TICK_TIMESERIES}`,
    );

    expect(() => decodeTickTimeseriesPayload(valid.slice(0, valid.length - 1))).toThrow("截断");

    const trailing = new Uint8Array(valid.length + 1);
    trailing.set(valid);
    trailing[valid.length] = 0xaa;
    expect(() => decodeTickTimeseriesPayload(trailing)).toThrow("未消费的尾随数据");
  });

  it("parseEngineUpdate 自动识别并解码 TickFrame 中的 Uint8Array 二进制 timeseries_payload", () => {
    const binBytes = hexToBytes(RUST_GOLDEN_HEX);
    const updateFromBinary = parseEngineUpdate({
      TickBatch: {
        frames: [{
          tick: 42,
          facts: [],
          timeseries_payload: binBytes,
          seq_from: 10,
          seq_to: 10,
        }],
        runtime_snapshot: null,
      },
    });
    const updateFromJson = parseEngineUpdate({
      TickBatch: {
        frames: [{
          tick: 42,
          facts: [],
          timeseries_payload: JSON.parse(RUST_GOLDEN_JSON),
          seq_from: 10,
          seq_to: 10,
        }],
        runtime_snapshot: null,
      },
    });
    expect(updateFromBinary).toEqual(updateFromJson);

    const corrupted = binBytes.slice();
    corrupted[0] = 0x00;
    expect(() => parseEngineUpdate({
      TickBatch: {
        frames: [{
          tick: 42,
          facts: [],
          timeseries_payload: corrupted,
          seq_from: 10,
          seq_to: 10,
        }],
        runtime_snapshot: null,
      },
    })).toThrow(ProtocolError);
  });

  it("decodeTickBatchEnvelope 与 parseRemoteMessage 统一解包 Server WS 二进制帧", () => {
    const binPayload = hexToBytes(RUST_GOLDEN_HEX);
    const metaJson = new TextEncoder().encode(JSON.stringify({
      PublisherFrame: {
        timeline_generation: 1,
        civil_date: "2030-01-02",
        public_revision: 0,
        observer_lease: "1",
        publication_ordinal: "5",
        update: {
          TickBatch: {
            frames: [{ tick: 42, facts: [], timeseries_payload: null, seq_from: 10, seq_to: 10 }],
            runtime_snapshot: null,
          },
        },
      },
    }));
    const frameBuf = new ArrayBuffer(6 + 4 + metaJson.byteLength + 4 + 4 + binPayload.byteLength);
    const view = new DataView(frameBuf);
    const out = new Uint8Array(frameBuf);
    out.set(BINARY_MAGIC, 0);
    view.setUint8(4, BINARY_VERSION);
    view.setUint8(5, BINARY_KIND_TICK_BATCH_ENVELOPE);
    let pos = 6;
    view.setUint32(pos, metaJson.byteLength, true); pos += 4;
    out.set(metaJson, pos); pos += metaJson.byteLength;
    view.setUint32(pos, 1, true); pos += 4;
    view.setUint32(pos, binPayload.byteLength, true); pos += 4;
    out.set(binPayload, pos);

    const decodedEnvelope = decodeTickBatchEnvelope(out);
    expect(decodedEnvelope).toBeTypeOf("object");

    const remoteMsg = parseRemoteMessage(frameBuf, "1");
    expect(remoteMsg.kind).toBe("protocol");
    if (remoteMsg.kind !== "protocol") throw new Error("expected protocol");
    expect(remoteMsg.lease).toBe("1");
    expect(remoteMsg.ordinal).toBe("5");
    const parsedUpdate = parseEngineUpdate(remoteMsg.update.update);
    expect(parsedUpdate).toEqual(parseEngineUpdate({
      TickBatch: {
        frames: [{
          tick: 42,
          facts: [],
          timeseries_payload: JSON.parse(RUST_GOLDEN_JSON),
          seq_from: 10,
          seq_to: 10,
        }],
        runtime_snapshot: null,
      },
    }));
  });

  it("decodeTickBatchEnvelope 统一解包 Tauri Channel 二进制信封", () => {
    const binPayload = hexToBytes(RUST_GOLDEN_HEX);
    const metaJson = new TextEncoder().encode(JSON.stringify({
      observer_lease: "2",
      session_id: "sess-tauri",
      timeline_id: "tl-tauri",
      publication_ordinal: "9",
      update: {
        TickBatch: {
          frames: [{ tick: 42, facts: [], timeseries_payload: null, seq_from: 10, seq_to: 10 }],
          runtime_snapshot: null,
        },
      },
    }));
    const frameBuf = new ArrayBuffer(6 + 4 + metaJson.byteLength + 4 + 4 + binPayload.byteLength);
    const view = new DataView(frameBuf);
    const out = new Uint8Array(frameBuf);
    out.set(BINARY_MAGIC, 0);
    view.setUint8(4, BINARY_VERSION);
    view.setUint8(5, BINARY_KIND_TICK_BATCH_ENVELOPE);
    let pos = 6;
    view.setUint32(pos, metaJson.byteLength, true); pos += 4;
    out.set(metaJson, pos); pos += metaJson.byteLength;
    view.setUint32(pos, 1, true); pos += 4;
    view.setUint32(pos, binPayload.byteLength, true); pos += 4;
    out.set(binPayload, pos);

    const decoded = decodeTickBatchEnvelope(frameBuf) as {
      observer_lease: string;
      session_id: string;
      timeline_id: string;
      publication_ordinal: string;
      update: unknown;
    };
    expect(decoded.observer_lease).toBe("2");
    expect(decoded.session_id).toBe("sess-tauri");
    expect(decoded.timeline_id).toBe("tl-tauri");
    expect(decoded.publication_ordinal).toBe("9");
    expect(parseEngineUpdate(decoded.update)).toEqual(parseEngineUpdate({
      TickBatch: {
        frames: [{
          tick: 42,
          facts: [],
          timeseries_payload: JSON.parse(RUST_GOLDEN_JSON),
          seq_from: 10,
          seq_to: 10,
        }],
        runtime_snapshot: null,
      },
    }));
  });

  it("实测 1000 次二进制解码与 JSON.parse 性能基准", () => {
    const bytes = hexToBytes(RUST_GOLDEN_HEX);
    const iterations = 1000;
    const tBin = performance.now();
    for (let i = 0; i < iterations; i += 1) {
      decodeTickTimeseriesPayload(bytes);
    }
    const binMs = performance.now() - tBin;

    const tJson = performance.now();
    for (let i = 0; i < iterations; i += 1) {
      JSON.parse(RUST_GOLDEN_JSON);
    }
    const jsonMs = performance.now() - tJson;

    expect(bytes.byteLength).toBe(492);
    expect(RUST_GOLDEN_JSON.length).toBe(954);
    expect(binMs).toBeGreaterThanOrEqual(0);
    expect(jsonMs).toBeGreaterThanOrEqual(0);
    console.info(
      `[BINARY-BENCH] bin_bytes=${bytes.byteLength} json_bytes=${RUST_GOLDEN_JSON.length} decode_1000_bin_ms=${binMs.toFixed(2)} parse_1000_json_ms=${jsonMs.toFixed(2)}`,
    );
  });
});
