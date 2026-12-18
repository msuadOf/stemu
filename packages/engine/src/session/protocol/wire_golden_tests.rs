use super::{
    AuctionPoint, AuctionPointKind, ContinuousPoint, EventFact, TickFrame, TickTimeseriesPayload,
};
use crate::session::pipeline::EventStableKey;
use crate::session::{DailyCandle, DailyTradeStats, Event, MarketSnap, TradingPhase};
use crate::{Money, StockId};

fn candle() -> DailyCandle {
    DailyCandle {
        time: 1_893_456_000,
        open: Money::from_cents(1_000),
        high: Money::from_cents(1_005),
        low: Money::from_cents(997),
        close: Money::from_cents(1_002),
        volume: 1_200,
        trade_stats: Some(DailyTradeStats {
            turnover_cents: 1_202_400,
            trade_count: 9,
        }),
    }
}

fn bids() -> Vec<(Money, u64)> {
    [
        (1_001, 500),
        (1_000, 400),
        (999, 300),
        (998, 200),
        (997, 100),
    ]
    .into_iter()
    .map(|(price, qty)| (Money::from_cents(price), qty))
    .collect()
}

fn asks() -> Vec<(Money, u64)> {
    [
        (1_003, 100),
        (1_004, 200),
        (1_005, 300),
        (1_006, 400),
        (1_007, 500),
    ]
    .into_iter()
    .map(|(price, qty)| (Money::from_cents(price), qty))
    .collect()
}

fn market(visible_depth: bool) -> MarketSnap {
    let (best_bid, best_ask, bids, asks) = if visible_depth {
        (
            Some(Money::from_cents(1_001)),
            Some(Money::from_cents(1_003)),
            bids(),
            asks(),
        )
    } else {
        (None, None, Vec::new(), Vec::new())
    };
    MarketSnap {
        last_price: Money::from_cents(1_002),
        last_close: Money::from_cents(1_000),
        best_bid,
        best_ask,
        bids,
        asks,
    }
}

fn payload(visible_depth: bool, active: bool) -> TickTimeseriesPayload {
    TickTimeseriesPayload {
        markets: [(StockId(0), market(visible_depth))].into_iter().collect(),
        active_daily_candles: if active {
            [(StockId(0), candle())].into_iter().collect()
        } else {
            Default::default()
        },
        ..TickTimeseriesPayload::default()
    }
}

fn frame(
    tick: u64,
    seq_from: u64,
    events: Vec<Event>,
    timeseries_payload: TickTimeseriesPayload,
) -> TickFrame {
    let facts: Vec<EventFact> = events
        .into_iter()
        .enumerate()
        .map(|(index, event)| EventFact {
            key: EventStableKey::for_event(&event, index as u64),
            event,
        })
        .collect();
    let seq_to = seq_from + facts.len() as u64;
    TickFrame {
        tick,
        facts,
        timeseries_payload,
        seq_from,
        seq_to,
    }
}

fn assert_golden(frame: TickFrame, expected: serde_json::Value) {
    frame.validate().unwrap();
    let wire = serde_json::to_value(&frame).unwrap();
    assert_eq!(wire, expected);
    let decoded: TickFrame = serde_json::from_value(wire).unwrap();
    assert_eq!(decoded, frame);
}

fn golden_candle() -> serde_json::Value {
    serde_json::json!({
        "time": 1_893_456_000,
        "open": "1000",
        "high": "1005",
        "low": "997",
        "close": "1002",
        "volume": 1200,
        "trade_stats": { "turnover_cents": "1202400", "trade_count": 9 }
    })
}

fn golden_bids() -> serde_json::Value {
    serde_json::json!([
        ["1001", 500],
        ["1000", 400],
        ["999", 300],
        ["998", 200],
        ["997", 100]
    ])
}

fn golden_asks() -> serde_json::Value {
    serde_json::json!([
        ["1003", 100],
        ["1004", 200],
        ["1005", 300],
        ["1006", 400],
        ["1007", 500]
    ])
}

fn golden_market(visible_depth: bool) -> serde_json::Value {
    if visible_depth {
        serde_json::json!({
            "last_price": "1002",
            "last_close": "1000",
            "best_bid": "1001",
            "best_ask": "1003",
            "bids": golden_bids(),
            "asks": golden_asks()
        })
    } else {
        serde_json::json!({
            "last_price": "1002",
            "last_close": "1000",
            "best_bid": null,
            "best_ask": null,
            "bids": [],
            "asks": []
        })
    }
}

fn golden_payload(visible_depth: bool, active: bool) -> serde_json::Value {
    serde_json::json!({
        "markets": { "0": golden_market(visible_depth) },
        "active_daily_candles": if active {
            serde_json::json!({ "0": golden_candle() })
        } else {
            serde_json::json!({})
        },
        "closed_daily_candles": {},
        "auction_points": {},
        "continuous_points": {}
    })
}

fn golden_envelope(
    tick: u64,
    seq_from: u64,
    seq_to: u64,
    facts: serde_json::Value,
    timeseries_payload: serde_json::Value,
) -> serde_json::Value {
    serde_json::json!({
        "tick": tick,
        "facts": facts,
        "timeseries_payload": timeseries_payload,
        "seq_from": seq_from,
        "seq_to": seq_to
    })
}

#[test]
fn auction_tick_frame_serde_json_matches_golden() {
    let event = Event::AuctionTick {
        seq: 11,
        tick: 2,
        phase: TradingPhase::CallAuction,
        code: StockId(0),
        indicative_price: Some(Money::from_cents(1_002)),
        matched_volume: 1_200,
        imbalance: 300,
    };
    let mut timeseries_payload = payload(false, true);
    timeseries_payload.auction_points.insert(
        StockId(0),
        vec![AuctionPoint {
            key: EventStableKey::for_event(&event, 0),
            tick: 2,
            kind: AuctionPointKind::Indication,
            phase: TradingPhase::CallAuction,
            indicative_price: Some(Money::from_cents(1_002)),
            matched_volume: 1_200,
            imbalance: Some(300),
        }],
    );
    let frame = frame(2, 10, vec![event], timeseries_payload);
    let mut expected_payload = golden_payload(false, true);
    expected_payload["auction_points"] = serde_json::json!({
        "0": [{
            "key": {
                "phase_rank": 4,
                "entity": { "Stock": 0 },
                "source": "PriceTick",
                "local_event_index": 0
            },
            "tick": 2,
            "kind": "Indication",
            "phase": "CallAuction",
            "indicative_price": "1002",
            "matched_volume": 1200,
            "imbalance": 300
        }]
    });
    assert_golden(
        frame,
        golden_envelope(
            2,
            10,
            11,
            serde_json::json!([{
                "key": {
                    "phase_rank": 4,
                    "entity": { "Stock": 0 },
                    "source": "PriceTick",
                    "local_event_index": 0
                },
                "event": {
                    "AuctionTick": {
                        "seq": 11,
                        "tick": 2,
                        "phase": "CallAuction",
                        "code": 0,
                        "indicative_price": "1002",
                        "matched_volume": 1200,
                        "imbalance": 300
                    }
                }
            }]),
            expected_payload,
        ),
    );
}

#[test]
fn pre_open_tick_frame_serde_json_matches_golden() {
    let frame = frame(3, 10, Vec::new(), payload(true, true));
    assert_golden(
        frame,
        golden_envelope(3, 10, 10, serde_json::json!([]), golden_payload(true, true)),
    );
}

#[test]
fn day_end_tick_frame_serde_json_matches_golden() {
    let event = Event::DayBoundary {
        seq: 11,
        day: 3,
        closed_daily_candles: [(StockId(0), candle())].into_iter().collect(),
    };
    let mut timeseries_payload = payload(true, false);
    timeseries_payload.closed_daily_candles = [(StockId(0), candle())].into_iter().collect();
    let frame = frame(8, 10, vec![event], timeseries_payload);
    let mut expected_payload = golden_payload(true, false);
    expected_payload["closed_daily_candles"] = serde_json::json!({ "0": golden_candle() });
    assert_golden(
        frame,
        golden_envelope(
            8,
            10,
            11,
            serde_json::json!([{
                "key": {
                    "phase_rank": 5,
                    "entity": "Session",
                    "source": "DayEnd",
                    "local_event_index": 0
                },
                "event": {
                    "DayBoundary": {
                        "seq": 11,
                        "day": 3,
                        "closed_daily_candles": { "0": golden_candle() }
                    }
                }
            }]),
            expected_payload,
        ),
    );
}

#[test]
fn continuous_tick_frame_serde_json_matches_golden() {
    let event = Event::PriceTick {
        seq: 11,
        tick: 7,
        code: StockId(0),
        last_price: Money::from_cents(1_002),
        daily_candle: candle(),
        bids: bids(),
        asks: asks(),
    };
    let mut timeseries_payload = payload(true, true);
    timeseries_payload.continuous_points.insert(
        StockId(0),
        ContinuousPoint {
            tick: 7,
            phase: TradingPhase::Continuous,
            last_price: Money::from_cents(1_002),
            cumulative_volume: 1_200,
            bids: bids(),
            asks: asks(),
            iopv: None,
            etf_issued_shares: None,
        },
    );
    let frame = frame(7, 10, vec![event], timeseries_payload);
    let mut expected_payload = golden_payload(true, true);
    expected_payload["continuous_points"] = serde_json::json!({
        "0": {
            "tick": 7,
            "phase": "Continuous",
            "last_price": "1002",
            "cumulative_volume": 1200,
            "bids": golden_bids(),
            "asks": golden_asks()
        }
    });
    assert_golden(
        frame,
        golden_envelope(
            7,
            10,
            11,
            serde_json::json!([{
                "key": {
                    "phase_rank": 4,
                    "entity": { "Stock": 0 },
                    "source": "PriceTick",
                    "local_event_index": 0
                },
                "event": {
                    "PriceTick": {
                        "seq": 11,
                        "tick": 7,
                        "code": 0,
                        "last_price": "1002",
                        "daily_candle": golden_candle(),
                        "bids": golden_bids(),
                        "asks": golden_asks()
                    }
                }
            }]),
            expected_payload,
        ),
    );
}
