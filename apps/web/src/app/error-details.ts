import type { HostFailure } from "../host/host-update.ts";

export type FeedbackClipboard = { writeText: (text: string) => Promise<void> };
export type FeedbackCopyStatus = {
  readonly kind: "copying" | "copied" | "failed";
  readonly message: string;
};

// Error 的 stack 和 cause 通常不可枚举，普通 JSON.stringify 会丢掉它们。
function diagnosticDetails(value: unknown, seen = new Set<object>()): unknown {
  if (value === null || typeof value !== "object") return typeof value === "bigint" ? String(value) : value;
  if (seen.has(value)) return "[循环引用]";
  seen.add(value);
  try {
    if (Array.isArray(value)) return value.map(item => diagnosticDetails(item, seen));
    const fields = Object.getOwnPropertyDescriptors(value);
    const result = Object.fromEntries(Object.entries(fields).map(([key, field]) =>
      [key, "value" in field ? diagnosticDetails(field.value, seen) : "[访问器]"]));
    if (value instanceof Error) {
      if (!fields.name) result.name = value.name;
      // V8 可能按需生成 stack，生成时会读取 name 和 message。
      if (fields.stack?.get && !fields.message?.get && !fields.name?.get) result.stack = value.stack;
    }
    return result;
  } catch (error) {
    return `[详情读取失败：${String(error)}]`;
  } finally {
    seen.delete(value);
  }
}

function detailsText(value: unknown): string {
  return value == null ? "未提供" : JSON.stringify(diagnosticDetails(value), null, 2);
}

export function errorLocation(value: unknown): string {
  if (!value || typeof value !== "object") return "";
  try {
    if ("filename" in value && "lineno" in value) {
      return String(value.filename) + ":" + String(value.lineno) + ("colno" in value ? ":" + String(value.colno) : "");
    }
    return "stack" in value && typeof value.stack === "string" ? value.stack : "";
  } catch (error) {
    return "无法读取错误位置：" + String(error);
  }
}

export function buildErrorFeedback(error: string | HostFailure, startupLog: readonly string[] = [], progress?: string): string {
  const failure = typeof error === "string" ? null : error;
  const recovery = failure?.recoverable === true
    ? "宿主声明可恢复（不保证刷新可解决）"
    : failure?.recoverable === false ? "不可直接恢复" : "未知";
  const actions = failure?.recoveryActions;
  return [
    "股票游戏错误反馈",
    `错误码：${failure === null ? "未提供" : failure.code}`,
    `位置：${failure === null ? "未提供" : failure.where}`,
    `错误：${typeof error === "string" ? error : error.message}`,
    ...(progress ? ["页面最后进度：" + progress] : []),
    `原因链：${detailsText(failure?.cause)}`,
    `上下文：${detailsText(failure?.context)}`,
    `恢复能力：${recovery}`,
    `宿主建议动作：${actions === null || actions === undefined || actions.length === 0 ? "未提供" : actions.join("；")}`,
    ...(startupLog.length ? ["启动记录", ...startupLog] : []),
    "反馈方式：复制此详情并附上触发操作。",
    "刷新前注意：日内进度未保存，仅自然日日结成功后更新存档。刷新不保证恢复当前日内进度。",
  ].join("\n");
}

export async function copyErrorFeedback(
  error: string | HostFailure,
  report: (status: FeedbackCopyStatus) => void,
  clipboard?: FeedbackClipboard | null,
  startupLog?: readonly string[],
  progress?: string,
): Promise<void> {
  report({ kind: "copying", message: "正在复制错误反馈…" });
  try {
    const target = clipboard === undefined ? (typeof navigator === "undefined" ? null : navigator.clipboard) : clipboard;
    if (target === null || target === undefined || typeof target.writeText !== "function") {
      throw new Error("浏览器 Clipboard 不可用（需安全上下文及剪贴板权限）");
    }
    await target.writeText(buildErrorFeedback(error, startupLog, progress));
  } catch (copyError) {
    const reason = copyError instanceof Error ? copyError.message : detailsText(copyError);
    report({ kind: "failed", message: `复制失败 @ error-feedback.clipboard：${reason}。请手动复制下方错误详情反馈。` });
    return;
  }
  report({ kind: "copied", message: "错误反馈已复制，请附上触发操作后反馈。" });
}
