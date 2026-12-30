"""从两版实际委托和成交生成同日对照，保留父组身份。"""

import json
import sys
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from r32.lab.view import load, cards  # noqa: E402

NAMES = {
    "keep": "保留原意",
    "keep_review": "保留原意并复核旧单",
    "combo": "保留原意并放宽预算",
    "ext_book": "扣除本人买量",
    "ext_exit": "扣除本人买量并复核退出",
    "exit_noval": "允许无估值减仓",
    "exit_fixed": "按股减仓并复核旧计划",
    "trim_step": "仅改减仓步幅",
}
CASES = [
    (
        "ext_exit",
        316,
        2004,
        13,
        "002156",
        48,
        "游资 · 三户同时撤空买一",
        "526、528、530 户第 28 拍在同价自救。右侧第 48 拍同时撤回 16,600、54,400、61,900 股，买一消失。左侧 112 户卖出 1,200 股，由 526 户承接。",
        "ext_book",
    ),
    (
        "keep_review",
        316,
        13,
        1,
        "600610",
        129,
        "散户 · 第一次分叉",
        "第 103 拍前两组 3,850 条委托流水一致。445 户否决加仓 8,800 股。右侧同拍撤掉第 92 拍的 600 股旧买，左侧旧买在第 129 拍被 525 户卖中。",
        "keep",
    ),
    (
        "keep_review",
        316,
        503,
        1,
        "600610",
        141,
        "散户 · 旧单两次被否决",
        "2 户第 73 拍挂买 300 股。左侧第 86、139 拍否决加仓，旧单在第 141 拍仍以 203.04 元成交。右侧第一次否决就撤回。其他股票更早已经分叉。",
        "keep",
    ),
    (
        "exit_fixed",
        316,
        7,
        1,
        "600101",
        26,
        "机构 · 转为看好后撤停",
        "左侧 523 户已达买阈，仍报卖 6,700 股，主动成交 2,400 股。右侧第 24 拍撤停其计划。512 户第 19 拍也撤回 1,200 股，左侧旧单本拍成交。",
        "exit_noval",
    ),
    (
        "trim_step",
        316,
        7,
        1,
        "300260",
        16,
        "机构 · 减仓目标与实成",
        "503 户首拍持有 196,585 股，综合分 −7,915，个人步幅 1,076 bp。左侧计划全卖，右侧目标 16,700 股。目标改变并不要求分时立即变化。",
        "exit_noval",
    ),
    (
        "ext_exit",
        16,
        13,
        10,
        "300260",
        172,
        "游资 · 放弃排队的代价",
        "右侧 526 户按个人窗口在第 172 拍撤回 7.72 元余单 31,400 股，外部买一 7.70 元。左侧保留到第 244 拍全部成交。两组此前已分叉。",
        "ext_book",
    ),
    (
        "combo",
        316,
        2018,
        11,
        "300260",
        16,
        "冻结 · 买盘耗尽",
        "R32 回放。右侧 520 户卖出 1,500 股，耗尽 93 户的买单。第 17–84 拍没有申买。第 85 拍主动买入 2,400 股全部成交，第 95 拍才留下挂买。",
        "keep",
    ),
    (
        "exit_fixed",
        316,
        2018,
        12,
        "600101",
        100,
        "零成交 · 一分价差也无人主动买",
        "右侧 235 个连续竞价拍末双边有价，价差中位数一分。274 张买单全部来自机构做 T，方向性资金、游资和散户没有申买。全天没有实成，成交线留空。",
        "exit_noval",
    ),
]


def main(root, out):
    jobs = [
        (root.parent / "astra-r32" if name == "combo" else root, v, a, s, d, c)
        for name, a, s, d, c, _, _, _, parent in CASES
        for v in (parent, name)
    ]
    print(f"{len(jobs)} 路对账", flush=True)
    with ProcessPoolExecutor(len(jobs)) as p:
        results = list(p.map(load, jobs))
    pairs = []
    for i, case in enumerate(CASES):
        left, right = results[2 * i : 2 * i + 2]
        if left["date"] != right["date"] or [p[0] for p in left["pts"]] != [
            p[0] for p in right["pts"]
        ]:
            raise ValueError(case)
        pairs.append([case, left, right])
    html = (
        Path(cards.__file__).with_name("cards.html").read_text().replace("R31", "R33")
    )
    for old, new in [
        ('j?names[v]:"基线"', "names[j?v:c[8]]"),
        ('sole:"保留唯一自有买单"', json.dumps(NAMES, ensure_ascii=False)[1:-1]),
        ("[id,r,n]", "[id,r,n,px,other]"),
        (
            '+qty(Math.abs(n))+"</span>"',
            '+qty(Math.abs(n))+" 股 × "+money(px)+" 元（对手 "+other+"）</span>"',
        ),
        ("从开局起只改变一项机制", "从开局起按选项改变机制"),
        ("__DATA__", json.dumps(pairs, separators=(",", ":"))),
    ]:
        if html.count(old) != 1:
            raise ValueError(f"模板已变化 {old[:40]}")
        html = html.replace(old, new)
    if len(html.encode()) >= 1_000_000:
        raise ValueError("图廊过大")
    out.mkdir()
    (out / "index.html").write_text(html)


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
