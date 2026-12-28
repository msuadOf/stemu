use super::{AccountId, Money, Side};

/// D5 attention：desk 簿镜像的单股条目（瞬态——install 段刷新）。
#[derive(Clone, Debug, Default)]
pub struct DeskBookMirror {
    /// 在途单事实（owner/方向/价/余量/desk 序号/累计成交额/累计成交量
    /// ——Sol 五审件 1：真实成交量贯穿，价优下不可由成交额反推）。
    pub orders: Vec<(AccountId, Side, Money, u64, u64, i64, u64)>,
    /// 最新价（desk 广播）。
    pub last_price: Money,
    /// 收盘竞价公开截点（老单 serial<截点公开；连续段=0）。
    pub public_cutoff_serial: u64,
    /// desk 序号游标（真实 next_serial——空簿也保留已耗序号；Sol 四轮
    /// 修复：save 的 book_next_sequences 权威源，不再从存活单重算）。
    pub next_serial: u64,
}
