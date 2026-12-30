//! 本地席位的近期交割查询。只在日结和恢复基线时借用已提交帧，盘口与逐笔事件均不另存。

use super::{CivilUpdate, ProtocolSession, TickFrame};
use crate::session::PersonalTradeConfirmation;
use crate::{AccountId, Event, Side};
use std::collections::BTreeMap;
use std::iter::Peekable;

/// 本地席位的展示窗口。较早的交割单仍可通过历史分页读取。
pub const RECENT_PLAYER_TRADES_LIMIT: usize = 200;

/// 原始成交所属的交易日（从 0 开始）和全局 tick。同一笔买卖腿共享成交 seq。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NativeTradeTime {
    pub seq: u64,
    pub day: u32,
    pub tick: u64,
}

/// 日终存档没有逐笔时间，读档后旧交割的 timing 保留为 None。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeTrade {
    pub confirmation: PersonalTradeConfirmation,
    pub timing: Option<NativeTradeTime>,
}

/// 每局只保存本席已结算的回执时间。替换权威会话时必须一并重置。
#[derive(Clone, Default)]
pub struct PlayerTradeTimes(BTreeMap<u64, NativeTradeTime>);

fn recent(session: &ProtocolSession) -> impl Iterator<Item = &PersonalTradeConfirmation> {
    session
        .game()
        .state
        .personal_trade_confirmations
        .get(&AccountId(0))
        .into_iter()
        .flat_map(|history| history.iter_rev())
        .take(RECENT_PLAYER_TRADES_LIMIT)
}

impl PlayerTradeTimes {
    /// 日结提交后、释放当日逐笔帧前调用。未成交的交易日和休市日均无分配。
    pub fn record_day(&mut self, session: &ProtocolSession, update: &CivilUpdate) {
        let Some(day) = update.refresh.snapshot.day.checked_sub(1) else {
            return;
        };
        let mut frames = update.refresh.intraday.iter().rev().peekable();
        for row in recent(session).take_while(|row| row.civil_date == update.boundary.settled_date)
        {
            if let Some(time) = locate(row, day, &mut frames) {
                self.0.insert(row.receipt_id, time);
                if self.0.len() > RECENT_PLAYER_TRADES_LIMIT {
                    self.0.pop_first();
                }
            }
        }
    }

    /// 与基线在同一权威时点读取，按 receipt_id 降序。盘中直接借用未压缩原帧。
    pub fn capture(&self, session: &ProtocolSession) -> Vec<NativeTrade> {
        let mut frames = session
            .state
            .intraday
            .iter_rev()
            .map(AsRef::as_ref)
            .peekable();
        // 最后一拍已安装收盘时 day 已前进，civil_date 要等自然日日结成功后才会改变。
        let closed = session.state.intraday.last().is_some_and(|frame| {
            frame
                .events()
                .any(|event| matches!(event, Event::DayBoundary { .. }))
        });
        let day = session.day().checked_sub(u32::from(closed));
        recent(session)
            .map(|row| NativeTrade {
                confirmation: row.clone(),
                timing: if row.civil_date == session.civil_date() {
                    day.and_then(|day| locate(row, day, &mut frames))
                } else {
                    self.0.get(&row.receipt_id).copied()
                },
            })
            .collect()
    }
}

/// 回执和帧都由新到旧遍历，每帧至多跨过一次。runtime 回执按 trade_seq × 2 + leg 编号。
/// 对照真实 Trade 及对应买卖腿，不能仅按价量关联，也不能将旧管线的其他编号推作成交时间。
fn locate<'a>(
    row: &PersonalTradeConfirmation,
    day: u32,
    frames: &mut Peekable<impl Iterator<Item = &'a TickFrame>>,
) -> Option<NativeTradeTime> {
    let seq = row.receipt_id / 2;
    while frames.next_if(|frame| seq <= frame.seq_from).is_some() {}
    let frame = *frames.peek()?;
    let index = usize::try_from(seq - frame.seq_from - 1).ok()?;
    let fact = frame.facts.get(index)?;
    // validate_sequence 也接受帧内无序的完整事实集。
    let event = if fact.event.seq() == seq {
        &fact.event
    } else {
        frame.events().find(|event| event.seq() == seq)?
    };
    let Event::Trade {
        code,
        price,
        qty,
        maker,
        taker,
        ..
    } = event
    else {
        return None;
    };
    let owner = match (row.side, row.receipt_id % 2) {
        (Side::Sell, 0) => maker,
        (Side::Buy, 1) => taker,
        _ => return None,
    };
    (*owner == AccountId(0)
        && *code == row.stock
        && price.cents() == row.price_cents
        && *qty == row.quantity_shares)
        .then_some(NativeTradeTime {
            seq,
            day,
            tick: frame.tick,
        })
}
