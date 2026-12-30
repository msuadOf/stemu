"""从两版实际委托和成交生成同日对照，保留父组身份。"""

import json
import sys
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from r32.lab.view import load, cards  # noqa: E402

NAMES = {
    "keep": "保留原意",
    "veto": "只撤强否决的同向余单",
    "memory": "低变化时保留原理由",
    "combo": "保留原意并放宽预算",
    "retry": "再按卖一重估被动价",
    "exit_fixed": "按股减仓并复核",
    "exit_guard": "按个人偏好计算让价预算",
    "remember": "再记住当日已完成目标",
    "ext_exit": "统一退出窗口",
    "personal": "按个人情况退出",
}
CASES = [
    (
        "personal",
        316,
        2004,
        13,
        "002156",
        49,
        "游资 · 错开撤单以后",
        "三户第 28 拍同价自救。左侧第 48 拍合撤 132,900 股。右侧 530、528 户先后退出，526 户仍有余单，本拍接到 278 户的 800 股。第 85 拍才撤余下 2,000 股。",
        "ext_exit",
    ),
    (
        "retry",
        316,
        2018,
        13,
        "300260",
        39,
        "断档 A · 试价失败与实际买到",
        "第 28 拍 314 户试价 369.03 元，卖一 332.42 元。左侧放弃，右侧改挂 332.35 元 1,800 股，本拍首次接到 200 股，第 67 拍全部成交。两局第 11 日已分叉。",
        "combo",
    ),
    (
        "exit_guard",
        316,
        2018,
        12,
        "600101",
        48,
        "断档 B · 一分价差与全天零成交",
        "249 户两边都想主动卖。左侧买一 305.80 元，参考价 305.83 元只肯让一分，挂 305.82 元未成。右侧愿让七分，在买一 306.96 元卖给 520 户。两局早已分叉，持仓、参考价和数量不同。",
        "exit_fixed",
    ),
    (
        "veto",
        316,
        13,
        1,
        "600610",
        129,
        "散户 · 否决后仍然买到",
        "第 103 拍 445 户否决加仓 8,800 股。左侧留着旧买，本拍被 525 户卖中。右侧第 103 拍已撤掉 600 股余单。",
        "keep",
    ),
    (
        "veto",
        316,
        2004,
        11,
        "300260",
        17,
        "散户 · 新增零量日",
        "左侧全天成交 6,000 股，右侧全天零成交。右侧做 T 买 271 张，卖 298 张，均未成交。本日没有强否决命中的旧单，不能归因于当天直接撤掉买单。",
        "keep",
    ),
    (
        "memory",
        316,
        13,
        2,
        "002156",
        128,
        "散户 · 盘口没变却想反手",
        "245 户上一拍挂买 400 股。买卖一、成交笔数、持仓、成本和评分未变。左侧改想卖 28,800 股并撤买，右侧保留加仓 2,500 股的打算，至第 143 拍才撤，未成交。",
        "keep",
    ),
    (
        "remember",
        316,
        7,
        1,
        "300260",
        171,
        "机构 · 完成以后又减仓",
        "517 户第 165 拍已卖满 33,400 股。第 167 拍评分回升，左侧仍新开 26,700 股减仓计划，首单本拍卖出 5,300 股。右侧暂缓方向单，当时仍报做 T 买 600 股。",
        "exit_fixed",
    ),
    (
        "personal",
        316,
        2004,
        16,
        "002156",
        95,
        "游资 · 十拍换向 27 次",
        "第 91–100 拍，左侧三户各换向九次。右侧只有 530 户报一张 10,300 股卖单。此前已经分叉，所见外部承接也不同。",
        "ext_exit",
    ),
    (
        "personal",
        16,
        13,
        8,
        "300260",
        227,
        "游资 · 两户仍会互认承接",
        "右侧 526 和 528 户第 223 拍同挂 11.36 元，各自把对方视作持续买盘。本拍转卖，撤掉 33,900 股和 27,700 股，合计 61,600 股。个人退出仍没消除这种同步。",
        "ext_exit",
    ),
]


def main(root, out):
    jobs = [
        (root, v, a, s, d, c)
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
        Path(cards.__file__).with_name("cards.html").read_text().replace("R31", "R34")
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
