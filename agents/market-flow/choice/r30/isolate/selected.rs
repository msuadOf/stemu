// 研究探针只重评同一时刻的同一张真实委托。其他账户和时点完全按主线处理。
pub(super) fn selected(tick: u64, id: u64) -> bool {
    static OBSERVATION: std::sync::OnceLock<Option<(u64, u64)>> = std::sync::OnceLock::new();
    let selected = OBSERVATION.get_or_init(|| {
        assert!(!enabled(), "单次复核不能与全局子单实验同开");
        let key = std::env::var("R30_REPLAY").expect("单次复核缺少观察参数");
        if key == "off" {
            return None;
        }
        let (t, k) = key.split_once(',').expect("需要全局拍号与完整订单号");
        Some((t.parse().expect("全局拍号非法"), k.parse().expect("订单号非法")))
    });
    *selected == Some((tick, id))
}
