//! Committed tick transport. Sequence bounds use the half-open cursor interval
//! `(seq_from, seq_to]`; an empty frame has equal cursors.

use super::{DailyCandle, Event, Snapshot, StockId, TradingPhase};
use std::collections::{BTreeMap, BTreeSet};
pub mod binary;
mod civil;
mod commit;
mod company_reads;
mod company_writes;
pub use company_reads::{
    CompanyReadError, CompanyReadFailure, CompanyReadQuery, CompanyReadResult,
};
pub use company_writes::{CompanyWriteError, CompanyWriteFailure, ReportCorrectionAcknowledgement};
mod delta;
mod facts;
mod optional_u64;
mod player_orders;
pub use player_orders::{FrozenAsset, OrderVenue, PlayerWorkingOrder, SaveCandidateKey};
mod replay;
pub use civil::*;
pub use commit::project_timeseries;
pub(in crate::session) use commit::{PreparedTickProjection, TickCandidateProjection};
pub use delta::{
    NativeTickBatch, PlayerOrderDelta, PlayerRuntime, PublicRuntimeState, RuntimeDelta,
};
pub use facts::{EventFact, SessionFactCursor};
pub(in crate::session) use player_orders::player_working_order_from_mirror;
pub use replay::*;

#[cfg(test)]
#[path = "stepframe_parity_tests.rs"]
mod stepframe_parity_tests;
#[cfg(test)]
mod wire_golden_tests;

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct TickTimeseriesPayload {
    pub markets: BTreeMap<StockId, super::MarketSnap>,
    pub active_daily_candles: BTreeMap<StockId, DailyCandle>,
    pub closed_daily_candles: BTreeMap<StockId, DailyCandle>,
    pub auction_points: BTreeMap<StockId, Vec<AuctionPoint>>,
    pub continuous_points: BTreeMap<StockId, ContinuousPoint>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct AuctionPoint {
    pub key: super::pipeline::EventStableKey,
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub tick: u64,
    pub kind: AuctionPointKind,
    pub phase: TradingPhase,
    pub indicative_price: Option<crate::Money>,
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub matched_volume: u64,
    #[ts(type = "number | null")]
    #[serde(with = "optional_u64")]
    pub imbalance: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
pub enum AuctionPointKind {
    Indication,
    Completion,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct ContinuousPoint {
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub tick: u64,
    pub phase: TradingPhase,
    pub last_price: crate::Money,
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub cumulative_volume: u64,
    #[serde(with = "super::js_safe_depth")]
    #[ts(type = "Array<[Money, number]>")]
    pub bids: Vec<(crate::Money, u64)>,
    #[serde(with = "super::js_safe_depth")]
    #[ts(type = "Array<[Money, number]>")]
    pub asks: Vec<(crate::Money, u64)>,
    /// 宽基 ETF 后端实时计算的参考净值（IOPV，分）；非 ETF 证券缺席。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub iopv: Option<crate::Money>,
    /// 宽基 ETF 托管专户当前实时已发行流通总份额（随一级市场实时扩容/缩容动态变化）；非 ETF 证券缺席。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub etf_issued_shares: Option<u64>,
}

/// 一个已提交 tick 的发布帧。事件只随 `facts` 记录出现一次（架构项 #6）；
/// 需要纯事件视图的消费方在边界做 `facts.iter().map(|fact| &fact.event)` 投影，
/// wire 不再重复序列化独立 events 数组。
#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[cfg_attr(not(test), derive(Clone))]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct TickFrame {
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub tick: u64,
    pub facts: Vec<EventFact>,
    pub timeseries_payload: TickTimeseriesPayload,
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub seq_from: u64,
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub seq_to: u64,
}

#[cfg(test)]
thread_local! {
    static FRAME_CLONES_FOR_TEST: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) };
}

#[cfg(test)]
pub(in crate::session::protocol) fn take_frame_clones_for_test() -> (usize, usize) {
    FRAME_CLONES_FOR_TEST.with(|count| count.replace((0, 0)))
}

#[cfg(test)]
impl Clone for TickFrame {
    fn clone(&self) -> Self {
        FRAME_CLONES_FOR_TEST.with(|count| {
            let (frames, facts) = count.get();
            count.set((frames + 1, facts + self.facts.len()));
        });
        Self {
            tick: self.tick,
            facts: self.facts.clone(),
            timeseries_payload: self.timeseries_payload.clone(),
            seq_from: self.seq_from,
            seq_to: self.seq_to,
        }
    }
}

impl TickFrame {
    /// 按原帧事件顺序借用本席成交，不按 seq 重排。收盘帧归入推进前的交易日。
    pub fn player_trades(&self) -> impl Iterator<Item = super::PlayerTradeLeg> + '_ {
        self.events()
            .flat_map(|event| event.player_trades(self.tick))
    }

    /// 事件投影：借用事实记录中的事件，不复制身份或第二份权威。
    pub fn events(&self) -> impl DoubleEndedIterator<Item = &Event> + ExactSizeIterator {
        self.facts.iter().map(|fact| &fact.event)
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct TickBatch {
    #[ts(type = "Array<TickFrame>")]
    pub frames: Vec<std::sync::Arc<TickFrame>>,
    pub runtime_snapshot: Option<Snapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub runtime_delta: Option<RuntimeDelta>,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ProtocolError {
    #[error("event identity or sequence mismatch")]
    FactIdentity,
    #[error("update replay mutation or cursor gap")]
    ReplayMismatch,
    #[error("event sequence coverage is not exactly ({from}, {to}]")]
    SequenceCoverage { from: u64, to: u64 },
    #[error("tick batch must contain at least one frame")]
    EmptyBatch,
    #[error("tick frames are not consecutive at tick {tick}")]
    TickContinuity { tick: u64 },
    #[error("runtime snapshot does not match the final frame tick and seq")]
    SnapshotMismatch,
    #[error(
        "runtime delta authority, cursor, player account or working order patch is inconsistent"
    )]
    RuntimeDeltaMismatch,
    #[error("civil update boundary metadata or closing history is inconsistent")]
    CivilBoundary,
}

pub fn validate_sequence(
    events: impl Iterator<Item = u64>,
    len: usize,
    from: u64,
    to: u64,
) -> Result<(), ProtocolError> {
    let invalid = || ProtocolError::SequenceCoverage { from, to };
    if from > crate::orderbook::js_safe_u64::MAX || to > crate::orderbook::js_safe_u64::MAX {
        return Err(invalid());
    }
    let width = to.checked_sub(from).ok_or_else(invalid)?;
    if u64::try_from(len).map_err(|_| invalid())? != width {
        return Err(invalid());
    }
    // 快路径：绝大多数 tick 内 seq 严格按 (from+1..=to) 单调递增，零 BTreeSet 分配完成校验；
    // 仅在乱序到达时才惰性构造 BTreeSet 验证精确覆盖。
    let mut expected = from.saturating_add(1);
    let mut seen: Option<BTreeSet<u64>> = None;
    for seq in events {
        if seq <= from || seq > to {
            return Err(invalid());
        }
        if let Some(set) = &mut seen {
            if !set.insert(seq) {
                return Err(invalid());
            }
        } else if seq == expected {
            expected += 1;
        } else {
            let mut set = BTreeSet::new();
            for prev in (from + 1)..expected {
                set.insert(prev);
            }
            if !set.insert(seq) {
                return Err(invalid());
            }
            seen = Some(set);
        }
    }
    Ok(())
}

impl TickFrame {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.tick > crate::orderbook::js_safe_u64::MAX {
            return Err(ProtocolError::TickContinuity { tick: self.tick });
        }
        facts::validate_facts(&self.facts)?;
        validate_sequence(
            self.facts.iter().map(|fact| fact.event.seq()),
            self.facts.len(),
            self.seq_from,
            self.seq_to,
        )
    }
}

pub(crate) fn validate_frame_refs<'a>(
    frames: impl Iterator<Item = &'a TickFrame>,
) -> Result<(usize, &'a TickFrame, &'a TickFrame), ProtocolError> {
    let mut count = 0usize;
    let mut first: Option<&'a TickFrame> = None;
    let mut previous: Option<&'a TickFrame> = None;
    for frame in frames {
        frame.validate()?;
        if let Some(prev) = previous {
            if prev.tick.checked_add(1) != Some(frame.tick) {
                return Err(ProtocolError::TickContinuity { tick: frame.tick });
            }
            if prev.seq_to != frame.seq_from {
                return Err(ProtocolError::SequenceCoverage {
                    from: prev.seq_to,
                    to: frame.seq_from,
                });
            }
        } else {
            first = Some(frame);
        }
        previous = Some(frame);
        count += 1;
    }
    let first = first.ok_or(ProtocolError::EmptyBatch)?;
    let last = previous.expect("非空帧集");
    Ok((count, first, last))
}

/// market/Civil 共用借用校验，不为检查连续性构造临时 TickBatch 或复制事实记录。
pub fn validate_frames(frames: &[TickFrame]) -> Result<&TickFrame, ProtocolError> {
    validate_frame_refs(frames.iter()).map(|(_, _, last)| last)
}

impl TickBatch {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        let last = validate_frame_refs(self.frames.iter().map(std::sync::Arc::as_ref))
            .map(|(_, _, last)| last)?;
        if self
            .runtime_snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.tick != last.tick || snapshot.seq != last.seq_to)
        {
            return Err(ProtocolError::SnapshotMismatch);
        }
        if let Some(delta) = &self.runtime_delta {
            let first = self.frames.first().ok_or(ProtocolError::EmptyBatch)?;
            if self.runtime_snapshot.is_some()
                || delta.seq_from != first.seq_from
                || delta.seq_to != last.seq_to
                || delta.tick != last.tick
            {
                return Err(ProtocolError::RuntimeDeltaMismatch);
            }
            delta.validate()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod frame_ref_tests {
    use super::*;

    fn frame(tick: u64, seq_from: u64, seq_to: u64) -> TickFrame {
        TickFrame {
            tick,
            facts: Vec::new(),
            timeseries_payload: TickTimeseriesPayload::default(),
            seq_from,
            seq_to,
        }
    }

    #[test]
    fn borrowed_validation_returns_len_first_and_last() {
        let frames = [frame(1, 0, 0), frame(2, 0, 0), frame(3, 0, 0)];
        let (len, first, last) = validate_frame_refs(frames.iter()).unwrap();
        assert_eq!((len, first.tick, last.tick), (3, 1, 3));
    }

    #[test]
    fn borrowed_validation_rejects_empty_tick_gap_and_sequence_gap() {
        assert!(matches!(
            validate_frame_refs(std::iter::empty()),
            Err(ProtocolError::EmptyBatch)
        ));
        assert!(matches!(
            validate_frame_refs([frame(1, 0, 0), frame(3, 0, 0)].iter()),
            Err(ProtocolError::TickContinuity { tick: 3 })
        ));
        assert!(matches!(
            validate_frame_refs([frame(1, 0, 0), frame(2, 1, 1)].iter()),
            Err(ProtocolError::SequenceCoverage { from: 0, to: 1 })
        ));
    }
}
