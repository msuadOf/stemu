//! 读取 dump-setup.ts 导出的 setup 变体，逐个用 GameSession::new 创建，并尝试推进若干模拟自然日。
use std::collections::BTreeMap;

fn main() {
    let path = std::env::args().nth(1).expect("用法：company-preset-probe <setups.json> [days]");
    let days: usize = std::env::args().nth(2).map(|v| v.parse().expect("days 必须为整数")).unwrap_or(0);
    let raw = std::fs::read_to_string(&path).expect("读取 setups.json 失败");
    let variants: BTreeMap<String, serde_json::Value> = serde_json::from_str(&raw).expect("解析 setups.json 失败");
    let mut failed = false;
    for (name, value) in variants {
        let ticks_per_day = value["ticks_per_day"].as_u64().expect("setup 缺少 ticks_per_day");
        let setup: engine::SessionSetup = match serde_json::from_value(value) {
            Ok(setup) => setup,
            Err(error) => { println!("{name}: 反序列化失败：{error}"); failed = true; continue; }
        };
        let started = std::time::Instant::now();
        let created = engine::GameSession::new(setup, 42);
        println!("{name}: GameSession::new 用时 {:?}", started.elapsed());
        match created {
            Ok(mut session) => {
                // 与引擎集成测试同款 runtime 驱动：逐 tick 推进并安装行情，每个交易日末执行日结编排（含自然日推进）。
                let mut advanced = 0;
                match engine::runtime::drive::RuntimeDriver::from_session(&mut session) {
                    Err(error) => { println!("{name}: 构造驱动器失败：{error:?}"); failed = true; }
                    Ok(mut driver) => {
                        driver.adopt_session_seq(&session);
                        let mut day = 0;
                        'days: while day < days {
                            // 休市自然日：不推进 tick，只结束该自然日。
                            if let Err(error) = driver.step_frame_equivalent(&mut session) {
                                if format!("{error:?}").contains("休市日不得成交") {
                                    if let Err(error) = session.end_civil_day() { println!("{name}: 休市日结束失败：{error:?}"); failed = true; break 'days; }
                                    continue 'days;
                                }
                                println!("{name}: 第 {} 个交易日首 tick 失败：{error:?}", day + 1); failed = true; break 'days;
                            }
                            let installed = driver.install_market_views(&mut session).and_then(|_| driver.install_candles(&mut session));
                            if let Err(error) = installed { println!("{name}: 第 {} 个交易日安装失败：{error}", day + 1); failed = true; break 'days; }
                            for _ in 1..ticks_per_day {
                                let step = driver.step_frame_equivalent(&mut session).map(|_| ()).map_err(|error| format!("{error:?}"))
                                    .and_then(|_| driver.install_market_views(&mut session))
                                    .and_then(|_| driver.install_candles(&mut session));
                                if let Err(error) = step { println!("{name}: 第 {} 个交易日 tick 失败：{error}", day + 1); failed = true; break 'days; }
                            }
                            if let Err(error) = driver.day_end_with_runtime_market_day(&mut session) { println!("{name}: 第 {} 个交易日日结失败：{error}", day + 1); failed = true; break 'days; }
                            advanced += 1;
                            day += 1;
                        }
                    }
                }
                println!("{name}: 创建成功，推进 {advanced}/{days} 个自然日");
            }
            Err(error) => { println!("{name}: 创建失败：{error:?}"); failed = true; }
        }
    }
    if failed { std::process::exit(1); }
}
