import assert from "node:assert/strict";
import { test } from "vitest";
import { MOBILE_SPEED_OPTIONS, formatMeasuredSpeed, initialMobileUiState, mobilePrimaryTitle, mobileSpeedLabel, reduceMobileUi } from "./mobile-ui-state.ts";

test("审计G45：详情返回保留行情或自选原列表身份", () => {
  for (const tab of ["market", "watchlist"] as const) {
    const list = reduceMobileUi(initialMobileUiState, { type: "switch-primary", tab });
    const detail = reduceMobileUi(list, { type: "open-detail", code: "600101" });
    const switched = reduceMobileUi(detail, { type: "open-detail", code: "600102" });
    const trading = reduceMobileUi(switched, { type: "open-trade" });
    const returned = reduceMobileUi(reduceMobileUi(trading, { type: "back" }), { type: "back" });
    assert.equal(returned.primaryTab, tab);
    assert.equal(returned.detailCode, null);
  }
});

test("详情页的图表周期与信息标签互不重置", () => {
  const detail = reduceMobileUi(initialMobileUiState, { type: "open-detail", code: "600460" });
  const daily = reduceMobileUi(detail, { type: "select-period", period: "日K" });
  const financial = reduceMobileUi(daily, { type: "select-info", tab: "财务" });

  assert.equal(financial.detailCode, "600460");
  assert.equal(financial.chartPeriod, "日K");
  assert.equal(financial.infoTab, "财务");
});

test("交易底页关闭后回到原详情状态，切主导航则清空临时层", () => {
  const detail = reduceMobileUi(initialMobileUiState, { type: "open-detail", code: "600460" });
  const withTrade = reduceMobileUi(detail, { type: "open-trade" });
  const closed = reduceMobileUi(withTrade, { type: "close-top-layer" });

  assert.equal(withTrade.tradeSheetOpen, true);
  assert.equal(closed.tradeSheetOpen, false);
  assert.equal(closed.detailCode, "600460");

  const positions = reduceMobileUi(withTrade, { type: "switch-primary", tab: "positions" });
  assert.deepEqual(positions, {
    ...initialMobileUiState,
    primaryTab: "positions",
  });
});

test("返回键先关闭交易底页，再退出详情页", () => {
  const detail = reduceMobileUi(initialMobileUiState, { type: "open-detail", code: "600460" });
  const withTrade = reduceMobileUi(detail, { type: "open-trade" });
  const afterFirstBack = reduceMobileUi(withTrade, { type: "back" });
  const afterSecondBack = reduceMobileUi(afterFirstBack, { type: "back" });

  assert.equal(afterFirstBack.tradeSheetOpen, false);
  assert.equal(afterFirstBack.detailCode, "600460");
  assert.equal(afterSecondBack.detailCode, null);
});

test("共用周期选择不随主导航切换丢失", { timeout: 10000 }, () => {
  const monthly = reduceMobileUi(initialMobileUiState, { type: "select-period", period: "月K" });
  const user = reduceMobileUi(monthly, { type: "switch-primary", tab: "user" });
  assert.equal(user.chartPeriod, "月K");
  assert.equal(user.detailCode, null);
});

test("主导航页面拥有稳定标题，持仓和我的能从详情直接进入", () => {
  assert.equal(mobilePrimaryTitle("market", "all"), "模拟行情");
  assert.equal(mobilePrimaryTitle("positions", "all"), "持仓");
  assert.equal(mobilePrimaryTitle("user", "all"), "我的");

  const detail = reduceMobileUi(initialMobileUiState, { type: "open-detail", code: "600101" });
  const user = reduceMobileUi(detail, { type: "switch-primary", tab: "user" });
  assert.equal(user.primaryTab, "user");
  assert.equal(user.detailCode, null);
});

test("行情与自选入口的顶栏读取实际股票范围，其他主页面保留自身标题", { timeout: 10000 }, () => {
  for (const tab of ["market", "watchlist"] as const) {
    assert.equal(mobilePrimaryTitle(tab, "all"), "模拟行情");
    assert.equal(mobilePrimaryTitle(tab, "watchlist"), "自选");
    assert.equal(mobilePrimaryTitle(tab, "holdings"), "持仓");
  }
  for (const view of ["all", "watchlist", "holdings"] as const) {
    assert.equal(mobilePrimaryTitle("positions", view), "持仓");
    assert.equal(mobilePrimaryTitle("trades", view), "交易");
    assert.equal(mobilePrimaryTitle("user", view), "我的");
  }
});

test("移动端顶栏提供完整的常用倍速", () => {
  assert.deepEqual(MOBILE_SPEED_OPTIONS, [1, 1.5, 2, 3, 6, 30, 60, 180, 360, 720, Infinity]);
  assert.equal(mobileSpeedLabel(Infinity), "最快");
});

test("实际倍速使用适合紧凑终端顶栏的稳定格式", () => {
  assert.equal(formatMeasuredSpeed(null), "实测 —");
  assert.equal(formatMeasuredSpeed(1.004), "实测 1.00x");
  assert.equal(formatMeasuredSpeed(59.96), "实测 60.0x");
  assert.equal(formatMeasuredSpeed(843.25), "实测 843x");
  assert.equal(formatMeasuredSpeed(12_345), "实测 12.3kx");
  assert.throws(() => formatMeasuredSpeed(-1), /实际倍速/);
});
