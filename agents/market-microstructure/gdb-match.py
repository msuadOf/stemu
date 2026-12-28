"""在仓库根目录用 gdb -x 加载，读取连续竞价的局部变量，不修改被调试进程。"""

from pathlib import Path

import gdb


desk = Path("packages/engine/src/runtime/desk.rs")
lines = desk.read_text(encoding="utf-8").splitlines()
seen = set()


def read(expr):
    return gdb.parse_and_eval(expr)


class Match(gdb.Breakpoint):
    def __init__(self, statement, filling):
        # 允许前文增加行，语句改名或重复时显式中断。
        (line,) = (i for i, text in enumerate(lines, 1) if text.strip() == statement)
        super().__init__(f"{desk}:{line}", internal=True)
        self.filling = filling

    def stop(self):
        # 交易阶段取自 place 的实际局部变量，避免按函数名或 tick 边界推断。
        phase = str(gdb.selected_frame().older().read_var("phase"))
        if phase.endswith("::PreOpen"):
            return False
        if not phase.endswith("::Continuous"):
            raise gdb.GdbError(f"无法确认连续竞价，phase={phase}")
        if not self.filling and bool(read("crossed")):
            return False
        side = str(read("order.side")).split("::")[-1]
        price, best = int(read("order.price")), int(read("best"))
        if side not in ("Buy", "Sell") or self.filling != (
            price >= best if side == "Buy" else price <= best
        ):
            raise gdb.GdbError(f"撮合方向或穿价状态不符，{side=} {price=} {best=}")
        kind = side.upper() if self.filling else "WAIT"
        if kind in seen:
            return False
        qty = int(read("order.qty"))
        detail = ""
        if self.filling:
            fill = int(read("fill_qty"))
            if int(read("maker.price")) != best or not 0 < fill == min(qty, int(read("maker.qty"))):
                raise gdb.GdbError("档首价格或数量与拟结算值不符")
            detail = f" resting={read('maker.order_ref')} fill={fill}"
        gdb.write(
            f"MATCH {kind} tick={read('_tick')} incoming={read('order.order_ref')} "
            f"side={side} limit={price} remaining={qty} best={best}{detail}\n"
        )
        gdb.flush()
        seen.add(kind)
        return len(seen) == 3


gdb.execute("set pagination off")
gdb.execute("set print thread-events off")
gdb.execute("set disable-randomization off")
Match("if !crossed {", False)
Match("let maker_price = maker.price;", True)
gdb.execute("run")
if len(seen) != 3:
    raise gdb.GdbError(f"未观察到全部三种现场，已看到 {seen}")
