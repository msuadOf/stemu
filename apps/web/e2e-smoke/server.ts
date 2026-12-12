import { spawn } from "node:child_process";
import { resolve } from "node:path";
import { stripVTControlCharacters } from "node:util";

export async function startServer(database: string) {
  const bin = process.env.SMOKE_SERVER_BIN ?? resolve("../../target/smoke", process.platform === "win32" ? "server.exe" : "server");
  const child = spawn(bin, ["--services", "server", "--new-market", "--bind", "127.0.0.1:0", "--database", database], {
    env: { ...process.env, RUST_LOG: "info" },
    stdio: ["ignore", "pipe", "pipe"],
  });
  const closed = new Promise<void>(done => child.once("close", () => done()));
  async function stop() {
    if (child.pid === undefined) return;
    child.kill();
    await closed;
  }
  let log = "";
  try {
    const url = await new Promise<string>((ready, fail) => {
      const timer = setTimeout(() => fail(new Error("Server 未就绪：" + log)), 4000);
      child.once("error", fail);
      child.once("close", code => {
        clearTimeout(timer);
        fail(new Error(`Server 提前退出（${code}）：${log}`));
      });
      for (const stream of [child.stdout, child.stderr]) {
        stream.setEncoding("utf8").on("data", chunk => {
          log = (log + chunk).slice(-4096);
          const address = stripVTControlCharacters(log).match(/HTTP\/WS service starting[^\n]*?(127\.0\.0\.1:\d+)(?=\s)/)?.[1];
          if (address) {
            clearTimeout(timer);
            ready("http://" + address);
          }
        });
      }
    });
    return { url, stop };
  } catch (error) {
    await stop();
    throw error;
  }
}
