import { fullArchiveJson, unpackArchive, decodeQuickStart, type ReadHistory, type QuickStart, type PackedQuickStart } from "./quick-start.ts";
import { parseSaveSlot } from "./save-schema.ts";
import type { StrictSaveEnvelope } from "./schema/root.ts";
import { parseSaveJson } from "./save-schema.ts";

interface KeyValueStorage {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

export interface AsyncSaveStorage {
  readHistory?: ReadHistory;
  getItem(key: string): string | null | Promise<string | PackedQuickStart | null>;
  setItem(key: string, value: string, isCurrent: () => boolean): boolean | Promise<boolean>;
}

export interface SaveCompressionCodec {
  encode(text: string): Promise<string>
  decode(text: string): Promise<string>
}

export class CompressedSaveRepository {
  private readonly storage: AsyncSaveStorage
  private readonly key: string
  private readonly codec: SaveCompressionCodec

  constructor(storage: AsyncSaveStorage, codec: SaveCompressionCodec, key = "stock-game-save") {
    this.storage = storage
    this.key = key
    this.codec = codec
  }

  async save(slot: unknown, isCurrent: () => boolean = () => true): Promise<boolean> {
    let parsed: StrictSaveEnvelope
    try {
      parsed = parseSaveSlot(slot)
    } catch (error) {
      throw new Error(`写入浏览器存档失败：${error instanceof Error ? error.message : String(error)}`)
    }
    return this.saveParsed(parsed, isCurrent)
  }

  // 调用方须先在边界完成 parseSaveSlot；此处不得再次遍历或校验已解析存档。
  async saveParsed(slot: StrictSaveEnvelope, isCurrent: () => boolean = () => true): Promise<boolean> {
    try {
      const compressed = await this.codec.encode(JSON.stringify(slot))
      if (!isCurrent()) return false;
      return await this.storage.setItem(this.key, `gzip:${compressed}`, isCurrent)
    } catch (error) {
      throw new Error(`写入浏览器存档失败：${error instanceof Error ? error.message : String(error)}`)
    }
  }

  async load(): Promise<StrictSaveEnvelope | null> {
    const body = await this.readBody()
    if (body === null || typeof body === "string") return body === null ? null : parseSaveJson(body)
    return parseSaveSlot(await unpackArchive(body, this.storage.readHistory))
  }

  async loadJson(): Promise<string | null> {
    const body = await this.readBody()
    if (body === null || typeof body === "string") return body
    return fullArchiveJson(body, this.storage.readHistory)
  }

  async loadQuickStart(): Promise<QuickStart | PackedQuickStart | null> {
    const body = await this.readBody()
    return typeof body === "string" ? decodeQuickStart(body) : body
  }

  private async readBody(): Promise<string | PackedQuickStart | null> {
    let raw: string | PackedQuickStart | null
    try {
      raw = await this.storage.getItem(this.key)
    } catch (error) {
      throw new Error(`读取浏览器存档失败：${error instanceof Error ? error.message : String(error)}`)
    }
    if (typeof raw !== "string") return raw
    if (!raw.startsWith("gzip:")) throw new Error("浏览器存档格式无效：缺少 gzip: 前缀")
    let json: string
    try {
      json = await this.codec.decode(raw.slice("gzip:".length))
    } catch (error) {
      throw new Error(`解压浏览器存档失败：${error instanceof Error ? error.message : String(error)}`)
    }
    return json
  }
}

export class CompressedLocalStorageSaveRepository extends CompressedSaveRepository {
  constructor(storage: KeyValueStorage, codec: SaveCompressionCodec, key = "stock-game-save") {
    super({
      getItem: (name) => storage.getItem(name),
      setItem: (name, value, isCurrent) => {
        if (!isCurrent()) return false;
        storage.setItem(name, value);
        return true;
      },
    }, codec, key);
  }
}
