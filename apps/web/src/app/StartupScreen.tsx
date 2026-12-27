import { RuntimeDiagnostics } from "./RuntimeDiagnostics.tsx";
import { useEffect, useState, type FormEvent, type ReactNode } from "react";
import type { StartupMode } from "../host/startup-policy.ts";

export interface StartupArchive {
  has(): Promise<boolean>;
  remove(): Promise<void>;
}

interface StartupScreenProps {
  readonly archive?: StartupArchive;
  readonly mode: StartupMode;
  readonly remoteAddress: string;
  readonly error: string | null;
  readonly developmentHint: boolean;
  readonly onModeChange: (mode: StartupMode) => void;
  readonly onAddressChange: (address: string) => void;
  readonly onStart: (choice: "new" | "continue") => void;
  /** 新游戏设置表单（本地无存档或明确选择开始新游戏时展示）。 */
  readonly newGameSettings?: ReactNode;
  readonly fullInitialization?: boolean;
  /** 常驻的本地 WASM 引擎流式下载进度与重试条。 */
  readonly engineStatusBar?: ReactNode;
}

export function StartupScreen({ archive, mode, remoteAddress, error, developmentHint, onModeChange, onAddressChange, onStart, newGameSettings, fullInitialization, engineStatusBar }: StartupScreenProps) {
  const [status, setStatus] = useState<"checking" | "saved" | "empty" | "deleting" | "failed">(archive ? "checking" : "empty");
  const [confirmation, setConfirmation] = useState<"new" | "delete" | null>(null);
  const [archiveError, setArchiveError] = useState<string | null>(null);
  useEffect(() => {
    setConfirmation(null);
    setArchiveError(null);
    if (!archive || mode !== "local") return;
    let current = true;
    setStatus("checking");
    void archive.has().then(found => {
      if (current) setStatus(found ? "saved" : "empty");
    }, failure => {
      if (!current) return;
      setArchiveError(`查询本地存档失败：${String(failure)}`);
      setStatus("failed");
    });
    return () => { current = false; };
  }, [archive, mode]);

  async function remove() {
    if (!archive) return;
    setStatus("deleting");
    setConfirmation(null);
    setArchiveError(null);
    try {
      await archive.remove();
      setStatus("empty");
    } catch (failure) {
      setArchiveError(`删除本地存档失败：${String(failure)}`);
      setStatus("saved");
    }
  }

  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (mode === "remote") onStart("continue");
    else if (!confirmation && status === "empty") onStart("new");
    else if (!confirmation && status === "saved") onStart("continue");
  }

  return <main className="startup-menu" aria-labelledby="startup-title">
    <section>
      <h1 id="startup-title">股票模拟游戏 · 启动选择</h1>
      {mode === "local" && engineStatusBar}
      <form noValidate onSubmit={submit}>
        <fieldset>
          <legend>引擎运行位置</legend>
          <label><input type="radio" name="startup-mode" value="local" checked={mode === "local"} onChange={() => onModeChange("local")} />本地</label>
          <label><input type="radio" name="startup-mode" value="remote" disabled={status === "deleting"} checked={mode === "remote"} onChange={() => onModeChange("remote")} />远程 Server</label>
        </fieldset>
        {mode === "remote" ? <>
          <label>Server HTTP(S) 地址
            <input type="text" inputMode="url" autoComplete="off" spellCheck={false}
              value={remoteAddress} onChange={(event) => onAddressChange(event.currentTarget.value)}
              aria-describedby="startup-help" aria-invalid={error !== null} required />
          </label>
          <button type="submit" className="startup-primary">启动游戏</button>
        </> : <div className="startup-slot">
          {status === "checking" && <p role="status">正在查找本地存档…</p>}
          {status === "deleting" && <p role="status">正在删除存档…</p>}
          {status === "empty" && <>
            <h2>开始新游戏</h2>
            <p>暂无日终存档。每个自然日结束后自动保存进度。</p>
            {newGameSettings}
            <button type="submit" className="startup-primary">启动游戏</button>
          </>}
          {(status === "saved" || status === "failed") && <>
            {confirmation === null && <>
              {status === "saved" && <><h2>本地日终存档</h2><p>从上次保存的日终继续，日内进度不保留。</p></>}
              <div className="startup-actions">
                {status === "saved" && <button type="submit" className="startup-primary">继续游戏</button>}
                <button type="button" onClick={() => setConfirmation("new")}>开始新游戏</button>
                {status === "saved" && <button type="button" className="danger" onClick={() => setConfirmation("delete")}>删除存档</button>}
              </div>
            </>}
            {confirmation !== null && <>
              <h2>{confirmation === "new" ? "开始新游戏？" : "删除本地存档？"}</h2>
              <p>{confirmation === "delete"
                ? "当前本地日终存档和旧版快速存档将永久删除。已导出的文件会保留。"
                : fullInitialization
                  ? "全部预模拟交易日完成并提交成功后，将覆盖当前本地存档。提交前可取消并继续旧局。"
                  : "新局首次日终保存成功后，将覆盖当前本地存档。此前可返回继续旧局。"}</p>
              {confirmation === "new" && newGameSettings}
              <div className="startup-actions">
                {confirmation === "new" ? <button type="button" className="startup-primary" onClick={() => onStart("new")}>确认新开局</button>
                  : <button type="button" className="danger" onClick={() => void remove()}>确认删除</button>}
                <button type="button" onClick={() => setConfirmation(null)}>取消</button>
              </div>
            </>}
          </>}
        </div>}
        {developmentHint && <p>开发环境变量仅作为初值提示，尚未建立连接。</p>}
        {error !== null && <pre role="alert" aria-live="assertive">{error}</pre>}
        {archiveError !== null && <p role="alert">{archiveError}</p>}
      </form>
      <details><summary>连接说明</summary><p id="startup-help">尚未连接游戏引擎。本地使用浏览器 WASM 或桌面原生引擎。返回此页不会再次读取快速槽，选择继续游戏后才读档。远程模式通过 Server 登录，WebSocket 自动派生。</p></details>
      <RuntimeDiagnostics />
    </section>
  </main>;
}
