//! 高频 60Hz 行情与五档盘口紧凑二进制线协议（ADR-0048，SMG1 v1）。
//!
//! 设计原则：
//! - 零外部依赖、全 Little-Endian、显式魔数与版本（`b"SMG1"` + `version = 1`）。
//! - 金额 `Money` 一律编码为 `i64` 分值，避免任何浮点精度损失（ADR-0031）。
//! - 严禁静默回退：任何截断、尾随垃圾字节、未知枚举 tag、重复键或越界计数均显式返回 `BinaryWireError`。

use std::collections::BTreeMap;

use super::{
    AuctionPoint, AuctionPointKind, ContinuousPoint, EventFact, TickBatch, TickTimeseriesPayload,
};
use crate::session::pipeline::{EntityTag, EventSourceIndex, EventStableKey};
use crate::session::{DailyCandle, DailyTradeStats, MarketSnap, TradingPhase};
use crate::{AccountId, Money, StockId};

/// 二进制帧魔数（4 字节 ASCII `"SMG1"`）。
pub const MAGIC: [u8; 4] = *b"SMG1";
/// 当前线协议版本。
pub const VERSION: u8 = 1;
/// 载荷类型：完整 `TickTimeseriesPayload`。
pub const KIND_TICK_TIMESERIES: u8 = 1;
/// 载荷类型：单个 `MarketSnap`（含五档盘口）。
pub const KIND_MARKET_SNAP: u8 = 2;
/// 载荷类型：跨宿主通用 `TickBatch` 复合二进制信封（元数据 UTF-8 JSON + 每帧 SMG1 二进制分时载荷）。
pub const KIND_TICK_BATCH_ENVELOPE: u8 = 3;

/// 二进制线协议编解码错误（显式报告，绝不静默吞错）。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BinaryWireError {
    #[error("二进制帧魔数无效，期望 SMG1")]
    InvalidMagic,
    #[error("不支持的二进制线协议版本：{0}")]
    UnsupportedVersion(u8),
    #[error("二进制载荷类型不匹配：期望 {expected}，实际 {actual}")]
    UnexpectedKind { expected: u8, actual: u8 },
    #[error("二进制载荷被截断，需要 {needed} 字节但仅剩 {remaining} 字节")]
    Truncated { needed: usize, remaining: usize },
    #[error("二进制载荷末尾存在 {0} 字节未消费的尾随数据")]
    TrailingBytes(usize),
    #[error("未知枚举或选项标签：字段 {field} 收到 {tag}")]
    InvalidTag { field: &'static str, tag: u8 },
    #[error("二进制映射中存在重复键：StockId({0})")]
    DuplicateStockId(u32),
    #[error("序列长度超出 u32 协议上限：{0}")]
    LengthOverflow(usize),
}

/// 将 `TickTimeseriesPayload` 编码为 `SMG1 v1` 紧凑二进制帧。
pub fn encode_tick_timeseries(payload: &TickTimeseriesPayload) -> Result<Vec<u8>, BinaryWireError> {
    let mut enc = Encoder::with_capacity(KIND_TICK_TIMESERIES, 512);
    encode_tick_timeseries_body(&mut enc, payload)?;
    Ok(enc.into_bytes())
}

fn encode_tick_timeseries_body(
    enc: &mut Encoder,
    payload: &TickTimeseriesPayload,
) -> Result<(), BinaryWireError> {
    enc.write_stock_map(&payload.markets, encode_market_snap_body)?;
    enc.write_stock_map(&payload.active_daily_candles, encode_daily_candle_body)?;
    enc.write_stock_map(&payload.closed_daily_candles, encode_daily_candle_body)?;
    enc.write_stock_map(&payload.auction_points, |enc, points| {
        enc.write_len(points.len())?;
        for point in points {
            encode_auction_point_body(enc, point)?;
        }
        Ok(())
    })?;
    enc.write_stock_map(&payload.continuous_points, encode_continuous_point_body)?;
    Ok(())
}

/// 从 `SMG1 v1` 紧凑二进制帧严格解码 `TickTimeseriesPayload`。
pub fn decode_tick_timeseries(bytes: &[u8]) -> Result<TickTimeseriesPayload, BinaryWireError> {
    let mut dec = Decoder::new(bytes, KIND_TICK_TIMESERIES)?;
    let markets = dec.read_stock_map(decode_market_snap_body)?;
    let active_daily_candles = dec.read_stock_map(decode_daily_candle_body)?;
    let closed_daily_candles = dec.read_stock_map(decode_daily_candle_body)?;
    let auction_points = dec.read_stock_map(|dec| {
        let len = dec.read_len()?;
        let mut points = Vec::with_capacity(len.min(1024));
        for _ in 0..len {
            points.push(decode_auction_point_body(dec)?);
        }
        Ok(points)
    })?;
    let continuous_points = dec.read_stock_map(decode_continuous_point_body)?;
    dec.finish()?;
    Ok(TickTimeseriesPayload {
        markets,
        active_daily_candles,
        closed_daily_candles,
        auction_points,
        continuous_points,
    })
}

/// 将单个 `MarketSnap`（含五档盘口）编码为 `SMG1 v1` 紧凑二进制帧。
pub fn encode_market_snap(snap: &MarketSnap) -> Result<Vec<u8>, BinaryWireError> {
    let mut enc = Encoder::new(KIND_MARKET_SNAP);
    encode_market_snap_body(&mut enc, snap)?;
    Ok(enc.into_bytes())
}

/// 从 `SMG1 v1` 紧凑二进制帧严格解码单个 `MarketSnap`。
pub fn decode_market_snap(bytes: &[u8]) -> Result<MarketSnap, BinaryWireError> {
    let mut dec = Decoder::new(bytes, KIND_MARKET_SNAP)?;
    let snap = decode_market_snap_body(&mut dec)?;
    dec.finish()?;
    Ok(snap)
}

// ── 跨宿主统一 TickBatch 二进制编码（WASM / Server WS / Tauri 共用）────────

/// 将 `TickTimeseriesPayload` 编码为 `serialize_bytes` 的统一序列化包装（供 WASM `js_serde` 输出原生 `Uint8Array`）。
pub struct BinaryTimeseriesPayload<'a>(pub &'a TickTimeseriesPayload);

impl serde::Serialize for BinaryTimeseriesPayload<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let bytes = encode_tick_timeseries(self.0).map_err(serde::ser::Error::custom)?;
        serializer.serialize_bytes(&bytes)
    }
}

#[derive(serde::Serialize)]
struct BinaryTickFrame<'a> {
    tick: u64,
    facts: &'a [EventFact],
    timeseries_payload: BinaryTimeseriesPayload<'a>,
    seq_from: u64,
    seq_to: u64,
}

struct BinaryFramesSeq<'a>(&'a [std::sync::Arc<super::TickFrame>]);

impl serde::Serialize for BinaryFramesSeq<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.0.iter().map(|frame| BinaryTickFrame {
            tick: frame.tick,
            facts: &frame.facts,
            timeseries_payload: BinaryTimeseriesPayload(&frame.timeseries_payload),
            seq_from: frame.seq_from,
            seq_to: frame.seq_to,
        }))
    }
}

/// 跨宿主共享的 `TickBatch` 二进制序列化包装（供支持原生 `Uint8Array` 的通道直接序列化）。
pub struct BinaryTickBatch<'a>(pub &'a TickBatch);

impl serde::Serialize for BinaryTickBatch<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let field_count = if self.0.runtime_delta.is_some() { 3 } else { 2 };
        let mut state = serializer.serialize_struct("TickBatch", field_count)?;
        state.serialize_field("frames", &BinaryFramesSeq(&self.0.frames))?;
        state.serialize_field("runtime_snapshot", &self.0.runtime_snapshot)?;
        if let Some(delta) = &self.0.runtime_delta {
            state.serialize_field("runtime_delta", delta)?;
        }
        state.end()
    }
}

/// 纯字节流通道（Server WebSocket `Message::Binary` / Tauri 原始字节流）用的 `TickBatch` 轻量骨架：
/// 保留 `facts`、`runtime_snapshot`、`runtime_delta` 与帧游标，`timeseries_payload` 留空占位，
/// 实际分时载荷紧随其后作为纯 `SMG1 v1` 字节切片附着（零 Base64 膨胀）。
#[derive(serde::Serialize)]
struct SkeletonTickFrame<'a> {
    tick: u64,
    facts: &'a [EventFact],
    timeseries_payload: (),
    seq_from: u64,
    seq_to: u64,
}

struct SkeletonFramesSeq<'a>(&'a [std::sync::Arc<super::TickFrame>]);

impl serde::Serialize for SkeletonFramesSeq<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.0.iter().map(|frame| SkeletonTickFrame {
            tick: frame.tick,
            facts: &frame.facts,
            timeseries_payload: (),
            seq_from: frame.seq_from,
            seq_to: frame.seq_to,
        }))
    }
}

pub struct TickBatchSkeleton<'a>(pub &'a TickBatch);

impl serde::Serialize for TickBatchSkeleton<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let field_count = if self.0.runtime_delta.is_some() { 3 } else { 2 };
        let mut state = serializer.serialize_struct("TickBatch", field_count)?;
        state.serialize_field("frames", &SkeletonFramesSeq(&self.0.frames))?;
        state.serialize_field("runtime_snapshot", &self.0.runtime_snapshot)?;
        if let Some(delta) = &self.0.runtime_delta {
            state.serialize_field("runtime_delta", delta)?;
        }
        state.end()
    }
}

/// 将任意宿主外层信封 JSON 字节（其中 `TickBatch` 由 [`TickBatchSkeleton`] 序列化）与每帧的
/// `SMG1 v1` 二进制 `timeseries_payload` 直接写入单一预分配缓冲区（零中间 Vec、零二次拷贝）。
pub fn encode_tick_batch_envelope(
    meta_json: &[u8],
    batch: &TickBatch,
) -> Result<Vec<u8>, BinaryWireError> {
    let est = 16 + meta_json.len() + batch.frames.len() * 512;
    let mut enc = Encoder::with_capacity(KIND_TICK_BATCH_ENVELOPE, est);
    enc.write_len(meta_json.len())?;
    enc.buf.extend_from_slice(meta_json);
    encode_tick_batch_frames_into(&mut enc, batch)?;
    Ok(enc.into_bytes())
}

/// 单缓冲直写版：将外层元数据 `meta` 直接以 `serde_json::to_writer` 写入总缓冲区并回填长度，
/// 再将每帧 `SMG1 v1` 分时载荷直接写入同一缓冲区，全过程仅 1 次 `Vec` 分配、0 次中间拷贝。
pub fn encode_tick_batch_envelope_with_meta<T: serde::Serialize>(
    meta: &T,
    batch: &TickBatch,
) -> Result<Vec<u8>, String> {
    let est = 512 + batch.frames.len() * 512;
    let mut enc = Encoder::with_capacity(KIND_TICK_BATCH_ENVELOPE, est);
    let len_pos = enc.buf.len();
    enc.buf.extend_from_slice(&0u32.to_le_bytes());
    let start = enc.buf.len();
    serde_json::to_writer(&mut enc.buf, meta)
        .map_err(|error| format!("序列化 TickBatch 二进制信封元数据失败：{error}"))?;
    let meta_len = u32::try_from(enc.buf.len() - start)
        .map_err(|_| BinaryWireError::LengthOverflow(enc.buf.len() - start).to_string())?;
    enc.buf[len_pos..len_pos + 4].copy_from_slice(&meta_len.to_le_bytes());
    encode_tick_batch_frames_into(&mut enc, batch)
        .map_err(|error| format!("编码 TickBatch SMG1 二进制帧失败：{error}"))?;
    Ok(enc.into_bytes())
}

fn encode_tick_batch_frames_into(
    enc: &mut Encoder,
    batch: &TickBatch,
) -> Result<(), BinaryWireError> {
    enc.write_len(batch.frames.len())?;
    for frame in &batch.frames {
        let len_pos = enc.buf.len();
        enc.buf.extend_from_slice(&0u32.to_le_bytes());
        let start = enc.buf.len();
        enc.buf.extend_from_slice(&MAGIC);
        enc.buf.push(VERSION);
        enc.buf.push(KIND_TICK_TIMESERIES);
        encode_tick_timeseries_body(enc, &frame.timeseries_payload)?;
        let payload_len = u32::try_from(enc.buf.len() - start)
            .map_err(|_| BinaryWireError::LengthOverflow(enc.buf.len() - start))?;
        enc.buf[len_pos..len_pos + 4].copy_from_slice(&payload_len.to_le_bytes());
    }
    Ok(())
}

/// 解包 [`encode_tick_batch_envelope`] 生成的统一二进制帧，返回 `(meta_json_bytes, frame_timeseries_slices)`。
pub fn decode_tick_batch_envelope(
    bytes: &[u8],
) -> Result<(Vec<u8>, Vec<Vec<u8>>), BinaryWireError> {
    let mut dec = Decoder::new(bytes, KIND_TICK_BATCH_ENVELOPE)?;
    let meta_len = dec.read_len()?;
    let meta_json = dec.read_bytes(meta_len)?.to_vec();
    let frame_count = dec.read_len()?;
    let mut payloads = Vec::with_capacity(frame_count.min(256));
    for _ in 0..frame_count {
        let len = dec.read_len()?;
        payloads.push(dec.read_bytes(len)?.to_vec());
    }
    dec.finish()?;
    Ok((meta_json, payloads))
}

// ── 字段级编解码实现 ────────────────────────────────────────────────────────

fn encode_market_snap_body(enc: &mut Encoder, snap: &MarketSnap) -> Result<(), BinaryWireError> {
    enc.write_money(snap.last_price);
    enc.write_money(snap.last_close);
    enc.write_opt_money(snap.best_bid);
    enc.write_opt_money(snap.best_ask);
    enc.write_depth(&snap.bids)?;
    enc.write_depth(&snap.asks)?;
    Ok(())
}

fn decode_market_snap_body(dec: &mut Decoder<'_>) -> Result<MarketSnap, BinaryWireError> {
    let last_price = dec.read_money()?;
    let last_close = dec.read_money()?;
    let best_bid = dec.read_opt_money("MarketSnap.best_bid")?;
    let best_ask = dec.read_opt_money("MarketSnap.best_ask")?;
    let bids = dec.read_depth()?;
    let asks = dec.read_depth()?;
    Ok(MarketSnap {
        last_price,
        last_close,
        best_bid,
        best_ask,
        bids,
        asks,
    })
}

fn encode_daily_candle_body(
    enc: &mut Encoder,
    candle: &DailyCandle,
) -> Result<(), BinaryWireError> {
    enc.write_i64(candle.time);
    enc.write_money(candle.open);
    enc.write_money(candle.high);
    enc.write_money(candle.low);
    enc.write_money(candle.close);
    enc.write_u64(candle.volume);
    match &candle.trade_stats {
        None => enc.write_u8(0),
        Some(stats) => {
            enc.write_u8(1);
            enc.write_u64(stats.turnover_cents);
            enc.write_u64(stats.trade_count);
        }
    }
    Ok(())
}

fn decode_daily_candle_body(dec: &mut Decoder<'_>) -> Result<DailyCandle, BinaryWireError> {
    let time = dec.read_i64()?;
    let open = dec.read_money()?;
    let high = dec.read_money()?;
    let low = dec.read_money()?;
    let close = dec.read_money()?;
    let volume = dec.read_u64()?;
    let trade_stats = match dec.read_u8()? {
        0 => None,
        1 => Some(DailyTradeStats {
            turnover_cents: dec.read_u64()?,
            trade_count: dec.read_u64()?,
        }),
        tag => {
            return Err(BinaryWireError::InvalidTag {
                field: "DailyCandle.trade_stats",
                tag,
            })
        }
    };
    Ok(DailyCandle {
        time,
        open,
        high,
        low,
        close,
        volume,
        trade_stats,
    })
}

fn encode_auction_point_body(
    enc: &mut Encoder,
    point: &AuctionPoint,
) -> Result<(), BinaryWireError> {
    encode_stable_key(enc, &point.key);
    enc.write_u64(point.tick);
    enc.write_u8(match point.kind {
        AuctionPointKind::Indication => 0,
        AuctionPointKind::Completion => 1,
    });
    enc.write_u8(encode_phase(point.phase));
    enc.write_opt_money(point.indicative_price);
    enc.write_u64(point.matched_volume);
    match point.imbalance {
        None => enc.write_u8(0),
        Some(v) => {
            enc.write_u8(1);
            enc.write_u64(v);
        }
    }
    Ok(())
}

fn decode_auction_point_body(dec: &mut Decoder<'_>) -> Result<AuctionPoint, BinaryWireError> {
    let key = decode_stable_key(dec)?;
    let tick = dec.read_u64()?;
    let kind = match dec.read_u8()? {
        0 => AuctionPointKind::Indication,
        1 => AuctionPointKind::Completion,
        tag => {
            return Err(BinaryWireError::InvalidTag {
                field: "AuctionPoint.kind",
                tag,
            })
        }
    };
    let phase = decode_phase(dec.read_u8()?)?;
    let indicative_price = dec.read_opt_money("AuctionPoint.indicative_price")?;
    let matched_volume = dec.read_u64()?;
    let imbalance = match dec.read_u8()? {
        0 => None,
        1 => Some(dec.read_u64()?),
        tag => {
            return Err(BinaryWireError::InvalidTag {
                field: "AuctionPoint.imbalance",
                tag,
            })
        }
    };
    Ok(AuctionPoint {
        key,
        tick,
        kind,
        phase,
        indicative_price,
        matched_volume,
        imbalance,
    })
}

fn encode_continuous_point_body(
    enc: &mut Encoder,
    point: &ContinuousPoint,
) -> Result<(), BinaryWireError> {
    enc.write_u64(point.tick);
    enc.write_u8(encode_phase(point.phase));
    enc.write_money(point.last_price);
    enc.write_u64(point.cumulative_volume);
    enc.write_depth(&point.bids)?;
    enc.write_depth(&point.asks)?;
    enc.write_opt_money(point.iopv);
    match point.etf_issued_shares {
        None => enc.write_u8(0),
        Some(shares) => {
            enc.write_u8(1);
            enc.write_u32(shares);
        }
    }
    Ok(())
}

fn decode_continuous_point_body(dec: &mut Decoder<'_>) -> Result<ContinuousPoint, BinaryWireError> {
    let tick = dec.read_u64()?;
    let phase = decode_phase(dec.read_u8()?)?;
    let last_price = dec.read_money()?;
    let cumulative_volume = dec.read_u64()?;
    let bids = dec.read_depth()?;
    let asks = dec.read_depth()?;
    let iopv = dec.read_opt_money("ContinuousPoint.iopv")?;
    let etf_issued_shares = match dec.read_u8()? {
        0 => None,
        1 => Some(dec.read_u32()?),
        tag => {
            return Err(BinaryWireError::InvalidTag {
                field: "ContinuousPoint.etf_issued_shares",
                tag,
            })
        }
    };
    Ok(ContinuousPoint {
        tick,
        phase,
        last_price,
        cumulative_volume,
        bids,
        asks,
        iopv,
        etf_issued_shares,
    })
}

fn encode_stable_key(enc: &mut Encoder, key: &EventStableKey) {
    enc.write_u8(key.phase_rank());
    match *key.entity() {
        EntityTag::Session => enc.write_u8(0),
        EntityTag::Stock(stock) => {
            enc.write_u8(1);
            enc.write_u32(stock.0);
        }
        EntityTag::Account(account) => {
            enc.write_u8(2);
            enc.write_u64(account.0);
        }
    }
    enc.write_u8(key.source().rank());
    enc.write_u64(key.local_event_index());
}

fn decode_stable_key(dec: &mut Decoder<'_>) -> Result<EventStableKey, BinaryWireError> {
    let phase_rank = dec.read_u8()?;
    let entity = match dec.read_u8()? {
        0 => EntityTag::Session,
        1 => EntityTag::Stock(StockId(dec.read_u32()?)),
        2 => EntityTag::Account(AccountId(dec.read_u64()?)),
        tag => {
            return Err(BinaryWireError::InvalidTag {
                field: "EventStableKey.entity",
                tag,
            })
        }
    };
    let source = match dec.read_u8()? {
        0 => EventSourceIndex::Sealed,
        1 => EventSourceIndex::QuoteExpiry,
        2 => EventSourceIndex::PriceTick,
        3 => EventSourceIndex::DayEnd,
        4 => EventSourceIndex::Session,
        tag => {
            return Err(BinaryWireError::InvalidTag {
                field: "EventStableKey.source",
                tag,
            })
        }
    };
    let local_event_index = dec.read_u64()?;
    Ok(EventStableKey::from_parts(
        phase_rank,
        entity,
        source,
        local_event_index,
    ))
}

const fn encode_phase(phase: TradingPhase) -> u8 {
    match phase {
        TradingPhase::CallAuction => 0,
        TradingPhase::PreOpen => 1,
        TradingPhase::Continuous => 2,
        TradingPhase::ClosingAuction => 3,
    }
}

fn decode_phase(tag: u8) -> Result<TradingPhase, BinaryWireError> {
    match tag {
        0 => Ok(TradingPhase::CallAuction),
        1 => Ok(TradingPhase::PreOpen),
        2 => Ok(TradingPhase::Continuous),
        3 => Ok(TradingPhase::ClosingAuction),
        _ => Err(BinaryWireError::InvalidTag {
            field: "TradingPhase",
            tag,
        }),
    }
}

// ── 底层小端读写器 ──────────────────────────────────────────────────────────

struct Encoder {
    buf: Vec<u8>,
}

impl Encoder {
    fn new(kind: u8) -> Self {
        Self::with_capacity(kind, 256)
    }

    fn with_capacity(kind: u8, capacity: usize) -> Self {
        let mut buf = Vec::with_capacity(capacity);
        buf.extend_from_slice(&MAGIC);
        buf.push(VERSION);
        buf.push(kind);
        Self { buf }
    }

    fn into_bytes(self) -> Vec<u8> {
        self.buf
    }

    fn write_u8(&mut self, v: u8) {
        self.buf.push(v);
    }

    fn write_u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn write_u64(&mut self, v: u64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn write_i64(&mut self, v: i64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn write_money(&mut self, v: Money) {
        self.write_i64(v.cents());
    }

    fn write_opt_money(&mut self, v: Option<Money>) {
        match v {
            None => self.write_u8(0),
            Some(m) => {
                self.write_u8(1);
                self.write_money(m);
            }
        }
    }

    fn write_len(&mut self, len: usize) -> Result<(), BinaryWireError> {
        let count = u32::try_from(len).map_err(|_| BinaryWireError::LengthOverflow(len))?;
        self.write_u32(count);
        Ok(())
    }

    fn write_depth(&mut self, depth: &[(Money, u64)]) -> Result<(), BinaryWireError> {
        self.write_len(depth.len())?;
        for &(price, qty) in depth {
            self.write_money(price);
            self.write_u64(qty);
        }
        Ok(())
    }

    fn write_stock_map<V>(
        &mut self,
        map: &BTreeMap<StockId, V>,
        mut write_val: impl FnMut(&mut Self, &V) -> Result<(), BinaryWireError>,
    ) -> Result<(), BinaryWireError> {
        self.write_len(map.len())?;
        for (&stock, val) in map {
            self.write_u32(stock.0);
            write_val(self, val)?;
        }
        Ok(())
    }
}

struct Decoder<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Decoder<'a> {
    fn new(bytes: &'a [u8], expected_kind: u8) -> Result<Self, BinaryWireError> {
        let mut dec = Self { bytes, pos: 0 };
        let magic = dec.read_exact::<4>()?;
        if magic != MAGIC {
            return Err(BinaryWireError::InvalidMagic);
        }
        let version = dec.read_u8()?;
        if version != VERSION {
            return Err(BinaryWireError::UnsupportedVersion(version));
        }
        let kind = dec.read_u8()?;
        if kind != expected_kind {
            return Err(BinaryWireError::UnexpectedKind {
                expected: expected_kind,
                actual: kind,
            });
        }
        Ok(dec)
    }

    fn finish(self) -> Result<(), BinaryWireError> {
        let remaining = self.bytes.len().saturating_sub(self.pos);
        if remaining != 0 {
            return Err(BinaryWireError::TrailingBytes(remaining));
        }
        Ok(())
    }

    fn read_exact<const N: usize>(&mut self) -> Result<[u8; N], BinaryWireError> {
        let remaining = self.bytes.len().saturating_sub(self.pos);
        if remaining < N {
            return Err(BinaryWireError::Truncated {
                needed: N,
                remaining,
            });
        }
        let mut out = [0u8; N];
        out.copy_from_slice(&self.bytes[self.pos..self.pos + N]);
        self.pos += N;
        Ok(out)
    }

    fn read_bytes(&mut self, len: usize) -> Result<&'a [u8], BinaryWireError> {
        let remaining = self.bytes.len().saturating_sub(self.pos);
        if remaining < len {
            return Err(BinaryWireError::Truncated {
                needed: len,
                remaining,
            });
        }
        let slice = &self.bytes[self.pos..self.pos + len];
        self.pos += len;
        Ok(slice)
    }

    fn read_u8(&mut self) -> Result<u8, BinaryWireError> {
        Ok(self.read_exact::<1>()?[0])
    }

    fn read_u32(&mut self) -> Result<u32, BinaryWireError> {
        Ok(u32::from_le_bytes(self.read_exact::<4>()?))
    }

    fn read_u64(&mut self) -> Result<u64, BinaryWireError> {
        Ok(u64::from_le_bytes(self.read_exact::<8>()?))
    }

    fn read_i64(&mut self) -> Result<i64, BinaryWireError> {
        Ok(i64::from_le_bytes(self.read_exact::<8>()?))
    }

    fn read_money(&mut self) -> Result<Money, BinaryWireError> {
        Ok(Money::from_cents(self.read_i64()?))
    }

    fn read_opt_money(&mut self, field: &'static str) -> Result<Option<Money>, BinaryWireError> {
        match self.read_u8()? {
            0 => Ok(None),
            1 => Ok(Some(self.read_money()?)),
            tag => Err(BinaryWireError::InvalidTag { field, tag }),
        }
    }

    fn read_len(&mut self) -> Result<usize, BinaryWireError> {
        Ok(self.read_u32()? as usize)
    }

    fn read_depth(&mut self) -> Result<Vec<(Money, u64)>, BinaryWireError> {
        let len = self.read_len()?;
        let mut out = Vec::with_capacity(len.min(64));
        for _ in 0..len {
            let price = self.read_money()?;
            let qty = self.read_u64()?;
            out.push((price, qty));
        }
        Ok(out)
    }

    fn read_stock_map<V>(
        &mut self,
        mut read_val: impl FnMut(&mut Self) -> Result<V, BinaryWireError>,
    ) -> Result<BTreeMap<StockId, V>, BinaryWireError> {
        let len = self.read_len()?;
        let mut map = BTreeMap::new();
        for _ in 0..len {
            let id = StockId(self.read_u32()?);
            let val = read_val(self)?;
            if map.insert(id, val).is_some() {
                return Err(BinaryWireError::DuplicateStockId(id.0));
            }
        }
        Ok(map)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_payload() -> TickTimeseriesPayload {
        let mut markets = BTreeMap::new();
        markets.insert(
            StockId(0),
            MarketSnap {
                last_price: Money::from_cents(1_234),
                last_close: Money::from_cents(1_200),
                best_bid: Some(Money::from_cents(1_233)),
                best_ask: Some(Money::from_cents(1_235)),
                bids: vec![
                    (Money::from_cents(1_233), 1_500),
                    (Money::from_cents(1_232), 2_800),
                    (Money::from_cents(1_231), 4_100),
                    (Money::from_cents(1_230), 6_000),
                    (Money::from_cents(1_229), 9_200),
                ],
                asks: vec![
                    (Money::from_cents(1_235), 1_100),
                    (Money::from_cents(1_236), 3_400),
                    (Money::from_cents(1_237), 5_000),
                    (Money::from_cents(1_238), 7_200),
                    (Money::from_cents(1_239), 8_900),
                ],
            },
        );
        let mut active_daily_candles = BTreeMap::new();
        active_daily_candles.insert(
            StockId(0),
            DailyCandle {
                time: 1_893_456_000,
                open: Money::from_cents(1_205),
                high: Money::from_cents(1_240),
                low: Money::from_cents(1_198),
                close: Money::from_cents(1_234),
                volume: 125_600,
                trade_stats: Some(DailyTradeStats {
                    turnover_cents: 154_990_400,
                    trade_count: 412,
                }),
            },
        );
        let mut closed_daily_candles = BTreeMap::new();
        closed_daily_candles.insert(
            StockId(0),
            DailyCandle {
                time: 1_893_369_600,
                open: Money::from_cents(1_190),
                high: Money::from_cents(1_210),
                low: Money::from_cents(1_185),
                close: Money::from_cents(1_200),
                volume: 98_000,
                trade_stats: None,
            },
        );
        let mut auction_points = BTreeMap::new();
        auction_points.insert(
            StockId(0),
            vec![AuctionPoint {
                key: EventStableKey::from_parts(
                    4,
                    EntityTag::Stock(StockId(0)),
                    EventSourceIndex::PriceTick,
                    7,
                ),
                tick: 5,
                kind: AuctionPointKind::Indication,
                phase: TradingPhase::CallAuction,
                indicative_price: Some(Money::from_cents(1_205)),
                matched_volume: 12_000,
                imbalance: Some(3_000),
            }],
        );
        let mut continuous_points = BTreeMap::new();
        continuous_points.insert(
            StockId(0),
            ContinuousPoint {
                tick: 42,
                phase: TradingPhase::Continuous,
                last_price: Money::from_cents(1_234),
                cumulative_volume: 125_600,
                bids: vec![(Money::from_cents(1_233), 1_500)],
                asks: vec![(Money::from_cents(1_235), 1_100)],
                iopv: Some(Money::from_cents(1_233)),
                etf_issued_shares: None,
            },
        );
        TickTimeseriesPayload {
            markets,
            active_daily_candles,
            closed_daily_candles,
            auction_points,
            continuous_points,
        }
    }

    #[test]
    fn tick_timeseries_roundtrip_is_lossless_and_much_smaller_than_json() {
        let payload = sample_payload();
        let bin = encode_tick_timeseries(&payload).expect("二进制编码必须成功");
        let decoded = decode_tick_timeseries(&bin).expect("二进制解码必须成功");
        assert_eq!(decoded, payload);

        let json_bytes = serde_json::to_vec(&payload).expect("JSON 序列化");
        assert!(
            bin.len() * 10 < json_bytes.len() * 6,
            "紧凑二进制体积 ({}) 应显著小于 JSON ({})（< 60%）",
            bin.len(),
            json_bytes.len()
        );
    }

    #[test]
    fn market_snap_roundtrip_preserves_extreme_i64_money_and_rejects_malformed_frames() {
        let snap = MarketSnap {
            last_price: Money::from_cents(9_007_199_254_740_993), // 超过 JS Number.MAX_SAFE_INTEGER
            last_close: Money::from_cents(100),
            best_bid: None,
            best_ask: Some(Money::from_cents(9_007_199_254_740_999)),
            bids: vec![],
            asks: vec![(Money::from_cents(9_007_199_254_740_999), 500)],
        };
        let bin = encode_market_snap(&snap).expect("编码必须成功");
        assert_eq!(decode_market_snap(&bin).expect("解码必须成功"), snap);

        // 魔数损坏
        let mut bad_magic = bin.clone();
        bad_magic[0] = b'X';
        assert_eq!(
            decode_market_snap(&bad_magic),
            Err(BinaryWireError::InvalidMagic)
        );

        // 版本不匹配
        let mut bad_ver = bin.clone();
        bad_ver[4] = 99;
        assert_eq!(
            decode_market_snap(&bad_ver),
            Err(BinaryWireError::UnsupportedVersion(99))
        );

        // 载荷类型不匹配
        assert_eq!(
            decode_tick_timeseries(&bin),
            Err(BinaryWireError::UnexpectedKind {
                expected: KIND_TICK_TIMESERIES,
                actual: KIND_MARKET_SNAP
            })
        );

        // 截断
        assert!(matches!(
            decode_market_snap(&bin[..bin.len() - 1]),
            Err(BinaryWireError::Truncated { .. })
        ));

        // 尾随垃圾字节
        let mut trailing = bin.clone();
        trailing.push(0xAA);
        assert_eq!(
            decode_market_snap(&trailing),
            Err(BinaryWireError::TrailingBytes(1))
        );
    }

    #[test]
    fn tick_batch_envelope_roundtrip_packs_skeleton_and_binary_payloads() {
        let payload = sample_payload();
        let batch = TickBatch {
            frames: vec![std::sync::Arc::new(super::super::TickFrame {
                tick: 42,
                facts: vec![],
                timeseries_payload: payload.clone(),
                seq_from: 10,
                seq_to: 10,
            })],
            runtime_snapshot: None,
            runtime_delta: None,
        };
        let meta = serde_json::to_vec(&serde_json::json!({
            "PublisherFrame": {
                "timeline_generation": 1,
                "civil_date": "2030-01-02",
                "public_revision": 0,
                "observer_lease": "1",
                "publication_ordinal": "5",
                "update": { "TickBatch": TickBatchSkeleton(&batch) },
            }
        }))
        .expect("骨架元数据序列化必须成功");
        let bin = encode_tick_batch_envelope(&meta, &batch).expect("复合信封编码必须成功");
        let (decoded_meta, decoded_payloads) =
            decode_tick_batch_envelope(&bin).expect("复合信封解码必须成功");
        assert_eq!(decoded_meta, meta);
        assert_eq!(decoded_payloads.len(), 1);
        assert_eq!(
            decode_tick_timeseries(&decoded_payloads[0]).expect("分时载荷必须无损还原"),
            payload
        );
    }

    #[test]
    fn print_cross_language_golden_hex_for_ts_parity() {
        let payload = sample_payload();
        let bin = encode_tick_timeseries(&payload).expect("编码成功");
        let hex: String = bin.iter().map(|b| format!("{b:02x}")).collect();
        let json = serde_json::to_string(&payload).expect("JSON 序列化");
        println!(
            "[BINARY-GOLDEN] len={} json_len={} hex={hex}",
            bin.len(),
            json.len()
        );
        println!("[BINARY-GOLDEN-JSON] {json}");
    }
}
