"""合并两份只增加日志的委托诊断，并采集 600101 进入交易部时的真实盘口。"""

import re
import sys
import subprocess
from pathlib import Path
from collections import defaultdict


def once(s, old, addition):
    if s.count(old) != 1:
        raise ValueError(f"未能唯一定位原分支 {old}")
    return s.replace(old, old + addition)


def merge(source, *pieces):
    # 相同原始行号的插桩顺序稳定，不用行号偏移去猜第二份补丁的位置。
    lines = source.splitlines(keepends=True)
    arrives = defaultdict(list)
    for patch in pieces:
        i = None
        for line in patch.splitlines(keepends=True):
            match = re.match(r"^@@ -(\d+),\d+ \+\d+,\d+ @@", line)
            if match:
                i = int(match[1]) - 1
            elif i is not None:
                if line.startswith("+"):
                    arrives[i].append(line[1:])
                elif line.startswith(" ") and lines[i] == line[1:]:
                    i += 1
                else:
                    raise ValueError(f"诊断改动覆盖了原有分支 {line}")
    if not arrives or min(arrives) < 0 or max(arrives) > len(lines):
        raise ValueError("没有找到合规的诊断插入位置")
    return "".join("".join(arrives[i]) + line for i, line in enumerate(lines + [""]))


def install(folder):
    path = Path("packages/engine/src/runtime/group/plan_execution.rs")
    pieces = []
    h = Path(__file__).resolve().parents[1]
    for f in (h.parent / "r29/plans/plan.patch", folder / "trace.patch"):
        part = f.read_text().split(f"+++ b/{path}\n")[1].split("diff --git ")[0]
        pieces.append(part)
        subprocess.run(["git", "apply", f"--exclude={path}", str(f)], check=True)
    path.write_text(merge(path.read_text(), *pieces))
    for name in ("trend", "value", "matched"):
        subprocess.run(["git", "apply", str(folder / (name + ".patch"))], check=True)

    path = Path("packages/engine/src/runtime/desk.rs")
    s = once(
        path.read_text(),
        "let is_market = matches!(rp, RoutedPrice::Market);",
        """
        if self.setup.stock == 3 && crate::strategy::r30_quotes() {
            eprintln!("N30,{tick},{},{phase:?},{rp:?},{side:?},{qty},{},{}",
                super::group::desk_order_id(self.setup.stock, self.next_serial),
                self.bids.keys().next_back().copied().unwrap_or(0),
                self.asks.keys().next().copied().unwrap_or(0));
        }""",
    )
    s = once(
        s,
        "let order_ref = (self.setup.stock, self.next_serial);",
        """
        if self.setup.stock == 3 && crate::strategy::r30_quotes() {
            eprintln!("K30,{},{price},{down},{up}", super::group::desk_order_id(order_ref.0, order_ref.1));
        }""",
    )
    s = once(
        s,
        "let order = (self.setup.stock, self.next_serial);",
        """
        if self.setup.stock == 3 && crate::strategy::r30_quotes() {
            eprintln!("J30,{},{kind:?}", super::group::desk_order_id(order.0, order.1));
        }""",
    )
    path.write_text(s)
    path = Path("agents/market-flow/choice/r20/probe/origin.rs")
    path.write_text(
        once(
            path.read_text(),
            '.expect("读取逐拍委托和成交失败")\n        {',
            """
            if std::env::var("R30_DETAIL").as_deref() == Ok("1") && matches!(
                &fact.kind,
                F::Submitted(engine::diagnostics::causal::OrderOrigin { code: engine::StockId(3), .. })
                | F::Terminated { code: engine::StockId(3), .. }
                | F::Execution { code: engine::StockId(3), .. }
            ) {
                writeln!(out, "F30,{day},{tick},{}", serde_json::to_string(&fact.kind).expect("逐笔序列化")).unwrap();
            }""",
        )
    )


if __name__ == "__main__":
    install(Path(sys.argv[1]))
