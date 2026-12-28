"""按个人报价伪随机流定位真实被动买入现场，仅供离线复盘同版本同种子。"""

import os
from pathlib import Path

import gdb


src = Path("packages/engine/src/strategy/zi_noise.rs")
(line,) = (i for i, text in enumerate(src.read_text(encoding="utf-8").splitlines(), 1)
           if text.strip() == "if price < stock.effective_lower_limit()")
target = int(os.environ["DISPERSION"])


class Passive(gdb.Breakpoint):
    found = False

    def stop(self):
        if int(gdb.parse_and_eval("ctx.dispersion_seed")) != target:
            return False
        for expr in ("ctx", "anchor", "last", "ticks", "tier", "spread_u", "sentiment",
                     "price", "stock.best_bid", "stock.best_ask", "stock.daily_lower_limit",
                     "own.cash", "decision.desired_delta_shares"):
            gdb.write(f"FUNNEL {expr} {gdb.parse_and_eval(expr)}\n")
        self.found = True
        return True


gdb.execute("set pagination off")
gdb.execute("set print thread-events off")
gdb.execute("set disable-randomization off")
stop = Passive(f"{src}:{line}", internal=True)
gdb.execute("run")
if not stop.found:
    raise gdb.GdbError(f"未命中 dispersion_seed={target}，请核对版本和样本")
gdb.execute("bt 4")
