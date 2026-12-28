//! 原生调试宿主，显式指定输出后才启动模拟。
#[path = "../../../agents/market-emergence/setup.rs"]
mod setup;
use engine::{diagnostics::causal::CausalFactKind as Kind, Event, GameSession, Market, Money};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    io::{self, Write},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
struct Options {
    seed: u64,
    days: u32,
    output: String,
    filter: Option<String>,
    ticks_per_minute: u64,
}

fn parse(args: &[&str]) -> Result<Options> {
    if !(3..=5).contains(&args.len()) || args[2].is_empty() {
        return Err(
            "用法：intraday_trace SEED 交易日数 新文件路径或- [股票代码或all] [每分钟拍数1、6或60]"
                .into(),
        );
    }
    let days = args[1].parse()?;
    if days == 0 {
        return Err("交易日数必须大于零".into());
    }
    let filter = args.get(3).filter(|s| **s != "all").map(|s| s.to_string());
    let ticks_per_minute = match args.get(4).copied() {
        None | Some("1") => 1,
        Some("6") => 6,
        Some("60") => 60,
        _ => return Err("每分钟拍数必须为1、6或60".into()),
    };
    if let Some(s) = &filter {
        if !setup::setup(false, ticks_per_minute)
            .stocks
            .iter()
            .any(|spec| spec.code.0 == *s)
        {
            return Err(format!("实验配置中没有股票 {s}").into());
        }
    }
    Ok(Options {
        seed: args[0].parse()?,
        days,
        output: args[2].into(),
        filter,
        ticks_per_minute,
    })
}

fn line(out: &mut impl Write, value: &Value) -> Result<()> {
    serde_json::to_writer(&mut *out, value)?;
    out.write_all(b"\n")?;
    Ok(())
}

fn depth(levels: &[(Money, u64)]) -> Vec<(i64, u64)> {
    levels.iter().map(|(p, q)| (p.cents(), *q)).collect()
}

fn run(options: Options, out: &mut impl Write) -> Result<()> {
    let Options {
        seed,
        days,
        filter,
        ticks_per_minute,
        ..
    } = options;
    let setup = setup::setup(false, ticks_per_minute);
    let codes: Vec<_> = setup
        .stocks
        .iter()
        .filter(|s| filter.as_ref().is_none_or(|f| *f == s.code.0))
        .map(|s| &s.code.0)
        .collect();
    line(
        out,
        &json!({"type":"start","version":1,"seed":seed,"days":days,"codes":codes,"ticks_per_minute":ticks_per_minute}),
    )?;
    out.flush()?;
    let mut session = GameSession::new(setup.clone(), seed)?;
    for _ in 0..days {
        while session.day()
            == session
                .civil_clock()
                .completed_trading_sessions_expected()?
        {
            session.end_civil_day()?;
        }
        let date = session.civil_date().to_string();
        let start = session.runtime_snapshot();
        let mut stocks = BTreeMap::new();
        for spec in &setup.stocks {
            if !codes.contains(&&spec.code.0) {
                continue;
            }
            let id = session
                .stock_id(&spec.code.0)
                .ok_or("实验股票没有 StockId")?;
            let market = Market::new(id, start.markets[&id].last_close, spec.limit_pct, spec.tick)?;
            stocks.insert(
                id,
                (
                    &spec.code.0,
                    market.up_stop()?.cents(),
                    market.down_stop()?.cents(),
                    0u64,
                ),
            );
        }
        for tick in 1..=setup.ticks_per_day {
            let phase = session.phase();
            let offset = session.causal_fact_count();
            let events = session.step()?;
            let mut receipts = BTreeMap::new();
            for event in events {
                if let Event::Trade {
                    code,
                    price,
                    qty,
                    maker,
                    taker,
                    seq,
                } = event
                {
                    receipts
                        .entry(code)
                        .or_insert_with(std::collections::VecDeque::new)
                        .push_back((price.cents(), qty, maker, taker, seq));
                }
            }
            for fact in session.causal_facts_since(offset)? {
                let (id, kind) = match &fact.kind {
                    Kind::Submitted(origin) => (origin.code, "order"),
                    Kind::Terminated { code, .. } => (*code, "cancel"),
                    Kind::Quote(q) => (q.code, "quote"),
                    Kind::Execution { code, .. } => (*code, "trade"),
                    _ => continue,
                };
                let details = if let Kind::Execution {
                    maker,
                    taker,
                    side,
                    qty,
                    price_cents,
                    before,
                    ..
                } = &fact.kind
                {
                    let (price, volume, seller, buyer, seq) = receipts
                        .get_mut(&id)
                        .and_then(|q| q.pop_front())
                        .ok_or_else(|| format!("{date} tick {tick} {id:?} 缺少 Trade"))?;
                    if (price, volume) != (*price_cents, *qty) {
                        return Err(format!(
                            "{date} tick {tick} {id:?} Execution 与 Trade 价量或顺序不一致"
                        )
                        .into());
                    }
                    if let Some(stock) = stocks.get_mut(&id) {
                        stock.3 = stock.3.checked_add(volume).ok_or("日成交量溢出")?;
                    }
                    json!({"side":side,"qty":qty,"price_cents":price_cents,"before":before,"sell_order":maker.0,"buy_order":taker.0,"seller":seller.0,"buyer":buyer.0,"event_seq":seq})
                } else {
                    if !stocks.contains_key(&id) {
                        continue;
                    }
                    json!({"fact":fact})
                };
                if let Some((code, ..)) = stocks.get(&id) {
                    let mut row = json!({"type":kind,"seed":seed,"date":date,"code":code,"tick":tick,"phase":phase,"sequence":fact.sequence});
                    row.as_object_mut()
                        .expect("固定对象")
                        .extend(details.as_object().expect("固定对象").clone());
                    line(out, &row)?;
                }
            }
            if receipts.values().any(|q| !q.is_empty()) {
                return Err(format!("{date} tick {tick} 有 Trade 缺少 Execution").into());
            }
            let day_end = tick == setup.ticks_per_day;
            let snap = if day_end {
                session.snapshot()
            } else {
                session.runtime_snapshot()
            };
            for (id, (code, upper, lower, volume)) in &stocks {
                let m = &snap.markets[id];
                let bar = if day_end {
                    let b = snap.daily_candles[id].last().ok_or("缺少收盘日 K")?;
                    if b.volume != *volume || snap.day != start.day + 1 {
                        return Err(format!("{date} {code} 日结或成交量不符").into());
                    }
                    json!({"open":b.open.cents(),"high":b.high.cents(),"low":b.low.cents(),"close":b.close.cents(),"volume":b.volume})
                } else {
                    Value::Null
                };
                line(
                    out,
                    &json!({"type":"tick","seed":seed,"date":date,"code":code,"tick":tick,"phase":phase,"day_end":day_end,"bar":bar,"bids":depth(&m.bids),"asks":depth(&m.asks),"last_cents":m.last_price.cents(),"upper":upper,"lower":lower}),
                )?;
            }
            out.flush()?;
        }
        session.end_civil_day()?;
    }
    line(out, &json!({"type":"end","seed":seed}))?;
    out.flush()?;
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let opts = parse(&args.iter().map(String::as_str).collect::<Vec<_>>())?;
    let dest = opts.output.clone();
    let writer: Box<dyn Write> = if dest == "-" {
        Box::new(io::stdout().lock())
    } else {
        Box::new(std::fs::File::create_new(&dest).map_err(|e| format!("无法新建 {dest}：{e}"))?)
    };
    run(opts, &mut io::BufWriter::new(writer))
        .map_err(|e| format!("日内诊断 {dest} 失败：{e}").into())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn requires_explicit_output_and_valid_days() {
        assert!(parse(&["42", "1"]).is_err());
        assert!(parse(&["42", "0", "-"]).is_err());
        assert!(parse(&["42", "3", "-", "999999"]).is_err());
        assert!(parse(&["42", "3", "-", "600101"]).is_ok());
    }

    #[test]
    fn flush_failure_stops_immediately() {
        struct Broken;
        impl std::io::Write for Broken {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                Ok(b.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Err(std::io::Error::other("写入失败"))
            }
        }
        assert!(run(parse(&["42", "1", "-"]).unwrap(), &mut Broken)
            .unwrap_err()
            .to_string()
            .contains("写入失败"));
    }
}
