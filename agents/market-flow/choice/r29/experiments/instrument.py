"""对 main 和 R28 B 的相同做 T 分支插桩，不重抽 RNG 或更改交易判断。"""

from pathlib import Path


def replace(s, before, after):
    if s.count(before) != 1:
        raise ValueError(f"分支定位不唯一 {before}")
    return s.replace(before, after)


def trace(source):
    start = source.index("    fn emit_institution_intraday_t0_ops(")
    end = source.index("        Ok(ops)", start)
    s = source[start:end]
    s = replace(
        s,
        "let observation_price = view.observation_price();",
        """let observation_price = view.observation_price();
            let enabled = std::env::var_os("R29_TRACE").as_deref() == Some(std::ffi::OsStr::new("1"));
            let mut flags = 0u8;
            let mut dev = 0i64;
            let mut vel = 0i64;
            let mut reference = 0i64;
            macro_rules! reason {
                ($why:expr, $qty:expr) => {
                    if enabled {
                        eprintln!("T29,{tick},{stock_idx},{},{:?},{},{flags},{dev},{vel},{observation_price},{reference},{},{},{},{},{remaining_cash},{}",
                            account_id.0, belief.profile(), $why, view.best_bid.unwrap_or(0), view.best_ask.unwrap_or(0),
                            view.daily_lower_limit, view.daily_active_trade_count, $qty);
                    }
                };
            }""",
    )
    for fragment, reason in [
        (
            "if held < lot || observation_price <= 0 || view.last_close <= 0 {",
            'if held < lot {"shares"} else {"invalid"}',
        ),
        ("if !self.stock_is_open(stock_idx as StockIdx)? {", '"closed"'),
        (
            ".is_some_and(|ticket| ticket.order_id.is_none())\n            {",
            'if new_plan_stocks.contains(&(stock_idx as StockIdx)) {"plan_op"} else {"pending_plan"}',
        ),
    ]:
        s = replace(
            s, fragment, fragment + "\n                reason!(" + reason + ",0);"
        )
    effective = (
        "adverse" if "let mut adverse =" in s else "behavior.adverse_selection_pause"
    )
    s = replace(
        s,
        "let sellable = acct.sellable(stock_idx as StockIdx);",
        """let sellable = acct.sellable(stock_idx as StockIdx);
            flags = u8::from(paused.is_some()) | (u8::from(urgent_side == Some(Side::Sell)) << 1)
                | (u8::from(behavior.risk_pressure_pause == Some(true)) << 2)
                | (u8::from(EFFECTIVE) << 3)
                | (u8::from(acct.foreign_active[stock_idx] != 0) << 4)
                | (u8::from(behavior.adverse_selection_pause) << 5);
            dev = dev_bp;
            vel = vel_bp;
            reference = anchor;
            let pause_reason = if flags & 1 != 0 {"plan_pause"} else if flags & 2 != 0 {"urgent_sell"}
                else if flags & 4 != 0 {"risk"} else {"adverse"};""".replace(
            "EFFECTIVE", effective
        ),
    )

    def insert(fragment, reason, qty="0"):
        nonlocal s
        s = replace(
            s,
            fragment,
            fragment + "\n                    reason!(" + reason + "," + qty + ");",
        )

    insert("if sellable >= lot && (dev_bp >= 40 || vel_bp >= 35) {", '"sell_branch"')
    insert("if buy_paused {", "pause_reason")
    part = s.index("if buy_paused {")
    left, s = s[:part], s[part:]
    for frag, reason in [
        (
            "(0.92 * seal_ratio.sqrt()).clamp(0.0, 0.96)\n                {",
            '"seal_risk"',
        ),
        ("if ask < buy_floor || ask > view.max_buy_price {", '"buy_range"'),
        (
            "} else if sealed_down {",
            'if vel_bp <= -35 || dev_bp <= -120 || (executable_edge && dev_bp <= -40) {"decline_cross"} else {"cross_threshold"}',
        ),
        ("let Some(price) = passive_bid(offset) else {", '"dip_price"'),
        ("if !compatible(Side::Buy, price) {", '"dip_self"'),
        (
            "passive_bid(bid_offset).filter(|bid| own_ask.is_none_or(|ask| *bid < ask))\n                    else {",
            'if passive_bid(bid_offset).is_none() {"narrow_price"} else {"own_ask"}',
        ),
        ("if !compatible(Side::Buy, bid_p) {", '"narrow_self"'),
    ]:
        insert(frag, reason)
    insert(
        "let qty = ((raw_qty.clamp(lot, 40_000).min(max_affordable)) / lot) * lot;",
        'if qty == 0 {"dip_budget"} else {"dip"}',
        "qty",
    )
    s = replace(
        s,
        "let bq = ",
        """reason!(if max_aff == 0 {"narrow_budget"} else {"narrow"},small_qty.min(max_aff));
                    let bq = """,
    )
    s = replace(
        s,
        """                }
            }
        }
""",
        """                } else {
                    reason!(if buy_paused {pause_reason} else if remaining_cash <= 0 {"cash"} else {"small"},0);
                }
            } else {
                reason!(if remaining_cash <= 0 {"cash"} else if sealed_down {"floor_signal"}
                    else if sealed_up {"ceiling"} else {"narrow_wait"},0);
            }
        }
""",
    )
    return source[:start] + left + s + source[end:]


if __name__ == "__main__":
    path = Path("packages/engine/src/runtime/group.rs")
    rnd = path.with_suffix("") / "round.rs"
    new = trace(path.read_text())
    new_round = replace(
        rnd.read_text(),
        "due_npcs += 1;\n                            pending_next_due.push((local, prev_due));",
        """if chain_local && std::env::var_os("R29_TRACE").as_deref() == Some(std::ffi::OsStr::new("1")) {
                                let owner = self.root_projection.as_ref().expect("缺机构名册").account_ids[self.roster_offset + local as usize];
                                eprintln!("U29,{tick},{},{},{}",owner.0,u8::from(observes),profiles[local as usize].next_due);
                            }
                            due_npcs += 1;
                            pending_next_due.push((local, prev_due));""",
    )
    path.write_text(new)
    rnd.write_text(new_round)
