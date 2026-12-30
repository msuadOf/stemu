//! 无窗口运行真实 Desktop actor 的命令与步进路径。
//! `cargo run -p stock-market-game --features host-parity --example production_actor_performance -- <workload.json> <steps>`
//! 批 9 A9：RAYON_NUM_THREADS 用法退役——引擎线程数内部决定，CPU 约束走 OS 级（cgroup/taskset）。

use engine::{calendar::CivilDate, Intent, SessionSetup, Side};
use serde::Deserialize;
use std::{env, fs, process, time::Instant};
use stock_market_game_lib::actor::SessionManager;

#[derive(Deserialize)]
struct Workload {
    setup: SessionSetup,
    seed: u64,
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args = env::args().skip(1).collect::<Vec<_>>();
    let [input, steps] = args.as_slice() else {
        return Err("usage: production_actor_performance <workload.json> <steps>".into());
    };
    let steps = steps.parse::<u64>()?;
    if steps == 0 {
        return Err("steps must be positive".into());
    }
    let mut workload: Workload = serde_json::from_slice(&fs::read(input)?)?;
    // 从交易日开局，确保每次单步都经过 actor 的市场推进路径。
    workload.setup.start_date = CivilDate::from_iso("2030-01-02")?;
    let first_stock = workload
        .setup
        .stocks
        .first()
        .ok_or("workload has no stock")?;
    // StockId 按代码排序分配。输入第一只股票在目录中的序号可能不为 0。
    let code = workload
        .setup
        .stock_catalog()?
        .id(&first_stock.code.0)
        .ok_or("首只股票未进入 SessionSetup 目录")?;
    let price = first_stock.initial_price;
    let configured_npc_accounts = u64::from(workload.setup.npcs.retail_count)
        + u64::from(workload.setup.npcs.inst_count)
        + u64::from(workload.setup.npcs.hot_count);
    let app = tauri::test::mock_app();
    let manager = SessionManager::default();
    let session_id = manager
        .new_session(
            workload.setup,
            workload.seed,
            stock_market_game_lib::TauriEventSink::new(app.handle().clone()),
        )
        .await?;
    let handles = manager.lookup(&session_id).await.ok_or("actor is absent")?;
    let start = Instant::now();
    for _ in 0..steps {
        handles
            .enqueue(
                1,
                Intent::PlaceLimit {
                    code,
                    side: Side::Buy,
                    price: engine::LimitPrice::Fixed(price),
                    qty: 100,
                },
            )
            .await?;
        handles.step(1).await?;
    }
    let elapsed = start.elapsed();
    handles.shutdown().await?;
    println!(
        "{}",
        serde_json::json!({
            "steps": steps,
            "step_wall_ns": elapsed.as_nanos().to_string(),
            "configured_npc_accounts": configured_npc_accounts,
            "player_requests": steps,
        })
    );
    Ok(())
}

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("desktop actor performance failed: {error}");
        process::exit(2);
    }
}
