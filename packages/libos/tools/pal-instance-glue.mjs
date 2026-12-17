// wasm-bindgen 的 initSync 将实例缓存在模块变量中。每个任务单独建立词法作用域，
// 避免共用上一任务的 externref 表、异常 tag、栈及 TLS。
export function instanceFactory(source) {
  const imports = new Set();
  const body = source.replace(/^import \* as (\w+) from "([^"]+)"\s*$/gm, (_, variable, module) => {
    imports.add(module);
    return `const ${variable} = bindings[${JSON.stringify(module)}];`;
  }).replace(/^export (?=(function|class) )/gm, "").replace(/^export \{ wasm as __wasm \};?\s*$/gm, "");
  const footer = "export { initSync, __wbg_init as default };";
  if (!imports.size || !body.includes(footer) || !body.includes("function initSync(")) {
    throw new Error("锁定的 wasm-bindgen initSync 胶水结构已改变");
  }
  return "export function instantiate(bindings, options) {\n" + body.replace(footer, "return initSync(options);") + "\n}\n";
}

// Derive executor glue from the exact primary package. The module and shared
// memory come from the supervisor, never from a second fetch of the binary.
export function productAdapter(source) {
  return instanceFactory(source).replace("export function instantiate(", "function createInstance(") + `
export function instantiate({ module, memory }, imports, stack = 1024 * 1024) {
  function retired() { throw new Error("slot protocol called from R+C executor"); }
  const env = { ...imports, host_clock_now: () => performance.timeOrigin + performance.now(),
    facade_futex_wait: retired, facade_futex_notify: retired,
    facade_worker_exit_notify: retired, facade_spawn_notify_v2: retired };
  return createInstance({ env }, { module, memory, thread_stack_size: stack });
}
`;
}
