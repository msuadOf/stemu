"""复用 R29 分量诊断，和 R30 的趋势、估值插桩共处一个函数。"""

from pathlib import Path

patch = Path(__file__).resolve().parents[2] / "r29/plans/detail.patch"
path = Path("packages/engine/src/session/decision_chain/roots.rs")
source = path.read_text()
pieces = patch.read_text().split("\n@@ ")[1:]
for piece, anchor in zip(
    pieces,
    [
        "let assessment = blend_candidate(&effective_weights, &signals);",
        "let five_day_bp = ratio_to_bp(path.five_day.return_ratio);",
    ],
    strict=True,
):
    lines = [s[1:] for s in piece.splitlines() if s.startswith("+")]
    if not lines or source.count(anchor) != 1 or lines[1] in source:
        raise ValueError(f"R29 插入位置不唯一 {anchor}")
    source = source.replace(anchor, anchor + "\n" + "\n".join(lines))
path.write_text(source)
