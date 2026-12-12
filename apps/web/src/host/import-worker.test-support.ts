// registerHooks 只拦截 Node 原生加载。每个场景通过独立 URL 初始化实际 Worker 模块。
export function importWorker(specifier: string) {
  return import(new URL(specifier, import.meta.url).href);
}
