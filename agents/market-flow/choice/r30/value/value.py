"""按原始分、基点及实际报告重建个人基本面评分，不修改原始轨迹。"""


def rhe(num, den):
    """用整数除法复算正负半偶舍入，避免浮点阈值误差。"""
    if den <= 0:
        raise ValueError(f"分母必须为正，收到 {den}")
    q, r = divmod(abs(num), den)
    q += int(r * 2 > den or (r * 2 == den and q % 2 == 1))
    return -q if num < 0 else q


def score(price, low, high):
    if not (price > 0 and 0 < low <= high):
        raise ValueError(f"价格或估值区间非法 {price} {low} {high}")
    if low <= price <= high:
        return 0
    midpoint = rhe(low + high, 2)
    bp = rhe((midpoint - price) * 10_000, price)
    return min(10_000, max(-10_000, rhe(bp * 10_000, 2_000)))


def cents(s):
    """AccountingAmount 在 JSON 中为带两位小数的元，行情 Money 字符串为分。"""
    import re

    if not re.fullmatch(r"-?[0-9]+\.[0-9]{2}", s):
        raise ValueError(f"会计金额不是两位小数 {s}")
    return int(s.replace(".", ""))


def dcf(free, growth, cost, terminal):
    if not (cost > terminal >= 0 and growth > -10_000):
        raise ValueError(f"现金流参数不在当前夹具范围内 {growth} {cost} {terminal}")

    def discount(cf, count):
        for _ in range(count):
            cf = rhe(cf * 10_000, 10_000 + cost)
        return cf

    total = 0
    for year in range(1, 6):
        free = rhe(free * (10_000 + growth), 10_000)
        total += discount(free, year)
    next_year = rhe(free * (10_000 + terminal), 10_000)
    return total + discount(rhe(next_year * 10_000, cost - terminal), 5)


def amounts(method, assumptions, growth, profit, free):
    """返回总额三元组或原始不可用原因。本夹具只有工业公司。"""
    if method is None:
        return "MethodDisabled"
    if method == "earnings_multiple":
        if profit <= 0:
            return "NonPositiveNetIncome"
        quality = assumptions["quality_coefficient_bp"]
        pe = assumptions["pe_multiple"]
        result = tuple(
            rhe(profit * (quality + dx) * pe, 10_000) for dx in (-1000, 0, 1000)
        )
    elif method == "cash_flow":
        if growth is None:
            return "GrowthPriorUnavailable"
        cost = assumptions["equity_cost_bp"]
        terminal = assumptions["terminal_growth_bp"]
        result = tuple(
            dcf(free, growth + dx * 300, cost - dx * 200, terminal) for dx in (-1, 0, 1)
        )
    else:
        raise ValueError(f"夹具出现其他估值法 {method}")
    return result if min(result) > 0 else "NonPositiveValuationEstimate"


def quote(scenarios, shares, matched):
    low, central, high = scenarios
    if not 0 < low <= central <= high:
        raise ValueError(f"三情景顺序异常 {scenarios}")
    if matched:
        low, central, high = (rhe(n * 20_000, 755) for n in scenarios)
    return central, rhe(low, shares), rhe(high, shares)


def margins(price, low, high):
    """检查中点跳跃是否足以解释触底。端点距离仍以真实观察价为分母。"""
    return dict(
        upper_one_cent_floor=score(high + 1, low, high) == -10_000,
        lower_one_cent_ceiling=low > 1 and score(low - 1, low, high) == 10_000,
        past_high_20=rhe((high - price) * 10_000, price) <= -2_000,
        past_low_20=rhe((low - price) * 10_000, price) >= 2_000,
    )
