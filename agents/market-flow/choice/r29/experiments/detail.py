"""复核暂停来源和在手股数。只读取本人当前状态，不改变条件分支。"""

from pathlib import Path
from instrument import replace

p = Path("packages/engine/src/session/institutional_behavior.rs")
s = replace(
    p.read_text(),
    "pub(crate) struct InstitutionBehavior {",
    "pub(crate) struct InstitutionBehavior {\n    pub cost_pressure: bool,",
)
p.write_text(
    replace(
        s,
        "Ok(InstitutionBehavior {",
        "Ok(InstitutionBehavior {\n        cost_pressure,",
    )
)
p = Path("packages/engine/src/runtime/group.rs")
s = replace(
    p.read_text(),
    "if held < lot || observation_price <= 0 || view.last_close <= 0 {",
    """if enabled {
                eprintln!("H29,{tick},{stock_idx},{},{held},{},{}", account_id.0,account_held_qty(acct,stock_idx),acct.pending_sell_qty[stock_idx]);
            }
            if held < lot || observation_price <= 0 || view.last_close <= 0 {""",
)
p.write_text(
    replace(
        s,
        "flags = u8::from(paused.is_some())",
        """if enabled {
                eprintln!("F29,{tick},{stock_idx},{},{},{}",account_id.0,
                    u8::from(behavior.cost_pressure),u8::from(belief.institution_account_risk_paused()));
            }
            flags = u8::from(paused.is_some())""",
    )
)
