import { parseDisclosureDispatch, parsePublicLibrary } from "./company/index.ts"
import { parseSavedSessionCompanies, type SavedSessionCompanies } from "./company/state.ts"
import { parseSetup } from "./market.ts"
import { parseSaveSnapshot } from "./save-snapshot.ts"
import { parseOrderState } from "./orders.ts"
import { parseBeliefBooks } from "./personal/beliefs.ts"
import { parseRetailExperienceStates } from "./personal/experience.ts"
import { parseInformationStates } from "./personal/information.ts"
import { parseHistoryReads, parsePriceMemories, parseWatchlists } from "./personal/memory.ts"
import { parsePlanBook } from "./personal/plans.ts"
import { parseActiveMinuteBars, parsePersonalTradeConfirmations, parseReceiptWatermark, parseRetainedHistory, validateRetainedHistoryCandles, type StockTickById } from "./retained-history.ts"
import { array, boolean, decimal, exact, integer, oneOf, record, SaveSchemaError, string } from "./primitives.ts"
import { u32 } from "./personal/common.ts"
import { parseReportCorrectionAmount, parseReportCorrectionDate, type CompletedReportCorrectionInput, type CorrectionJournalEntry } from "../../host/report-corrections.ts"
import { parseCivilClock } from "./civil-clock.ts"
import { parseMarketMemberships, validateMembershipAccounts } from "./market-memberships.ts"
import { parseSaveRuntime } from "./runtime-state.ts"
import { parseUrgencyPolicy } from "./urgency-policy.ts"

export type StrictSaveEnvelope = {
  readonly desk_mirrored_resting: boolean
  readonly runtime_state: ReturnType<typeof parseSaveRuntime>
  readonly setup: ReturnType<typeof parseSetup>
  readonly seed: string
  readonly snapshot: ReturnType<typeof parseSaveSnapshot>
  readonly book_next_sequences: ReturnType<typeof parseOrderState>["book_next_sequences"]
  readonly resting_orders: ReturnType<typeof parseOrderState>["resting_orders"]
  readonly price_history: ReturnType<typeof parseOrderState>["price_history"]
  readonly market_minute_closes: ReturnType<typeof parseOrderState>["market_minute_closes"]
  readonly rng_state: string
  readonly npc_attention: ReturnType<typeof parseOrderState>["npc_attention"]
  readonly retail_experience: ReturnType<typeof parseRetailExperienceStates>
  readonly npc_order_lifecycles: ReturnType<typeof parseOrderState>["npc_order_lifecycles"]
  readonly pending_player: ReturnType<typeof parseOrderState>["pending_player"]
  readonly ingress_receipt_cursors: ReturnType<typeof parseOrderState>["ingress_receipt_cursors"]
  readonly next_order_id: number
  readonly civil_clock: ReturnType<typeof parseCivilClock>
  readonly company_state: SavedSessionCompanies
  readonly report_correction_operations: Readonly<Record<string, CompletedReportCorrectionInput>>
  readonly public_library: ReturnType<typeof parsePublicLibrary>
  readonly disclosures: ReturnType<typeof parseDisclosureDispatch>
  readonly plans: ReturnType<typeof parsePlanBook>
  readonly urgency_policy: ReturnType<typeof parseUrgencyPolicy>
  readonly information_states: ReturnType<typeof parseInformationStates>
  readonly belief_books: ReturnType<typeof parseBeliefBooks>
  readonly watchlists: ReturnType<typeof parseWatchlists>
  readonly price_memories: ReturnType<typeof parsePriceMemories>
  readonly history_reads: ReturnType<typeof parseHistoryReads>
  /** B3 远程登录：市场成员关系（引擎 SaveSlot.market_memberships 镜像）。 */
  readonly market_memberships: ReturnType<typeof parseMarketMemberships>
  /** B2 保存域（W3 接入）：当日分钟K桶（StockId 数值键）。 */
  readonly market_minute_bars: ReturnType<typeof parseActiveMinuteBars>
  /** B2 保存域（W3 接入）：日结冻结的保留历史链。 */
  readonly retained_market_days: ReturnType<typeof parseRetainedHistory>
  /** B2 保存域（W3 接入）：按账户平铺的 receipt 日志与回执水位。 */
  readonly personal_trade_confirmations: ReturnType<typeof parsePersonalTradeConfirmations>
  readonly session_event_index?: number
  readonly receipt_watermark: number
  readonly etf_market_maker?: unknown
  readonly etf_custody?: unknown
  readonly stabilization_state?: unknown
  readonly day_start_tick?: number
  readonly day_index?: number
  readonly pending_day_timing?: unknown
}

const ROOT_KEYS = ["desk_mirrored_resting", "runtime_state", "setup", "seed", "snapshot", "resting_orders", "book_next_sequences", "filled_orders", "price_history", "market_minute_closes", "market_minute_bars", "retained_market_days", "personal_trade_confirmations", "receipt_watermark", "rng_state", "npc_attention", "retail_experience", "npc_order_lifecycles", "pending_player", "ingress_receipt_cursors", "next_order_id", "civil_clock", "company_state", "report_correction_operations", "public_library", "disclosures", "plans", "urgency_policy", "information_states", "belief_books", "watchlists", "price_memories", "history_reads", "market_memberships"] as const


const correctionBusinessKinds = ["SimpleRevenueAccrual", "SimpleFixedExpenseAccrual", "SimpleVariableExpenseAccrual", "CompanyDividendDeclaration", "CompanyDividendPayment", "CompanyStockDistributionCredit", "CompanyRightsOfferingSettlement", "CompanyRepurchaseCancellation", "CompanyShareReDenomination", "OpeningBalance", "LoanDisbursement", "LoanRepayment", "CashRevenue", "CreditSale", "ReceivableCollection", "CashExpense", "InterestAccrual", "InterestPayment", "TaxAccrual", "TaxPayment", "Depreciation", "CustomerDeposit", "CustomerWithdrawal", "LoanIssued", "LoanPrincipalCollected", "LoanInterestAccrued", "LoanInterestCollected", "DepositInterestAccrued", "DepositInterestPaid", "FeeAndCommissionEarned", "CreditImpairment", "LoanWriteOff", "WriteOffRecovery", "LandAcquisition", "DevelopmentCostIncurred", "PresaleCollection", "RealEstateDelivery", "FinalPaymentCollected", "BorrowingCostCapitalized", "DevelopmentImpairment", "InsurancePremiumAccrued", "InsurancePremiumCollected", "InsuranceServiceRevenue", "InsuranceFinance", "InsuranceLossComponent", "InsuranceClaimIncurred", "InsuranceClaimPaid"] as const

type CorrectionJournalLine = CorrectionJournalEntry["lines"][number]

function parseCorrectionJournalLine(value: unknown, path: string): CorrectionJournalLine {
  const line = record(value, path)
  exact(line, ["account", "side", "amount"], path)
  return { account: string(line.account, `${path}.account`), side: oneOf(line.side, `${path}.side`, ["Debit", "Credit"] as const), amount: parseReportCorrectionAmount(line.amount, `${path}.amount`) }
}

function parseCorrectionJournalEntry(value: unknown, path: string): CorrectionJournalEntry {
  const entry = record(value, path)
  exact(entry, ["source", "date", "kind", "cash_flow", "lines"], path)
  return {
    source: integer(entry.source, `${path}.source`, 0),
    date: parseReportCorrectionDate(entry.date, `${path}.date`),
    kind: oneOf(entry.kind, `${path}.kind`, correctionBusinessKinds),
    cash_flow: oneOf(entry.cash_flow, `${path}.cash_flow`, ["Operating", "Investing", "Financing", "NonCash"] as const),
    lines: array(entry.lines, `${path}.lines`).map((line, index) => parseCorrectionJournalLine(line, `${path}.lines[${index}]`)),
  }
}

function parseCompanyReportCorrection(value: unknown, path: string): CompletedReportCorrectionInput["request"] {
  const request = record(value, path)
  exact(request, ["operation_id", "company", "supersedes", "entries", "reason"], path)
  return {
    operation_id: string(request.operation_id, `${path}.operation_id`),
    company: u32(request.company, `${path}.company`),
    supersedes: u32(request.supersedes, `${path}.supersedes`),
    entries: array(request.entries, `${path}.entries`).map((entry, index) => parseCorrectionJournalEntry(entry, `${path}.entries[${index}]`)),
    reason: string(request.reason, `${path}.reason`),
  }
}

function parseCompletedReportCorrection(value: unknown, path: string): CompletedReportCorrectionInput {
  const completed = record(value, path)
  exact(completed, ["request", "publications", "committed_at"], path)
  const request = parseCompanyReportCorrection(completed.request, `${path}.request`)
  const committedAt = record(completed.committed_at, `${path}.committed_at`)
  exact(committedAt, ["date", "second_of_day"], `${path}.committed_at`)
  const publications = array(completed.publications, `${path}.publications`).map((publication, index) => u32(publication, `${path}.publications[${index}]`))
  const secondOfDay = integer(committedAt.second_of_day, `${path}.committed_at.second_of_day`, 0)
  if (secondOfDay > 86_399) throw new SaveSchemaError(`${path}.committed_at.second_of_day`, "必须小于一天的秒数")
  return {
    request,
    publications,
    committed_at: { date: parseReportCorrectionDate(committedAt.date, `${path}.committed_at.date`), second_of_day: secondOfDay },
  }
}

function parseReportCorrectionOperations(value: unknown): Readonly<Record<string, CompletedReportCorrectionInput>> {
  const operations = record(value, "report_correction_operations")
  const result: [string, CompletedReportCorrectionInput][] = []
  for (const [identity, operation] of Object.entries(operations)) {
    const path = `report_correction_operations.${JSON.stringify(identity)}`
    const parsed = parseCompletedReportCorrection(operation, path)
    if (identity !== parsed.request.operation_id) throw new SaveSchemaError(path, "键必须与 request.operation_id 一致")
    result.push([identity, parsed])
  }
  return Object.fromEntries(result)
}

// 只读取根字段与 seed，不遍历持仓、委托明细和历史正文。
export function checkSaveHeader(root: Readonly<Record<string, unknown>>): string {
  // T3 批四（引擎 ADR-0042 §9.6 选项甲）：跨 tick `pending_npc` 载体删除——
  // 携带该键的存档是旧格式，显式拒绝（镜像引擎解码边界 fault2100；不静默
  // 丢键）。根节点 exact 检查本会拒绝未知键，此处先给出精确错误信息。
  if ("pending_npc" in root) {
    throw new Error("旧格式存档（含 pending_npc 键）不被当前版本接受：请用当前引擎重新生成存档")
  }
  const allowedRootKeys = [
    ...ROOT_KEYS,
    ...("session_event_index" in root ? ["session_event_index"] : []),
    ...("etf_market_maker" in root ? ["etf_market_maker"] : []),
    ...("etf_custody" in root ? ["etf_custody"] : []),
    ...("stabilization_state" in root ? ["stabilization_state"] : []),
    ...("day_start_tick" in root ? ["day_start_tick"] : []),
    ...("day_index" in root ? ["day_index"] : []),
    ...("pending_day_timing" in root ? ["pending_day_timing"] : []),
  ]
  exact(root, allowedRootKeys, "根节点")
  return decimal(root.seed, "seed")
}

export function parseStrictSaveEnvelope(value: unknown): StrictSaveEnvelope {
  const root = record(value, "根节点")
  const seed = checkSaveHeader(root)
  const order = parseOrderState(root)
  const setup = parseSetup(root.setup, "setup")
  if (setup.simulation_policy_id !== "a-share-simulation") {
    throw new Error(`存档 setup.simulation_policy_id 必须为 a-share-simulation，实际为 ${JSON.stringify(setup.simulation_policy_id)}`)
  }
  const snapshot = parseSaveSnapshot(root.snapshot, "snapshot")
  const sessionEventIndex = "session_event_index" in root ? integer(root.session_event_index, "session_event_index", 0) : undefined
  if (sessionEventIndex !== undefined && sessionEventIndex > snapshot.seq) throw new SaveSchemaError("session_event_index", "不能超过快照序号")
  const company_state = parseSavedSessionCompanies(root.company_state, setup)
  const report_correction_operations = parseReportCorrectionOperations(root.report_correction_operations)
  const public_library = parsePublicLibrary(root.public_library)
  const selectedReportSource = "LegacyOperations" in company_state ? "SimulationAccounting" : "SimpleGenerated"
  for (const [index, report] of public_library.reports.entries()) {
    if (report.source !== selectedReportSource) throw new SaveSchemaError(`public_library.reports[${index}].source`, "必须来自当前 selected 公司权威")
  }
  // ADR 0041：引擎按代码升序为证券分配 StockId（0..n），存档 wire 的股票 map 键是
  // id 的字符串形态。cross-check 用存档自带 setup 推导期望 id 键集合（代码串不出现在键位）。
  const expectedStockIdKeys = [...setup.stocks.map((stock) => stock.code)].sort().map((_, index) => String(index))
  exact(order.book_next_sequences, expectedStockIdKeys, "book_next_sequences (setup.stocks→StockId)")
  exact(order.book_next_sequences, Object.keys(snapshot.markets), "book_next_sequences (snapshot.markets)")
  // B3 远程登录：成员关系 schema 校验+账户集合恰好校验（与引擎 fault2020
  // 域同语义——web 严格 parser 不放宽）。
  const market_memberships = parseMarketMemberships(root.market_memberships)
  validateMembershipAccounts(market_memberships, setup, snapshot)
  const runtime_state = parseSaveRuntime(root.runtime_state)
  exact(runtime_state.book_public_cutoff_sequences, expectedStockIdKeys, "runtime_state.book_public_cutoff_sequences (setup.stocks→StockId)")
  for (const [code, cutoff] of Object.entries(runtime_state.book_public_cutoff_sequences)) {
    if (BigInt(cutoff) > BigInt(order.book_next_sequences[code])) {
      throw new Error(`存档 runtime_state.book_public_cutoff_sequences.${code} 超过 book_next_sequences`)
    }
  }
  exact(root.history_reads as Record<string, unknown>, Object.keys(snapshot.accounts), "history_reads (snapshot.accounts)")
  // B2 保存域（W3 接入）：StockId→tick 目录（id=setup 代码升序下标，ADR 0041）；
  // 保留链日期连续覆盖 settled_through；已结算日K独立校验，旧档非空分钟累计仍逐位核对；receipt 归属
  // 与水位单调。缺任一字段的 JSON 不是当前 schema 合法存档（exact 已拒）。
  const stocksById: StockTickById = expectedStockIdKeys.map((id, index) => {
    const stock = [...setup.stocks].sort((left, right) => left.code.localeCompare(right.code))[index]!
    return { id, tick: stock.tick }
  })
  const stockConfig = { auction_ticks: setup.auction_ticks, closing_auction_ticks: setup.closing_auction_ticks }
  const clock = parseCivilClock(root.civil_clock)
  const marketMinuteBars = parseActiveMinuteBars(root.market_minute_bars, "market_minute_bars", stocksById, stockConfig)
  const retainedDays = parseRetainedHistory(root.retained_market_days, { stocks: stocksById, start_date: setup.start_date, settled_through: clock.settled_through, ...stockConfig })
  validateRetainedHistoryCandles(retainedDays, snapshot.daily_candles)
  const tradeConfirmations = parsePersonalTradeConfirmations(root.personal_trade_confirmations)
  for (const [account, rows] of Object.entries(tradeConfirmations)) {
    const path = `personal_trade_confirmations.${account}`
    if (!Object.hasOwn(snapshot.accounts, account)) throw new Error(`存档 ${path} 账户不存在`)
    for (const [index, row] of rows.entries()) {
      if (!Object.hasOwn(snapshot.markets, row.stock) || row.civil_date < setup.start_date || row.civil_date > clock.current_date) throw new Error(`存档 ${path}[${index}] 证券或成交自然日不属于当前会话`)
    }
  }
  const receiptWatermark = parseReceiptWatermark(root.receipt_watermark, tradeConfirmations)
  return { ...(sessionEventIndex === undefined ? {} : { session_event_index: sessionEventIndex }), ...("etf_market_maker" in root ? { etf_market_maker: root.etf_market_maker } : {}), ...("etf_custody" in root ? { etf_custody: root.etf_custody } : {}), ...("stabilization_state" in root ? { stabilization_state: root.stabilization_state } : {}), ...("day_start_tick" in root && root.day_start_tick !== undefined ? { day_start_tick: integer(root.day_start_tick, "day_start_tick", 0) } : {}), ...("day_index" in root && root.day_index !== undefined ? { day_index: integer(root.day_index, "day_index", 0) } : {}), ...("pending_day_timing" in root ? { pending_day_timing: root.pending_day_timing } : {}), desk_mirrored_resting: boolean(root.desk_mirrored_resting, "desk_mirrored_resting"), runtime_state, setup, seed, snapshot, ...order, retail_experience: parseRetailExperienceStates(root.retail_experience), civil_clock: clock, company_state, report_correction_operations, public_library, disclosures: parseDisclosureDispatch(root.disclosures), plans: parsePlanBook(root.plans), urgency_policy: parseUrgencyPolicy(root.urgency_policy), information_states: parseInformationStates(root.information_states), belief_books: parseBeliefBooks(root.belief_books), watchlists: parseWatchlists(root.watchlists), price_memories: parsePriceMemories(root.price_memories), history_reads: parseHistoryReads(root.history_reads), market_memberships, market_minute_bars: marketMinuteBars, retained_market_days: retainedDays, personal_trade_confirmations: tradeConfirmations, receipt_watermark: receiptWatermark }
}
