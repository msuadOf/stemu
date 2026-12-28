// @vitest-environment jsdom
import { useCancelAll } from "./useCancelAll.ts";
import { QuickTrading } from "./quick-trading.ts";
import { act, renderHook, cleanup } from "@testing-library/react";
import assert from "node:assert/strict";
import { afterEach, test, vi } from "vitest";
import { useTradingCommands } from "./useTradingCommands.ts";
import { commandHostFixture } from "./command-host-test-fixture.ts";
import { DEFAULT_SETUP } from "../config/defaults.ts";
import { PlayerOrderRefreshGate, type PlayerWorkingOrder } from "../components/player-orders.ts";
import { AutoOrderManager } from "../components/auto-order-manager.ts";
import type { AccountSnap, Intent } from "../types/engine.ts";
import type { EngineHost } from "../host/engine-host.ts";
import { store, clearAutoOrders } from "../store/store.ts";

const order: PlayerWorkingOrder = { id: 1, code: "600101", side: "Buy", price: "1000", remainingQty: 100, venue: "Continuous", frozen: "Cash" };
function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>(done => { resolve = done; });
  return { promise, resolve };
}

function fixture() {
  const notices: string[] = [], intents: Intent[] = [];
  const host = commandHostFixture({ submitIntent: async (intent: Intent) => { intents.push(intent); }, playerWorkingOrders: async () => [order] });
  const options = { hostRef: { current: host as EngineHost | null }, playerOrderRefreshGateRef: { current: new PlayerOrderRefreshGate() },
    autoOrderMgrRef: { current: new AutoOrderManager(async () => {}) }, activeSetup: DEFAULT_SETUP,
    readPlayerAccount: () => ({ cash: "1000000", reserved_cash: "0", reserved_sell_qty: { "600101": 100 }, positions: { "600101": { qty: 250, t1_locked: 100, invested_cents: "250000", recovered_cents: "0" } } } satisfies AccountSnap),
    protocolPlayerOrders: {} as Record<number, PlayerWorkingOrder>, playerOrdersReady: false, setNotice: (value: string) => { notices.push(value); } };
  const hook = renderHook(() => useTradingCommands(options));
  return { options, host, notices, intents, commands: () => hook.result.current, rerender: hook.rerender };
}
afterEach(cleanup);

test("TradingCommands 共享私有表单，限价符号与 T+1/冻结股份预检保持原语义", async () => {
  const f = fixture();
  let commands = f.commands();
  act(() => commands.setPriceChoice("highest"));
  act(() => commands.setQtyText("100"));
  commands = f.commands();
  await act(async () => { await commands.submit("Buy"); });
  assert.deepEqual(f.intents[0], { PlaceLimit: { code: "600101", side: "Buy", price: "Highest", qty: 100 } });
  act(() => commands.setQtyText("50"));
  commands = f.commands();
  act(() => { assert.ok(commands.buildIntent("Sell")); });
  act(() => commands.setQtyText("100"));
  commands = f.commands();
  act(() => { assert.equal(commands.buildIntent("Sell"), null); });
  assert.match(f.notices.at(-1)!, /可卖数量不足/);
});
test("表单未重渲染时，卖出预检仍读取最新 T+1 锁定和委托冻结", () => {
  const f = fixture();
  const account = f.options.readPlayerAccount();
  f.options.readPlayerAccount = () => account;
  act(() => f.commands().setPriceChoice("highest"));
  act(() => f.commands().setQtyText("100"));
  const commands = f.commands();
  account.reserved_sell_qty["600101"] = 0;
  assert.ok(commands.buildIntent("Sell"));
  account.positions["600101"].t1_locked = 200;
  act(() => { assert.equal(commands.buildIntent("Sell"), null); });
  assert.match(f.notices.at(-1)!, /可卖数量不足/);
});

test("TradingCommands 允许创业板大额市价单；缺失规则不提交", async () => {
  const f = fixture();
  f.options.activeSetup = { ...DEFAULT_SETUP, stocks: DEFAULT_SETUP.stocks.map((stock) => ({ ...stock, category: "ChiNext" as const })) };
  f.rerender();
  let commands = f.commands();
  act(() => commands.setOrderKind("market"));
  act(() => commands.setQtyText("150100"));
  commands = f.commands();
  await act(async () => { await commands.submit("Buy"); });
  assert.deepEqual(f.intents, [{ PlaceMarket: { code: "600101", side: "Buy", qty: 150100 } }]);
  f.options.activeSetup = { ...DEFAULT_SETUP, stocks: [] };
  f.rerender();
  commands = f.commands();
  act(() => commands.setQtyText("100"));
  commands = f.commands();
  act(() => { assert.equal(commands.buildIntent("Buy"), null); });
  assert.match(f.notices.at(-1)!, /缺少股票.*规则配置/);
});
test("取消中集合由同一 hook 持有，入队失败移除，协议 callback 可稳定清空", async () => {
  const f = fixture();
  let commands = f.commands();
  const clear = commands.clearCancelingOrderIds;
  await act(async () => { await commands.cancelPlayerOrder(order); });
  commands = f.commands();
  assert.equal(commands.cancelingOrderIds.has(1), true);
  assert.equal(commands.clearCancelingOrderIds, clear);
  act(() => { clear(); });
  assert.equal(f.commands().cancelingOrderIds.size, 0);
  f.host.submitIntent = async () => { throw new Error("入队失败"); };
  await act(async () => { await f.commands().cancelPlayerOrder(order); });
  assert.equal(f.commands().cancelingOrderIds.size, 0);
  assert.match(f.notices.at(-1)!, /撤单请求未入队.*入队失败/);
});
test("过期查询结果不能回写，新查询与 protocol 列表使用同一 hook 接口", async () => {
  const f = fixture(); let resolve!: (orders: readonly PlayerWorkingOrder[]) => void;
  const save = vi.spyOn(f.host, "save");
  const stableRefresh = f.commands().refreshPlayerOrders;
  act(() => { f.commands().setQtyText("200"); });
  assert.equal(f.commands().refreshPlayerOrders, stableRefresh);
  f.options.hostRef.current = null;
  f.options.playerOrderRefreshGateRef.current.invalidate();
  assert.equal(f.commands().refreshPlayerOrders, stableRefresh);
  f.options.hostRef.current = f.host;
  f.host.playerWorkingOrders = () => new Promise((done) => { resolve = done; });
  const refresh = f.commands().refreshPlayerOrders();
  f.options.playerOrderRefreshGateRef.current.invalidate(); resolve([order]); await refresh;
  assert.deepEqual(f.commands().playerOrders, []);
  f.host.playerWorkingOrders = async () => [order];
  await act(async () => { await f.commands().refreshPlayerOrders(); });
  let commands = f.commands();
  assert.deepEqual(commands.playerOrders, [order]);
  assert.equal(save.mock.calls.length, 0);
  const clear = commands.clearPlayerOrders;
  act(() => { clear(); });
  assert.deepEqual(f.commands().playerOrders, []);
  f.options.playerOrdersReady = true;
  f.options.protocolPlayerOrders = { 2: { ...order, id: 2 }, 1: order };
  f.rerender();
  commands = f.commands();
  assert.deepEqual(commands.playerOrders.map((item) => item.id), [1, 2]);
  assert.equal(commands.clearPlayerOrders, clear);
});
test("条件单先按活动规则预检，再复用现有 manager/Redux 登记", () => {
  const f = fixture(); store.dispatch(clearAutoOrders());
  let commands = f.commands();
  act(() => commands.setAutoType("buyTrigger"));
  act(() => commands.setAutoTrigger("10.00"));
  commands = f.commands();
  act(() => { commands.addAuto(); });
  const item = store.getState().autoOrders.items.at(-1)!;
  assert.equal(item.triggerPrice, "1000");
  assert.equal(item.qty, 100);
  assert.equal(item.side, "Buy");
  assert.equal(f.options.autoOrderMgrRef.current.list().at(-1)?.id, item.id); store.dispatch(clearAutoOrders());
});

test("G22：输入即刻产生字段错误，修正清除；买卖方向预检关联数量", { timeout: 10000 }, () => {
  const f = fixture();
  let commands = f.commands();
  assert.deepEqual(commands.fieldErrors, {});
  act(() => commands.setPriceText("1.234"));
  act(() => commands.setQtyText("非数字"));
  commands = f.commands();
  assert.match(commands.fieldErrors.price!, /两位小数/);
  assert.match(commands.fieldErrors.quantity!, /正整数股/);
  act(() => { assert.equal(commands.buildIntent("Buy"), null); });
  act(() => commands.setPriceText("10.00"));
  act(() => commands.setQtyText("50"));
  commands = f.commands();
  assert.equal(commands.fieldErrors.price, undefined);
  assert.equal(commands.fieldErrors.quantity, undefined);
  act(() => { assert.equal(commands.buildIntent("Buy"), null); });
  assert.match(f.commands().fieldErrors.quantity!, /100 股的整数倍/);
  act(() => { assert.ok(commands.buildIntent("Sell")); });
  assert.equal(f.commands().fieldErrors.quantity, undefined);
  act(() => commands.setAutoTrigger("0"));
  act(() => commands.setAutoQty("-1"));
  commands = f.commands();
  assert.match(commands.autoFieldErrors.price!, /价格/);
  assert.match(commands.autoFieldErrors.quantity!, /正整数股/);
});

test("G68：配置替换后的委托证券只能从当前 activeSetup 选择", { timeout: 10000 }, () => {
  const f = fixture();
  const stock = { ...DEFAULT_SETUP.stocks[0]!, code: "300999", name: "当前证券", category: "ChiNext" as const };
  f.options.activeSetup = { ...DEFAULT_SETUP, stocks: [stock] };
  f.rerender();
  let commands = f.commands();
  assert.equal(commands.form.tradeCode, "300999");
  act(() => commands.setPriceChoice("highest"));
  commands = f.commands();
  act(() => { assert.deepEqual(commands.buildIntent("Buy"), { PlaceLimit: { code: "300999", side: "Buy", price: "Highest", qty: 100 } }); });
});

test("G22：提交前未触碰的价格错误随价格字段禁用即时撤下", { timeout: 10000 }, () => {
  const f = fixture();
  let commands = f.commands();
  act(() => { assert.equal(commands.buildIntent("Buy"), null); });
  assert.match(f.commands().fieldErrors.price!, /价格/);
  act(() => commands.setOrderKind("market"));
  commands = f.commands();
  assert.equal(commands.fieldErrors.price, undefined);
  act(() => commands.setOrderKind("limit"));
  act(() => commands.setPriceChoice("highest"));
  commands = f.commands();
  assert.equal(commands.fieldErrors.price, undefined);
});

test("最高和最低限价提交时保留符号，买卖方向不改变委托类型", async () => {
  const f = fixture();
  for (const [choice, price] of [["highest", "Highest"], ["lowest", "Lowest"]] as const) {
    for (const side of ["Buy", "Sell"] as const) {
      const commands = f.commands();
      const qty = side === "Buy" ? 100 : 50;
      act(() => { commands.setPriceChoice(choice); commands.setQtyText(String(qty)); });
      const next = f.commands();
      await act(async () => { await next.submit(side); });
      assert.deepEqual(f.intents.at(-1), { PlaceLimit: { code: "600101", side, price, qty } });
    }
  }
  assert.equal(f.intents.length, 4);
});

test("撤单等待状态按权威活动列表逐笔核对，其他挂单仍保留", async () => {
  const f = fixture();
  await act(async () => {
    await f.commands().cancelPlayerOrder(order);
    await f.commands().cancelPlayerOrder({ ...order, id: 2 });
    await f.commands().refreshPlayerOrders();
  });
  assert.deepEqual([...f.commands().cancelingOrderIds], [1]);
});

test("旧会话撤单晚失败不清除新会话同号委托", async () => {
  const f = fixture();
  let fail!: (error: Error) => void;
  const first = new Promise<void>((_, reject) => { fail = reject; });
  f.host.submitIntent = () => first;
  let pending!: Promise<void>;
  act(() => { pending = f.commands().cancelPlayerOrder(order); });
  act(() => f.commands().clearPlayerOrders());
  f.host.submitIntent = async () => {};
  await act(async () => { await f.commands().cancelPlayerOrder(order); });
  await act(async () => { fail(new Error("旧请求")); await pending; });
  assert.equal(f.commands().cancelingOrderIds.has(1), true);
  assert.doesNotMatch(f.notices.at(-1)!, /旧请求/);
});

test("其他证券拒单和部分成交不结束等待，reset 后按活动委托逐笔核对", async () => {
  const f = fixture();
  const other = { ...order, code: "002156", id: 2 };
  await act(async () => {
    await f.commands().cancelPlayerOrder(order);
    await f.commands().cancelPlayerOrder(other);
  });
  act(() => f.commands().applyOrderFrames([{ facts: [
    { event: { Trade: { seq: 4, code: order.code, maker: "0", taker: "1", price: "1000", qty: 50 } } },
    { event: { IntentRejected: { seq: 5, account: "0", code: other.code, reason: "AuctionOrderNotCancelable" } } },
  ] }], { 1: { ...order, remainingQty: 50 }, 2: other }, true));
  assert.deepEqual([...f.commands().cancelingOrderIds], [1]);
  act(() => f.commands().applyOrderFrames([{ facts: [] }], {}, true));
  assert.equal(f.commands().cancelingOrderIds.size, 0);
});

test("切换会话后可立即全撤，旧批次结束不能解除新批次的防重复提交", async () => {
  const generation = { current: 1 };
  const notices: string[] = [];
  const batches = [deferred<void>(), deferred<void>()];
  let index = 0;
  const submit = vi.fn(() => batches[index++]!.promise);
  const trading = new QuickTrading({
    setup: () => DEFAULT_SETUP, snapshot: () => null, autoAllowed: () => true, submit,
  });
  const hook = renderHook(() => useCancelAll(trading, [order], generation, message => notices.push(message)));
  let old!: Promise<void>, latest!: Promise<void>;
  act(() => { old = hook.result.current.cancelAllOrders(); });
  trading.reset();
  generation.current++;
  hook.rerender();
  assert.equal(hook.result.current.cancelAllPending, false);
  act(() => { latest = hook.result.current.cancelAllOrders(); });
  await act(async () => { batches[0]!.resolve(); await old; });
  assert.deepEqual(notices, []);
  assert.equal(hook.result.current.cancelAllPending, true);
  await act(async () => { await hook.result.current.cancelAllOrders(); });
  assert.equal(submit.mock.calls.length, 2);
  await act(async () => { batches[1]!.resolve(); await latest; });
  assert.equal(hook.result.current.cancelAllPending, false);
  assert.match(notices.join(""), /已提交全部 1 笔/);
});

test("协议接管后的迟到查询不能用空列表清除撤单等待", async () => {
  const f = fixture();
  const query = deferred<PlayerWorkingOrder[]>();
  f.host.playerWorkingOrders = () => query.promise;
  const refresh = f.commands().refreshPlayerOrders();
  await act(async () => { await f.commands().cancelPlayerOrder(order); });
  act(() => f.commands().applyOrderFrames([], { 1: order }, true));
  await act(async () => { query.resolve([]); await refresh; });
  assert.deepEqual([...f.commands().cancelingOrderIds], [1]);
});
