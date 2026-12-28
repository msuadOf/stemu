//! 验证真实成交后机构个人经历随存档往返，使用与日线实验相同的市场。
#[path = "../../../market-emergence/setup.rs"]
mod setup;
use engine::GameSession;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let seed = std::env::args().nth(1).ok_or("缺 seed")?.parse::<u64>()?;
    let mut setup = setup::setup(false, 1);
    let mode = std::env::args().nth(2).ok_or("缺市场模式")?;
    match mode.as_str() {
        "market" => {}
        "institution" => {
            setup.npcs.retail_count = 0;
            setup.npcs.hot_count = 0;
        }
        _ => return Err("未知市场模式".into()),
    }
    let ticks = std::env::args().nth(3).ok_or("缺拍数")?.parse::<u64>()?;
    let mut session = GameSession::new(setup, seed)?;
    while session.day()
        == session
            .civil_clock()
            .completed_trading_sessions_expected()?
    {
        session.end_civil_day()?;
    }
    for _ in 0..ticks {
        session.step()?;
    }
    let saved = session.save()?;
    let mut restored = GameSession::restore(&saved).map_err(|e| format!("restore: {e:?}"))?;
    let roundtrip = restored.save()?;
    let mut bought = 0;
    let mut paid = 0;
    for (owner, book) in &saved.belief_books {
        if book.institution_policy().is_none() {
            continue;
        }
        let experience = book.experience();
        assert_eq!(experience, roundtrip.belief_books[owner].experience());
        bought += experience
            .stocks
            .values()
            .filter(|stock| stock.last_buy_order_id.is_some())
            .count();
        paid += experience
            .feedback
            .stocks
            .values()
            .filter(|epoch| {
                epoch
                    .institutional_fees_paid
                    .is_some_and(|fees| fees.cents() > 0)
            })
            .count();
    }
    assert!(bought > 0 && paid > 0);
    println!("{seed},{bought},{paid}");
    while restored.day()
        == restored
            .civil_clock()
            .completed_trading_sessions_expected()?
    {
        restored.end_civil_day()?;
    }
    restored.step()?;
    Ok(())
}
