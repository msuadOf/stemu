"""仅导出六对指定股票日，按真实执行腿复核逐拍读数。"""

import json
import sys
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from r20.charts.gallery import read, CODES  # noqa: E402

CASES = [
    (
        "sole",
        16,
        13,
        8,
        "300260",
        231,
        "游资 · 谁在接盘",
        "526 户在 11.39 元还挂着 29,300 股，是唯一买家。基线撤买反手卖，候选保留原单，本拍承接了 528 户卖出的 4,600 股。",
    ),
    (
        "guard",
        316,
        7,
        1,
        "600610",
        172,
        "散户 · 报价与到达",
        "第 17 拍，72 户把买价从 203.26 提到 203.30 元。到达时卖一已空，基线日终未成，候选直到第 172 拍才被 510 户卖中 400 股。",
    ),
    (
        "review",
        316,
        503,
        11,
        "600101",
        22,
        "机构 · 撤后重报",
        "第 21 拍，515、525 户复核后撤去原卖单，随后两拍分别以 302.49 元主动卖出 2,600 和 1,200 股。基线两单一直等到日终。",
    ),
    (
        "trend",
        316,
        7,
        9,
        "600101",
        136,
        "机构 · 零成交日",
        "高价组分开抽取五日趋势解读后，本日有报价却全日零成交。空白的成交线表示没有实成，不能把昨收当成交价。",
    ),
    (
        "review",
        16,
        89,
        10,
        "600610",
        122,
        "游资 · 开板与回封",
        "基线第 122 拍封单耗尽，买一退到 10.06 元，本拍仍只在 10.09 元成交。第 123 拍重新封住。右侧仅改变机构在途复核。",
    ),
    (
        "trend",
        16,
        503,
        1,
        "600101",
        18,
        "游资 · 同拍分歧",
        "基线第 18 拍，526、528、530 户报买，527、529、531 户报卖。下方逐笔列出实际主动方，未成交的申报不计入。",
    ),
]


def trace(lines, day, stock, points):
    ticks = {p[0]: [] for p in points}
    volumes = dict.fromkeys(ticks, 0)
    for line in lines:
        if not line.startswith(f"O,{day},"):
            continue
        r = line.strip().split(",")
        if int(r[3]) != stock or r[4] == "N":
            continue
        t, q = int(r[2]), int(r[7])
        if t not in ticks or q <= 0 or r[8] == r[9] or r[4] not in ("A", "B", "S"):
            raise ValueError(f"异常成交 {line}")
        volumes[t] += q
        if r[4] != "A":
            side = int(r[4] == "S")
            ticks[t].append([int(r[8 + side]), r[5 + side], -q if side else q])
    for t, _, _, q, _, _, buy, sell in points:
        active = [r[2] for r in ticks[t]]
        if (q, buy, sell) != (
            volumes[t],
            sum(x for x in active if x > 0),
            -sum(x for x in active if x < 0),
        ):
            raise ValueError(f"第 {t} 拍逐笔与分时不符")
    return list(ticks.values())


def load(job):
    folder, arm, seed, day, code = job
    _, charts = read((folder, arm, seed, 25))
    d = charts[seed, day, code]
    with (folder / f"arm-{arm}" / f"{seed}.log").open() as stream:
        d["legs"] = trace(stream, day, CODES.index(code), d["pts"])
    return d


def main(root, out):
    jobs = [
        (root / v, a, s, d, c)
        for version, a, s, d, c, *_ in CASES
        for v in ("base", version)
    ]
    print(f"{len(jobs)} 路逐笔对账", flush=True)
    with ProcessPoolExecutor(len(jobs)) as p:
        results = list(p.map(load, jobs))
    pairs = []
    for i, case in enumerate(CASES):
        left, right = results[2 * i : 2 * i + 2]
        if left["date"] != right["date"] or [p[0] for p in left["pts"]] != [
            p[0] for p in right["pts"]
        ]:
            raise ValueError(f"日期或时间不符 {case}")
        pairs.append([case, left, right])
    out.mkdir()
    html = Path(__file__).with_name("cards.html").read_text()
    (out / "index.html").write_text(
        html.replace("__DATA__", json.dumps(pairs, separators=(",", ":")))
    )


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
