//! 逐拍比较原始会话与日终 JSON 续跑。第一次不同保留完整输入。
#[path = "../../market-emergence/setup.rs"]
mod setup;
use engine::{decode_save_slot, GameSession, SaveDecodeLimits};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let seed: u64 = std::env::args().nth(1).unwrap().parse()?;
    let days = std::env::args()
        .nth(2)
        .map(|x| x.parse::<u64>())
        .transpose()?
        .unwrap_or(2);
    assert!((2..=25).contains(&days));
    let mut a = GameSession::new(setup::setup(false, 1), seed)?;
    for _ in 0..255 {
        a.step()?;
    }
    let json = serde_json::to_vec(&a.save()?)?;
    let mut b = GameSession::restore(&decode_save_slot(&json, &SaveDecodeLimits::default())?)?;
    assert!(
        json == serde_json::to_vec(&b.save()?)?,
        "恢复后存档字节不同"
    );
    drop(json);
    for t in 256..=days * 255 {
        if (t - 1) % 255 == 0 {
            for s in [&mut a, &mut b] {
                while s.day() == s.civil_clock().completed_trading_sessions_expected()? {
                    s.end_civil_day()?;
                }
            }
        }
        let x = a.step()?;
        let y = b.step()?;
        let (xs, ys) = (format!("{x:?}"), format!("{y:?}"));
        if xs != ys
            || ((t <= 257 || (t <= 510 && t % 30 == 0) || t % 255 == 0)
                && serde_json::to_vec(&a.save()?)? != serde_json::to_vec(&b.save()?)?)
        {
            eprintln!("首次差异 {t} 事件相同 {}", xs == ys);
            for (tag, s, ev) in [("live", &a, x), ("load", &b, y)] {
                std::fs::write(
                    format!("{seed}-{tag}.json"),
                    serde_json::to_vec(&s.save()?)?,
                )?;
                std::fs::write(format!("{seed}-{tag}.events"), format!("{ev:#?}"))?;
            }
            return Err("续跑出现分歧".into());
        }
    }
    Ok(())
}
