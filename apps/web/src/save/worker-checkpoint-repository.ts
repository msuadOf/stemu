import { IndexedDbSaveStorage } from "./indexed-db-save-repository.ts";
import { fullArchiveJson, unpackArchive, type PackedQuickStart } from "./quick-start.ts";
import { OrderedIndexedDbWrite } from "../../../../packages/libos/browser/ordered-indexeddb-write.ts";
import { QUICK_SAVE_KEY, SAVE_DATABASE, SAVE_OBJECT_STORE } from "./save-storage-keys.ts";

const LEASE_KEY = QUICK_SAVE_KEY + ":writer";
type WriterRecord = { readonly lease: string; readonly seq: string };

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

async function compress(chunks: readonly Uint8Array<ArrayBuffer>[]): Promise<Blob> {
  // 直接按顺序压缩 UTF-8 字节，避免拼接整档字符串或再复制一份未压缩的 Blob。
  let index = 0;
  const input = new ReadableStream<Uint8Array<ArrayBuffer>>({
    pull(controller) {
      if (index === chunks.length) controller.close();
      else controller.enqueue(chunks[index++]);
    },
  });
  return new Response(input.pipeThrough(new CompressionStream("gzip"))).blob();
}

function priorPages(body: PackedQuickStart): readonly Blob[] {
  const pages = body.receiptPages ?? [];
  return body.receiptTail ? [...pages, body.receiptTail] : pages;
}

export class WorkerCheckpointRepository {
  private readonly storage: OrderedIndexedDbWrite;
  private readonly factory: IDBFactory;
  private readonly lease: string;
  private readonly afterCompression?: () => Promise<void>;
  private allowInitialClaim = false;
  private lastStored?: bigint;
  private initialPages: readonly Blob[];
  constructor(factory: IDBFactory, lease: string, afterCompression?: () => Promise<void>, initialPages: readonly Blob[] = []) {
    this.initialPages = initialPages;
    this.factory = factory;
    this.lease = lease;
    this.afterCompression = afterCompression;
    this.storage = new OrderedIndexedDbWrite(factory, SAVE_DATABASE, SAVE_OBJECT_STORE);
  }

  async activate(): Promise<void> {
    // 不存在的快速槽在首份实际存档中被原子认领，启动不写空库。
    this.allowInitialClaim = !(await this.factory.databases()).some(database => database.name === SAVE_DATABASE);
    if (this.allowInitialClaim) return;
    const value: WriterRecord = { lease: this.lease, seq: "-1" };
    await this.storage.change(LEASE_KEY, () => [[LEASE_KEY, value]]);
  }

  close(): Promise<void> { return this.storage.close(); }

  async writeJson(sequence: bigint, chunks: readonly Uint8Array<ArrayBuffer>[], { setup, seed }: Pick<PackedQuickStart, "setup" | "seed">, receipts: readonly Uint8Array<ArrayBuffer>[] = []): Promise<boolean> {
    try {
      const compressed = await compress(chunks);
      const receiptTail = receipts.length ? await compress(receipts) : undefined;
      const receiptPages = this.lastStored === undefined ? this.initialPages
        : priorPages(await readCheckpoint(this.factory, this.lease, this.lastStored));
      await this.afterCompression?.();
      const body = { setup, seed, compressed, receiptPages, receiptTail, lease: this.lease, seq: sequence.toString() };
      const applied = await this.storage.change(LEASE_KEY, previous => chooseCheckpointWrite(previous, this.lease, sequence, body, this.allowInitialClaim));
      if (applied) {
        this.allowInitialClaim = false;
        this.lastStored = sequence;
        this.initialPages = [];
      }
      return applied;
    } catch (error) {
      throw new Error(`写入浏览器存档失败：${error instanceof Error ? error.message : String(error)}`, { cause: error });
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
  return unpackArchive(await readCheckpoint(factory, lease, sequence));
}

export async function readArchivedJson(factory: IDBFactory, lease: string, sequence: bigint): Promise<string> {
  return fullArchiveJson(await readCheckpoint(factory, lease, sequence));
}

export async function readReceiptPages(factory: IDBFactory, lease: string, sequence: bigint): Promise<readonly Blob[]> {
  return priorPages(await readCheckpoint(factory, lease, sequence));
}
