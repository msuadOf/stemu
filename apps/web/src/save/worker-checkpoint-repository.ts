import { IndexedDbSaveStorage, historyRange } from "./indexed-db-save-repository.ts";
import { decompressArchive, fullArchiveJson, historyPages, unpackArchive, type HistoryPages, type PackedQuickStart } from "./quick-start.ts";
import { OrderedIndexedDbWrite } from "../../../../packages/libos/browser/ordered-indexeddb-write.ts";
import { HISTORY_PREFIX, QUICK_SAVE_KEY, SAVE_DATABASE, SAVE_OBJECT_STORE } from "./save-storage-keys.ts";

const LEASE_KEY = QUICK_SAVE_KEY + ":writer";
type WriterRecord = { readonly lease: string; readonly seq: string };

// 预演与普通写入共用 writer 身份及递增水位。只有交付时才把暂存正文发布到快速槽。
type InitializingWriter = WriterRecord & { readonly initializing: true; readonly candidate?: PackedQuickStart };

function isInitializing(value: unknown): value is InitializingWriter {
  return typeof value === "object" && value !== null && "initializing" in value && value.initializing === true;
}

function seriesRange(series: string): IDBKeyRange {
  const prefix = HISTORY_PREFIX + series + ":";
  return IDBKeyRange.bound(prefix, prefix + "\uffff");
}

export async function beginInitialization(factory: IDBFactory, lease: string): Promise<void> {
  const storage = new OrderedIndexedDbWrite(factory, SAVE_DATABASE, SAVE_OBJECT_STORE);
  try {
    const applied = await storage.change(LEASE_KEY, previous => {
      // 新库在 activate 时还没有 writer，已有库只能在本局第一次日结之前进入预演。
      const current = previous as WriterRecord | undefined;
      if (current !== undefined && (current.lease !== lease || current.seq !== "-1" || isInitializing(current))) return null;
      return [[LEASE_KEY, { lease, seq: "-1", initializing: true }]];
    });
    if (!applied) throw new Error("无法开始预演，快速槽写入租约已换代或本局已有日结");
  } finally {
    await storage.close();
  }
}

export async function commitInitialization(factory: IDBFactory, lease: string, sequence: bigint): Promise<void> {
  const storage = new OrderedIndexedDbWrite(factory, SAVE_DATABASE, SAVE_OBJECT_STORE);
  try {
    // 查询原游标后再以租约和序号作条件提交。换局或删除会同时撤销本租约。
    let obsolete: IDBKeyRange | undefined;
    await storage.change(QUICK_SAVE_KEY, previous => {
      const pages = (previous as PackedQuickStart | undefined)?.receiptPages;
      if (pages && "series" in pages && pages.series !== lease) obsolete = seriesRange(pages.series);
      return null;
    });
    const applied = await storage.change(LEASE_KEY, previous => {
      if (!isInitializing(previous) || previous.lease !== lease || !previous.candidate
          || previous.seq !== sequence.toString()) return null;
      return [[LEASE_KEY, { lease, seq: previous.seq }], [QUICK_SAVE_KEY, previous.candidate]];
    }, obsolete);
    if (!applied) throw new Error("预演提交失败，快速槽写入租约或日结序号已变化");
  } finally {
    await storage.close();
  }
}

export function chooseCheckpointWrite(previous: unknown, lease: string, sequence: bigint, body: string | PackedQuickStart, allowInitialClaim = false) {
  if (previous === undefined) {
    if (!allowInitialClaim) return null;
  } else {
    if (previous === null || typeof previous !== "object" || !("lease" in previous) || !("seq" in previous)
      || typeof previous.lease !== "string" || typeof previous.seq !== "string" || !/^(-1|0|[1-9][0-9]*)$/.test(previous.seq)) {
      throw new Error("快速存档的 writer lease 不可读");
    }
    if (previous.lease !== lease || sequence <= BigInt(previous.seq)) return null;
  }
  const next: WriterRecord = { lease, seq: sequence.toString() };
  return [[LEASE_KEY, next], [QUICK_SAVE_KEY, body]] as const;
}

type ArchiveChunks = Iterable<Uint8Array<ArrayBuffer>>;

async function compress(chunks: ArchiveChunks | Blob): Promise<Blob> {
  if (chunks instanceof Blob) return chunks;
  const source = chunks[Symbol.iterator]();
  const input = new ReadableStream<Uint8Array<ArrayBuffer>>({
    pull(controller) {
      const chunk = source.next();
      if (chunk.done) controller.close();
      else controller.enqueue(chunk.value);
    },
  });
  // 直接消费 gzip 输出，避免 Response.blob 将本地流错误折叠成 Failed to fetch。
  const reader = input.pipeThrough(new CompressionStream("gzip")).getReader();
  const parts: BlobPart[] = [];
  while (true) {
    const { done, value } = await reader.read();
    if (done) return new Blob(parts);
    parts.push(value);
  }
}

export async function loadHistory(factory: IDBFactory, pages: HistoryPages): Promise<readonly Blob[]> {
  const storage = new IndexedDbSaveStorage(factory);
  try {
    return await historyPages(pages, cursor => storage.readHistory(cursor));
  } finally {
    await storage.close();
  }
}

export class WorkerCheckpointRepository {
  private readonly storage: OrderedIndexedDbWrite;
  private readonly factory: IDBFactory;
  private readonly lease: string;
  private readonly afterCompression?: () => Promise<void>;
  private allowInitialClaim = false;
  private pages: HistoryPages;
  private tail?: Blob;
  private staged = false;
  constructor(factory: IDBFactory, lease: string, afterCompression?: () => Promise<void>, initialPages: HistoryPages = []) {
    this.pages = initialPages;
    this.factory = factory;
    this.lease = lease;
    this.afterCompression = afterCompression;
    this.storage = new OrderedIndexedDbWrite(factory, SAVE_DATABASE, SAVE_OBJECT_STORE);
  }

  async activate(): Promise<void> {
    // 不存在的快速槽在首份实际存档中被原子认领，启动不写空库。
    this.allowInitialClaim = !(await this.factory.databases()).some(database => database.name === SAVE_DATABASE);
    const value: WriterRecord = { lease: this.lease, seq: "-1" };
    const pages = this.pages;
    if ("series" in pages) {
      // 加载正文到启动 Worker 之间可能已换局。旧游标引用的页已随新局清除。
      const claimed = !this.allowInitialClaim && await this.storage.change(QUICK_SAVE_KEY, previous => {
        const current = (previous as PackedQuickStart | undefined)?.receiptPages;
        if (!current || !("series" in current) || current.series !== pages.series || current.length !== pages.length) return null;
        return [[LEASE_KEY, value]];
      });
      if (!claimed) throw new Error("快速槽历史已被替换，请重新选择存档");
      return;
    }
    if (this.allowInitialClaim) return;
    await this.storage.change(LEASE_KEY, () => [[LEASE_KEY, value]]);
  }

  async close(): Promise<void> {
    try {
      if (this.staged) {
        await this.storage.change(LEASE_KEY, previous => {
          if (!isInitializing(previous) || previous.lease !== this.lease) return null;
          return [[LEASE_KEY, { lease: this.lease, seq: previous.seq }]];
        }, seriesRange(this.lease));
      }
    } finally {
      await this.storage.close();
    }
  }

  // Blob 是 WASM 已完成的 gzip 正文，字节迭代器传入原始 UTF-8 JSON。
  async writeJson(sequence: bigint, source: ArchiveChunks | Blob, { setup, seed }: Pick<PackedQuickStart, "setup" | "seed">, receipts?: ArchiveChunks | Blob): Promise<boolean> {
    let stage = "压缩存档正文";
    try {
      const compressed = await compress(source);
      stage = "压缩日终历史页";
      const receiptTail = receipts && !(Array.isArray(receipts) && receipts.length === 0)
        ? await compress(receipts) : undefined;
      stage = "提交 IndexedDB 快速槽";
      await this.afterCompression?.();
      // 继续游戏时最后一页仍在恢复正文内，首次日结重新冻结它。只迁移旧格式的独立页。
      const previousPages = this.pages;
      const cursor = "series" in previousPages ? previousPages : { series: this.lease, length: 0 };
      const append = "series" in previousPages ? [] : [...previousPages];
      if (this.tail) append.push(this.tail);
      const receiptPages = { series: cursor.series, length: cursor.length + append.length };
      const body = { setup, seed, compressed, receiptPages, receiptTail, lease: this.lease, seq: sequence.toString() };
      // 首日清理范围在事务发起前确定，事务内再次校验，防止先读后写期间模式变化。
      let clearHistory = !("series" in previousPages);
      if (clearHistory) {
        // 空库预演会经 beginInitialization 创建并认领数据库。其后租约缺失代表已删除，
        // 不能把旧的首写许可沿用到一个已经存在的库。
        if (this.allowInitialClaim && (await this.factory.databases()).some(db => db.name === SAVE_DATABASE)) {
          this.allowInitialClaim = false;
        }
        await this.storage.change(LEASE_KEY, previous => {
          if (isInitializing(previous)) {
            clearHistory = false;
            this.allowInitialClaim = false;
          }
          return null;
        });
      }
      const applied = await this.storage.change(LEASE_KEY, previous => {
        const writes = chooseCheckpointWrite(previous, this.lease, sequence, body, this.allowInitialClaim);
        if (!writes) return null;
        const pages = append.map((page, index) => [`${HISTORY_PREFIX}${cursor.series}:${cursor.length + index}`, page] as const);
        if (isInitializing(previous)) {
          if (clearHistory || cursor.series !== this.lease) return null;
          this.staged = true;
          return [[LEASE_KEY, { ...writes[0][1], initializing: true, candidate: body }], ...pages];
        }
        return [...writes, ...pages];
      }, clearHistory ? historyRange() : undefined);
      if (applied) {
        this.allowInitialClaim = false;
        this.pages = receiptPages;
        this.tail = receiptTail;
      }
      return applied;
    } catch (error) {
      throw new Error(`写入浏览器存档失败：${error instanceof Error ? error.message : String(error)}（${stage}，seq ${sequence}）`, { cause: error });
    }
  }
}

// 从同一条快速槽记录取正文和身份，避免在两次异步读取之间串到另一个存档。
async function readCheckpoint(factory: IDBFactory, lease: string, sequence: bigint): Promise<PackedQuickStart> {
  const storage = new IndexedDbSaveStorage(factory);
  try {
    const body = await storage.getItem(QUICK_SAVE_KEY);
    if (!body || typeof body === "string" || !("lease" in body) || body.lease !== lease) {
      throw new Error("快速槽已被替换或缺少当前写者的存档");
    }
    if (!("seq" in body) || body.seq !== sequence.toString()) throw new Error("快速槽序号已变化");
    return body;
  } finally {
    await storage.close();
  }
}

export async function readArchivedSlot(factory: IDBFactory, lease: string, sequence: bigint): Promise<unknown> {
  return unpackArchive(await readCheckpoint(factory, lease, sequence), cursor => loadHistory(factory, cursor));
}

export async function readArchivedJson(factory: IDBFactory, lease: string, sequence: bigint): Promise<string> {
  return fullArchiveJson(await readCheckpoint(factory, lease, sequence), cursor => loadHistory(factory, cursor));
}

export async function readReceiptPages(factory: IDBFactory, lease: string, sequence: bigint): Promise<readonly Blob[]> {
  const body = await readCheckpoint(factory, lease, sequence);
  const pages = await loadHistory(factory, body.receiptPages ?? []);
  return body.receiptTail ? [...pages, body.receiptTail] : pages;
}

/**
 * 将用户点击切换的 tick 粒度配置直接写入当前浏览器快速存档（仅更新 `pending_day_timing`，
 * 不篡改日终快照正文与账务守恒）；若当前尚未落盘任何快速存档则返回 `false`。
 */
export async function patchQuickArchivePendingDayTiming(
  factory: IDBFactory,
  timing: { readonly ticks_per_day: number; readonly auction_ticks: number; readonly closing_auction_ticks: number },
): Promise<boolean> {
  const storage = new IndexedDbSaveStorage(factory);
  let raw: unknown;
  try {
    raw = await storage.getItem(QUICK_SAVE_KEY);
  } finally {
    await storage.close();
  }
  if (raw === undefined || raw === null) return false;

  const normalizePending = (slot: Record<string, unknown>): Record<string, unknown> => {
    const setup = slot.setup as { ticks_per_day?: number; auction_ticks?: number; closing_auction_ticks?: number } | undefined;
    const sameAsSetup = setup !== undefined
      && setup.ticks_per_day === timing.ticks_per_day
      && setup.auction_ticks === timing.auction_ticks
      && setup.closing_auction_ticks === timing.closing_auction_ticks;
    return {
      ...slot,
      pending_day_timing: sameAsSetup ? null : {
        ticks_per_day: timing.ticks_per_day,
        auction_ticks: timing.auction_ticks,
        closing_auction_ticks: timing.closing_auction_ticks,
      },
    };
  };

  if (typeof raw === "string") {
    const updatedJson = JSON.stringify(normalizePending(JSON.parse(raw) as Record<string, unknown>));
    const writer = new OrderedIndexedDbWrite(factory, SAVE_DATABASE, SAVE_OBJECT_STORE);
    try {
      return await writer.change(QUICK_SAVE_KEY, previous => (previous === raw ? [[QUICK_SAVE_KEY, updatedJson]] : null));
    } finally {
      await writer.close();
    }
  }

  if (typeof raw !== "object" || !("compressed" in raw) || !((raw as PackedQuickStart).compressed instanceof Blob)) {
    return false;
  }
  const packed = raw as PackedQuickStart & { readonly lease?: string; readonly seq?: string };
  const json = await decompressArchive(packed.compressed);
  const updatedSlot = normalizePending(JSON.parse(json) as Record<string, unknown>);
  const updatedBytes = new TextEncoder().encode(JSON.stringify(updatedSlot));
  const updatedCompressed = await compress([updatedBytes]);
  const nextBody = { ...packed, compressed: updatedCompressed };

  const writer = new OrderedIndexedDbWrite(factory, SAVE_DATABASE, SAVE_OBJECT_STORE);
  try {
    return await writer.change(QUICK_SAVE_KEY, previous => {
      if (previous === undefined || previous === null || typeof previous !== "object") return null;
      const prev = previous as { readonly lease?: string; readonly seq?: string };
      if (prev.lease !== packed.lease || prev.seq !== packed.seq) return null;
      return [[QUICK_SAVE_KEY, nextBody]];
    });
  } finally {
    await writer.close();
  }
}
