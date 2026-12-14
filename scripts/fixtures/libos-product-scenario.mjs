// 同一驱动由 Native HTTP/WS 与浏览器 Worker 执行。单步只控制到达顺序，不替换市场处理。
export const SCENARIO = Object.freeze({
  seed: "42",
  codes: ["600101", "002156"],
  startDate: "2030-01-04",
  ticksPerDay: 60,
  auctionTicks: 3,
  closingAuctionTicks: 3,
  retailCount: 64,
  institutionCount: 4,
  hotCount: 2,
});

export function demand(value, message) {
  if (!value) throw new Error(`LibOS 产品对照：${message}`);
}

export function validateTicksPerDay(ticksPerDay) {
  demand(Number.isSafeInteger(ticksPerDay) && ticksPerDay > SCENARIO.auctionTicks + SCENARIO.closingAuctionTicks,
    "ticksPerDay 必须是大于拍卖 tick 总数的正安全整数");
  return ticksPerDay;
}

function lowestBuyPrice(market) {
  demand(market && typeof market.last_close === "string" && /^[1-9][0-9]*$/u.test(market.last_close),
    "Lowest 买入委托缺少合法的昨收分价");
  const close = BigInt(market.last_close);
  let bound = (close * 9000n + 5000n) / 10000n;
  if (bound >= close) bound = close - 1n;
  if (bound < 1n) bound = 1n;
  return bound.toString();
}

export function makeSetup(defaults, ticksPerDay = SCENARIO.ticksPerDay) {
  if (ticksPerDay !== null && typeof ticksPerDay === "object") ticksPerDay = ticksPerDay.ticksPerDay;
  validateTicksPerDay(ticksPerDay);
  demand(ticksPerDay === SCENARIO.ticksPerDay, "产品场景每个交易日必须保持 60 tick");
  const stocks = SCENARIO.codes.map((code) => {
    const stock = defaults.stocks.find((candidate) => candidate.code === code);
    demand(stock, `默认股票目录缺少 ${code}`);
    return stock;
  });
  demand(stocks[0].exchange === "Shanghai" && stocks[1].exchange === "Shenzhen", "测试必须覆盖沪深两个 Desk");
  return {
    ...defaults,
    stocks,
    npcs: {
      ...defaults.npcs, retail_count: SCENARIO.retailCount,
      inst_count: SCENARIO.institutionCount, hot_count: SCENARIO.hotCount,
    },
    start_date: SCENARIO.startDate,
    ticks_per_day: ticksPerDay,
    auction_ticks: SCENARIO.auctionTicks,
    closing_auction_ticks: SCENARIO.closingAuctionTicks,
    runtime_sync_policy: "every_tick",
    // 安静复现盘口的机会依然来自真实 NPC 策略，不注入成交或篡改输入账户。
    strategy_params: { ...defaults.strategy_params, retail: { ...defaults.strategy_params.retail, arrival_rate: 0.8 } },
  };
}

export function fixtureFacts(update) {
  demand(update && typeof update === "object", "缺少权威更新");
  if (Object.hasOwn(update, "TickBatch")) {
    demand(Array.isArray(update.TickBatch.frames) && update.TickBatch.frames.length === 1, "每次单步须提交一帧");
    return { kind: "tick", ...commit(update.TickBatch.frames[0]) };
  }
  demand(Object.hasOwn(update, "CivilUpdate") || Object.hasOwn(update, "CivilSettlement"), "未知权威更新");
  const day = Object.hasOwn(update, "CivilSettlement") ? update.CivilSettlement : update.CivilUpdate;
  return { kind: "civil", ...commit(day), boundary: day.boundary, civilDate: day.civil_date };
}

function commit(value) {
  demand(value && Number.isSafeInteger(value.tick) && Number.isSafeInteger(value.seq_from)
    && Number.isSafeInteger(value.seq_to) && Array.isArray(value.facts), "权威游标或事实缺失");
  // 保持实际发布顺序；内容包括 EventStableKey，而非把事件按标的或账户重排。
  return { tick: value.tick, from: value.seq_from, to: value.seq_to, facts: value.facts };
}

export function verifyAuthoritySpan(entry, previousSeq) {
  const { from, to, facts } = entry;
  demand(from === previousSeq && from >= 0 && to >= from && to - from === facts.length,
    "已提交事实的 seq 覆盖不连续");
  const seqs = new Set(), keys = new Set();
  for (const { event, key } of facts) {
    demand(event && Object.keys(event).length === 1, "非法权威事件");
    const seq = Object.values(event)[0]?.seq;
    demand(Number.isSafeInteger(seq) && seq > from && seq <= to && !seqs.has(seq), "权威 seq 缺失或重复");
    seqs.add(seq);
    demand(key && Number.isSafeInteger(key.phase_rank) && key.phase_rank >= 0
      && Number.isSafeInteger(key.local_event_index) && key.local_event_index >= 0
      && typeof key.source === "string", "缺失 typed EventStableKey");
    const identity = JSON.stringify([key.phase_rank, key.entity, key.source, key.local_event_index]);
    demand(!keys.has(identity), "同一提交存在重复 EventStableKey");
    keys.add(identity);
  }
}

function closedDayWitness(entry, date, next, nextStatus) {
  const { boundary, civilDate } = entry;
  const closes = entry.facts.flatMap(({ event }) => Object.hasOwn(event, "CivilDateAdvanced") ? [event.CivilDateAdvanced] : []);
  demand(boundary.settled_phase === "ClosedDay" && boundary.settled_date === date
    && boundary.next_date === next && civilDate === next
    && JSON.stringify(boundary.next_status) === JSON.stringify(nextStatus)
    && closes.length === 1 && closes[0].settled_date === date && closes[0].next_date === next
    && JSON.stringify(closes[0].next_status) === JSON.stringify(nextStatus),
  `周末日界事实非法：${date} → ${next}`);
  demand(entry.facts.every(({ event }) => event.CivilDateAdvanced || event.CompanyDisclosurePublished),
    `闭市日 ${date} 发布了市场成交或委托事实`);
  return { tick: entry.tick, settledDate: date, nextDate: next, nextStatus };
}

function mondayWitness(entry) {
  const auctions = [];
  for (const { event } of entry.facts) {
    demand(!event.Trade && !event.AuctionCompleted, "周一集合竞价首拍不得提前成交或清算");
    if (!event.AuctionTick) continue;
    const { tick, phase, code, indicative_price, matched_volume, imbalance } = event.AuctionTick;
    demand(tick === entry.tick && phase === "CallAuction" && Number.isSafeInteger(code)
      && Number.isSafeInteger(matched_volume) && matched_volume >= 0
      && Number.isSafeInteger(imbalance) && imbalance >= 0
      && (indicative_price === null ? matched_volume === 0
        : typeof indicative_price === "string" && /^[1-9][0-9]*$/u.test(indicative_price)),
    "周一集合竞价权威预演事实非法");
    auctions.push(code);
  }
  auctions.sort((left, right) => left - right);
  demand(auctions.length === SCENARIO.codes.length && auctions.every((code, i) => code === i),
    "周一首拍必须具有每个 Desk 的独立集合竞价见证");
  return { tick: entry.tick, date: "2030-01-07", phase: "CallAuction", desks: auctions };
}

function saveWitness(slot) {
  const keys = ["snapshot", "civil_clock", "ingress_receipt_cursors", "book_next_sequences", "resting_orders",
    "filled_orders", "market_minute_bars", "personal_trade_confirmations", "retained_market_days", "npc_attention",
    "runtime_state", "npc_order_lifecycles", "pending_player", "receipt_watermark", "next_order_id", "rng_state"];
  for (const key of keys) demand(Object.hasOwn(slot, key), `日终档缺少 ${key}`);
  // 主体认证绑定有意不同（Server 游客 vs Browser local-owner）；不比较认证字段。
  return Object.fromEntries(keys.map((key) => [key, slot[key]]));
}

export function observedNpcGroups(slot, tradedAccounts, groupCount) {
  demand(groupCount === 1 || groupCount === 2, "组数必须与已验证的宿主拓扑一致");
  const roster = Object.keys(slot.snapshot.accounts).sort((left, right) => {
    const a = BigInt(left), b = BigInt(right);
    return a < b ? -1 : a > b ? 1 : 0;
  });
  const indexByAccount = new Map(roster.map((id, index) => [id, index]));
  const membersPerGroup = Math.ceil(roster.length / groupCount);
  demand(roster[0] === "0" && membersPerGroup > 0, "完整日终档未保留分组名册");
  const groupParticipants = Array.from({ length: groupCount }, () => new Set());
  for (const account of tradedAccounts) {
    if (!Object.hasOwn(slot.npc_attention, account)) continue;
    const index = indexByAccount.get(account);
    demand(index !== undefined, `成交 NPC ${account} 缺少日终账户事实`);
    // 与 RuntimeDriver 相同，按完整 AccountId 顺序切成等宽片；只用真实成交和 NPC 记录。
    groupParticipants[Math.floor(index / membersPerGroup)].add(account);
  }
  return groupParticipants.map((participants) => participants.size);
}

export async function executeScenario(host, groupCount = 1, window = SCENARIO.ticksPerDay) {
  const multiday = window !== null && typeof window === "object";
  const ticksPerDay = multiday ? window.ticksPerDay : window;
  validateTicksPerDay(ticksPerDay);
  demand(ticksPerDay === SCENARIO.ticksPerDay, "产品场景每个交易日必须保持 60 tick");
  if (multiday) {
    const expected = {
      ticksPerDay: 60, warmupTicks: 8, bridgeTicks: 52, measurementStartTick: 60,
      measuredTicks: 240, measuredTradingDays: 4, measurementEndTick: 300,
    };
    for (const [key, value] of Object.entries(expected)) demand(window[key] === value, `B-full 测量窗 ${key} 无效`);
  }
  const first = await host.state();
  demand(first.tick === 0 && first.civilDate === SCENARIO.startDate && first.phase === "CallAuction", "没有从周五开盘集合竞价之前开始");
  const submit = async (intent) => {
    await host.submit(intent);
    inputs.push({ at: lastTick, intent });
  };
  const trace = [];
  const inputs = [];
  const tradedDesks = new Set();
  const playerDesks = new Set();
  // 每 8 tick 重试双 Desk，避免真实成交全部落在预热窗内；仍只提交普通限价委托。
  const playerTradeInterval = 8;
  const nextPlayerTradeTick = new Map();
  const phases = new Set([first.phase]);
  const tradedAccounts = new Set();
  const unwind = { id: null, placed: false, sent: false, done: false, price: { Fixed: "1008" }, resolvedPrice: "1008" };
  let nextUnwindTick = 0;
  const player = "0", shanghai = SCENARIO.codes[0];
  const unwindPrice = "1008";
  const stockIds = new Map([...SCENARIO.codes].sort().map((code, id) => [code, id]));
  const shanghaiId = stockIds.get(shanghai);
  let lastTick = 0, lastSeq = first.seq, playerTradeCount = 0, npcTradeCount = 0, unwindCompletions = 0;
  let lastMarketState;

  const observe = (entry) => {
    verifyAuthoritySpan(entry, lastSeq);
    for (const { event, key } of entry.facts) {
      if (event.Trade) {
        const { code, qty, maker, taker } = event.Trade;
        demand(Number.isSafeInteger(qty) && qty > 0, "成交数量必须为正股数");
        tradedDesks.add(code);
        tradedAccounts.add(maker);
        tradedAccounts.add(taker);
        if (maker === player || taker === player) {
          playerTradeCount++;
          playerDesks.add(code);
        }
        if (maker !== player || taker !== player) npcTradeCount++;
      }
      const accepted = event.OrderAccepted;
      if (unwind.placed && unwind.id === null && accepted?.account === player
        && accepted.code === shanghaiId && accepted.side === "Buy" && accepted.remaining_qty > 0) {
        // Lowest 在受理时已解析为十进制跌停价；按提交时快照推导该价格，避免误抓同拍 Highest。
        const priceMatches = unwind.price === "Lowest"
          ? /^[1-9][0-9]*$/u.test(accepted.price) && accepted.price === unwind.resolvedPrice
          : accepted.price === unwindPrice;
        if (priceMatches) {
          demand(Number.isSafeInteger(accepted.id), "撤单必须引用真实受理的 OrderId");
          unwind.id = accepted.id;
        }
      }
      const dayTick = ((entry.tick - 1) % ticksPerDay) + 1;
      if (unwind.sent && key?.source === "Sealed" && dayTick < ticksPerDay - SCENARIO.closingAuctionTicks
        && event.OrderCanceled?.account === player
        && event.OrderCanceled.code === shanghaiId && event.OrderCanceled.id === unwind.id) {
        if (!unwind.done) unwindCompletions++;
        unwind.done = true;
        nextUnwindTick = entry.tick + playerTradeInterval;
      }
    }
    trace.push(entry);
    lastTick = entry.tick;
    lastSeq = entry.to;
  };

  const tick = async () => {
    const entry = fixtureFacts(await host.step());
    demand(entry.kind === "tick" && entry.tick === lastTick + 1, "单步漏提交或推进超过一拍");
    observe(entry);
    return entry;
  };
  const civil = async () => {
    const entry = fixtureFacts(await host.civil());
    demand(entry.kind === "civil" && entry.tick === lastTick, "自然日结算不得额外推进交易 tick");
    observe(entry);
    return entry;
  };

  const runDay = async (endTick, resetUnwind = false) => {
    if (resetUnwind) {
      Object.assign(unwind, { id: null, placed: false, sent: false, done: false });
      nextUnwindTick = 0;
    }
    while (lastTick < endTick) {
      const state = await host.state();
      demand(state.tick === lastTick && state.seq === lastSeq, "权威快照与已交付的 tick/seq 不一致");
      lastMarketState = state.markets;
      phases.add(state.phase);
      if (state.phase === "Continuous") {
        const completedUnwind = unwind.done;
        if (completedUnwind) Object.assign(unwind, { id: null, placed: false, sent: false, done: false });
        if (!unwind.placed && lastTick >= nextUnwindTick) {
          // 连续竞价内留在簿上的限价余量才有 OrderAccepted；不假定开盘竞价队列会发它。
          // 首日沿用原固定价；B-full 测量日由引擎按当日规则解析跌停价，避免固定价跨日越界。
          unwind.price = multiday && lastTick >= window.measurementStartTick ? "Lowest" : { Fixed: unwindPrice };
          unwind.resolvedPrice = unwind.price === "Lowest" ? lowestBuyPrice(state.markets[shanghai]) : unwindPrice;
          await submit({ PlaceLimit: { code: shanghai, side: "Buy", price: unwind.price, qty: 1000 } });
          unwind.placed = true;
        }
        if (unwind.id !== null && !unwind.sent) {
          await submit({ Cancel: { code: shanghai, id: unwind.id } });
          unwind.sent = true;
        }
        if (completedUnwind) {
          // 先完成独立的真实撤单，再用当拍允许的最高买价尝试撮合上一拍看到的卖量。
          for (const code of SCENARIO.codes) {
            const market = state.markets[code];
            demand(market, `快照缺少 ${code} 盘口`);
            if ((!playerDesks.has(stockIds.get(code)) || lastTick >= (nextPlayerTradeTick.get(code) ?? 0))
              && typeof market.best_ask === "string" && market.asks[0]?.[1] > 0) {
              await submit({ PlaceLimit: { code, side: "Buy", price: "Highest", qty: 100 } });
              nextPlayerTradeTick.set(code, lastTick + playerTradeInterval);
            }
          }
        }
      }
      await tick();
    }
  };
  await runDay(ticksPerDay);
  for (const phase of ["CallAuction", "PreOpen", "Continuous", "ClosingAuction"]) {
    demand(phases.has(phase), `未观察到交易阶段 ${phase}`);
  }
  if (unwindCompletions === 0) {
    const playerOrderFacts = trace.flatMap(({ tick, facts }) => facts.flatMap(({ event }) =>
      ((event.OrderAccepted ?? event.OrderCanceled ?? event.IntentRejected)?.account === player
        || event.Trade?.maker === player || event.Trade?.taker === player)
        ? [{ tick, event }] : [])).slice(0, 12);
    demand(false, `没有真实玩家撤单事实：${JSON.stringify({ unwind, playerOrderFacts })}`);
  }
  demand(playerDesks.size === 2 && tradedDesks.size === 2 && playerTradeCount > 1 && npcTradeCount > 0,
    `没有在两个 Desk 均观察到真实玩家成交及 NPC 参与：${JSON.stringify({
      playerDesks: [...playerDesks], tradedDesks: [...tradedDesks], playerTradeCount, npcTradeCount, inputs,
    })}`);

  const friday = await civil();
  demand(friday.boundary.settled_date === SCENARIO.startDate
    && friday.boundary.next_date === "2030-01-05" && Object.hasOwn(friday.boundary.next_status, "Closed"),
  "周五日终后没有进入闭市周六");
  const slot = await host.save({ seq: friday.to, settledDate: SCENARIO.startDate });
  const checkpoint = saveWitness(slot);
  demand(checkpoint.snapshot.tick === lastTick && checkpoint.snapshot.seq === lastSeq, "存档未绑定到已提交的周五日终游标");
  demand(checkpoint.civil_clock.settled_through === SCENARIO.startDate
    && Object.values(checkpoint.resting_orders).every((orders) => Array.isArray(orders) && orders.length === 0)
    && checkpoint.runtime_state.live_envelopes.length === 0 && checkpoint.npc_order_lifecycles.length === 0
    && checkpoint.pending_player.length === 0, "周五日终存档未释放全部在途委托、信封和待受理输入");
  const npcGroupActivity = observedNpcGroups(checkpoint, tradedAccounts, groupCount);
  demand(npcGroupActivity.every((count) => count > 0), `存在仅启动而没有真实 NPC 成交见证的组：${npcGroupActivity}`);
  if (multiday) {
    const weekend = async () => {
      const begin = trace.length;
      const closes = [];
      for (const [date, next, nextStatus] of [
        ["2030-01-05", "2030-01-06", { Closed: "Weekend" }],
        ["2030-01-06", "2030-01-07", "Trading"],
      ]) closes.push(closedDayWitness(await civil(), date, next, nextStatus));
      const baseline = await host.state();
      demand(baseline.civilDate === "2030-01-07" && baseline.phase === "CallAuction"
        && baseline.tick === lastTick && baseline.seq === lastSeq, "周一复市基线必须落在首拍前的权威游标");
      return { closedDays: closes, baseline, frames: trace.slice(begin) };
    };
    const uninterrupted = await weekend();
    const continued = uninterrupted.baseline;
    const mondaySlot = await host.save({ seq: lastSeq, settledDate: "2030-01-06" });
    const mondayCheckpoint = saveWitness(mondaySlot);
    demand(mondayCheckpoint.snapshot.tick === 60 && mondayCheckpoint.snapshot.seq === lastSeq
      && mondayCheckpoint.civil_clock.settled_through === "2030-01-06"
      && mondayCheckpoint.resting_orders && Object.values(mondayCheckpoint.resting_orders).every((orders) => Array.isArray(orders) && orders.length === 0)
      && mondayCheckpoint.runtime_state.live_envelopes.length === 0 && mondayCheckpoint.npc_order_lifecycles.length === 0
      && mondayCheckpoint.pending_player.length === 0, "周一 pre-open 存档未绑定到合法日终游标或仍持有在途事实");
    await host.restore(slot);
    const restored = await host.state();
    demand(restored.tick === checkpoint.snapshot.tick && restored.seq === checkpoint.snapshot.seq
      && restored.civilDate === "2030-01-05", "恢复没有回到该周五日终存档");
    const restoredCheckpoint = saveWitness(await host.save({ seq: friday.to, settledDate: SCENARIO.startDate }));
    lastTick = restored.tick;
    lastSeq = restored.seq;
    const restarted = await weekend();
    const replayed = restarted.baseline;
    const baselineKeys = ["tick", "seq", "civilDate", "phase", "markets"];
    const baselineView = (value) => Object.fromEntries(baselineKeys.map((key) => [key, value[key]]));
    demand(JSON.stringify(baselineView(continued)) === JSON.stringify(baselineView(replayed)),
      `自由恢复后的周一复市基线不一致：${JSON.stringify({ continued: baselineView(continued), replayed: baselineView(replayed) })}`);
    const uninterruptedEntry = fixtureFacts(typeof host.stepUnmeasured === "function"
      ? await host.stepUnmeasured() : await host.step());
    demand(uninterruptedEntry.kind === "tick" && uninterruptedEntry.tick === 61,
      "不间断路径没有独立执行周一集合竞价首拍");
    verifyAuthoritySpan(uninterruptedEntry, lastSeq);
    const uninterruptedMonday = mondayWitness(uninterruptedEntry);
    uninterrupted.frames.push(uninterruptedEntry);
    await host.restore(mondaySlot);
    const restoredMonday = await host.state();
    demand(restoredMonday.tick === 60 && restoredMonday.seq === lastSeq
      && restoredMonday.civilDate === "2030-01-07" && restoredMonday.phase === "CallAuction",
    "恢复没有回到该周一 pre-open 存档");
    lastTick = restoredMonday.tick;
    lastSeq = restoredMonday.seq;
    const restartedEntry = await tick();
    demand(JSON.stringify(uninterruptedEntry) === JSON.stringify(restartedEntry),
      `自由恢复后的周一首拍事实不一致：${JSON.stringify({ uninterrupted: uninterruptedEntry, restarted: restartedEntry })}`);
    restarted.frames.push(restartedEntry);
    uninterrupted.monday = uninterruptedMonday;
    restarted.monday = mondayWitness(restartedEntry);
    const measuredDays = [];
    for (const [endTick, settledDate, nextDate] of [
      [120, "2030-01-07", "2030-01-08"],
      [180, "2030-01-08", "2030-01-09"],
      [240, "2030-01-09", "2030-01-10"],
      [300, "2030-01-10", "2030-01-11"],
    ]) {
      const before = unwindCompletions;
      await runDay(endTick, true);
      if (unwindCompletions === before) {
        const dayFacts = trace.filter(({ tick }) => tick > endTick - ticksPerDay).flatMap(({ tick, facts }) =>
          facts.flatMap(({ event }) => event.OrderAccepted?.account === player || event.OrderCanceled?.account === player
            || event.IntentRejected?.account === player ? [{ tick, event }] : []));
        demand(false, `${settledDate} 交易日缺少真实玩家撤单：${JSON.stringify({ unwind, dayFacts, markets: lastMarketState })}`);
      }
      const day = await civil();
      demand(day.boundary.settled_date === settledDate && day.boundary.next_date === nextDate
        && day.boundary.next_status === "Trading" && day.civilDate === nextDate,
      `测量交易日日界非法：${settledDate} → ${nextDate}`);
      measuredDays.push({ tick: endTick, settledDate, nextDate });
    }
    const measuredSlot = await host.save({ seq: lastSeq, settledDate: "2030-01-10" });
    const measuredCheckpoint = saveWitness(measuredSlot);
    demand(measuredCheckpoint.snapshot.tick === 300 && measuredCheckpoint.snapshot.seq === lastSeq
      && measuredCheckpoint.civil_clock.settled_through === "2030-01-10", "最终测量日终档没有绑定周四游标");
    const finalSeq = lastSeq;
    const measuredNpcGroupActivity = observedNpcGroups(measuredCheckpoint, tradedAccounts, groupCount);
    demand(measuredNpcGroupActivity.every((count) => count > 0), "最终测量档缺少真实 NPC 成交组见证");
    await host.restore(measuredSlot);
    const measuredRestored = await host.state();
    demand(measuredRestored.tick === 300 && measuredRestored.seq === finalSeq
      && measuredRestored.civilDate === "2030-01-11", "恢复没有回到最终测量日终档");
    const measuredRestoredCheckpoint = saveWitness(await host.save({ seq: finalSeq, settledDate: "2030-01-10" }));
    lastTick = measuredRestored.tick;
    lastSeq = measuredRestored.seq;
    return {
      trace, inputs, checkpoint, restoredCheckpoint, measuredCheckpoint, measuredRestoredCheckpoint,
      continued: baselineView(continued), replayed: baselineView(replayed),
      freeRestart: { uninterrupted, restarted, measuredDays,
        calendarCheckpointTick: 60, measuredCheckpointTick: 300, bridgeTicks: 52, measuredTradingDays: 4 },
      lastTick, lastSeq, playerTradeCount, npcTradeCount, npcGroupActivity: measuredNpcGroupActivity,
    };
  }
  const advanceThroughMonday = async () => {
    const begin = trace.length;
    const closes = [];
    for (const [date, next, nextStatus] of [
      ["2030-01-05", "2030-01-06", { Closed: "Weekend" }],
      ["2030-01-06", "2030-01-07", "Trading"],
    ]) {
      closes.push(closedDayWitness(await civil(), date, next, nextStatus));
    }
    const monday = await host.state();
    demand(monday.civilDate === "2030-01-07" && monday.phase === "CallAuction"
      && monday.tick === lastTick && monday.seq === lastSeq, "周一复市基线必须落在首拍前的权威游标");
    await tick();
    return { closedDays: closes, monday: mondayWitness(trace.at(-1)), frames: trace.slice(begin) };
  };
  const uninterrupted = await advanceThroughMonday();
  const continued = trace.at(-1);
  await host.restore(slot);
  const restored = await host.state();
  demand(restored.tick === checkpoint.snapshot.tick && restored.seq === checkpoint.snapshot.seq
    && restored.civilDate === "2030-01-05", "恢复没有回到该周五日终存档");
  const restoredCheckpoint = saveWitness(await host.save({ seq: friday.to, settledDate: SCENARIO.startDate }));
  lastTick = restored.tick;
  lastSeq = restored.seq;
  const restarted = await advanceThroughMonday();
  return {
    trace, inputs, checkpoint, restoredCheckpoint, continued, replayed: trace.at(-1),
    freeRestart: { uninterrupted, restarted }, lastTick, lastSeq, playerTradeCount, npcTradeCount, npcGroupActivity,
  };
}
