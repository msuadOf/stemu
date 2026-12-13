import { fillRandomBytes, scheduleTimeout } from "../../../../packages/libos/browser/browser-transport.ts";
import { remotePost } from "./remote-request.ts";
import type { RemoteRequestScope } from "./remote-request-scope.ts";
import { RemoteRestoreFailure, parseRestoreCommit } from "./remote-restore.ts";

function operationId(): string {
  const bytes = fillRandomBytes(new Uint8Array(16));
  bytes[6] = (bytes[6] & 15) | 64;
  bytes[8] = (bytes[8] & 63) | 128;
  const hex = Array.from(bytes, byte => byte.toString(16).padStart(2, "0")).join("");
  return [hex.slice(0, 8), hex.slice(8, 12), hex.slice(12, 16), hex.slice(16, 20), hex.slice(20)].join("-");
}

export async function trackedRestore(scope: RemoteRequestScope, fetcher: typeof fetch, base: string, token: string,
  session: string, slot: unknown, disposed: () => boolean): Promise<string> {
  const operation_id = operationId();
  if (slot === undefined) throw new RemoteRestoreFailure("rejected", "读档缺少 slot");
  let post: RequestInit;
  try { post = remotePost({ session_id: session, instance_id: session, operation_id, slot }, token); }
  catch (cause) { throw new RemoteRestoreFailure("rejected", "读档 slot 无法序列化，请求未发送", { cause }); }
  post.headers = { ...post.headers, "x-session-restore-outcome": "commit-receipt-v1" };

  async function receipt(fetchFn: typeof fetch, url: string, init: RequestInit): Promise<string> {
    const response = await fetchFn(url, init);
    const outcome = response.headers.get("x-session-restore-outcome");
    const body = await response.json();
    // Tracked POST pre-admission errors use the plain ApiError envelope. Registered
    // rejections are always 409 and must pass the same identity checks as GET.
    if (init.method === "POST" && outcome === "rejected" && [400, 401, 403, 413, 429, 500].includes(response.status)
      && body && typeof body.code === "string" && typeof body.message === "string" && Object.keys(body).length === 2) {
      throw new RemoteRestoreFailure("rejected", "服务端未受理读档：" + body.message);
    }
    if (!body || body.operation_id !== operation_id || body.session_id !== session ||
      body.instance_id !== session || body.outcome !== outcome) {
      throw new RemoteRestoreFailure("unknown", "未取得属于本次读档的回执");
    }
    if (response.status === 409 && outcome === "rejected") throw new RemoteRestoreFailure("rejected", "服务端确认本次读档被拒绝");
    if (response.status !== 200 || outcome !== "committed") throw new RemoteRestoreFailure("unknown", "读档结果未决");
    return parseRestoreCommit(body, null);
  }

  try {
    return await scope.request(fetcher, base + "/api/load", post, receipt) as string;
  } catch (error) {
    if (disposed() || error instanceof RemoteRestoreFailure && error.outcome === "rejected") throw error;
  }
  const params = new URLSearchParams({ session_id: session, instance_id: session });
  const url = base + "/api/restore-operations/" + operation_id + "?" + params;
  for (let attempt = 0; ; attempt++) {
    if (disposed()) throw new RemoteRestoreFailure("unknown", "远程会话已销毁");
    try {
      return await scope.request(fetcher, url, { method: "GET", cache: "no-store", headers: { authorization: "Bearer " + token } }, receipt) as string;
    } catch (error) {
      if (attempt === 2 || disposed() || error instanceof RemoteRestoreFailure && error.outcome === "rejected") throw error;
      await new Promise<void>(resolve => scheduleTimeout(resolve, (100 + Math.random() * 50) * 2 ** attempt));
    }
  }
}
