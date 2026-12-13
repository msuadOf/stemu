/** 旧槽协议的 Worker 构造和回收。R+C 池不通过此处调度。 */
import type { FacadeChildBootstrapMessage } from "./facade-child-bootstrap.ts";
import type { FacadeThreadIdentity } from "./facade-thread-binding.ts";
import type { FacadeSubstrate, PrimarySupervisorOptions, SupervisorTimers, FacadeSpawnError } from "./primary-supervisor.ts";
import { evaluateOkRecovery, recoverPending, type FacadeArenaView, type SupervisorState } from "./facade-supervisor.ts";
import { SLOT_JOIN_INDEX, SlotState, JoinState, decodeGen, decodeJoinState, encodeW, slotWordOffset, slotFieldOffset, joinWordOffset } from "./facade-slot-protocol.ts";

export interface Resource {
  readonly worker: Worker;
  readonly role: "primary" | "child" | "ingress" | "publisher";
  readonly identity?: Readonly<FacadeThreadIdentity>;
  readonly recordAddr?: number;
  readonly port?: MessagePort;
  localPort?: MessagePort;
  readonly listeners: Array<readonly [EventTarget, string, EventListener]>;
  ready: boolean;
  quiescent?: boolean;
  doneObservedAt?: number;
}

interface SlotOwner {
  options: PrimarySupervisorOptions;
  substrate: FacadeSubstrate;
  attach(worker: Worker, role: "child", identity: FacadeThreadIdentity): Resource;
  spawnFailed(resource: Resource | undefined, identity: FacadeThreadIdentity, code: keyof typeof FacadeSpawnError, error: unknown): void;
}

export function startSlotWorker(
  { options, substrate, attach, spawnFailed }: SlotOwner,
  identity: FacadeThreadIdentity, runtimeName: string, recordAddr?: number,
): void {
  const { slot, gen, workerId } = identity;
  let worker: Worker;
  const childName = `${options.workerNamePrefix ?? "libos"}:${options.instanceId ?? 0}:child:${workerId}:${slot}:${gen}`;
  try { worker = options.createChildWorker(childName); }
  catch (error) { spawnFailed(undefined, identity, "WORKER_CONSTRUCT", error); return; }
  let resource: Resource;
  try { resource = attach(worker, "child", identity); }
  catch (error) { spawnFailed(undefined, identity, "WORKER_CONSTRUCT", error); return; }
  if (recordAddr !== undefined) Object.assign(resource, { recordAddr });
  if (resource.localPort === undefined) throw new Error("child bootstrap 资源不完整");
  options.onLifecycleObservation?.({ type: "childSpawn", ...identity, name: childName, runtimeName });
  const message: FacadeChildBootstrapMessage = { type: "facadeChildBootstrap", ...substrate, ...identity, controlPort: resource.localPort };
  try {
    worker.postMessage(message, [resource.localPort]);
    resource.localPort = undefined;
  } catch (error) { spawnFailed(resource, identity, "INSTANTIATE", error); }
}

export function sweepSlotWorkers(
  view: FacadeArenaView, protocol: SupervisorState, resources: ReadonlyMap<Worker, Resource>,
  cleanup: (resource: Resource, terminate: boolean) => void, timers: SupervisorTimers, deadline: number,
): FacadeThreadIdentity | undefined {
  for (const resource of [...resources.values()]) {
    const id = resource.identity;
    if (resource.ready || id === undefined) continue;
    if ((Atomics.load(view.words, slotWordOffset(id.slot)) >>> 0) !== encodeW(id.gen, SlotState.Req, view.genBits)) cleanup(resource, true);
  }
  for (const [id, entry] of protocol.manifest) {
    if (entry.status === "removed") {
      const outcome = evaluateOkRecovery(view, protocol, entry.slot, entry.gen);
      const raw = Atomics.load(view.words, slotWordOffset(entry.slot)) >>> 0;
      if (outcome === "pushed" || decodeGen(raw, view.genBits) !== entry.gen) protocol.manifest.delete(id);
    }
  }
  const recovered: Array<readonly [slot: number, gen: number]> = [];
  recoverPending(view, protocol, recovered);
  for (const [slot, gen] of recovered) {
    for (const [id, entry] of protocol.manifest) {
      if (entry.status === "removed" && entry.slot === slot && entry.gen === gen) protocol.manifest.delete(id);
    }
  }
  for (const resource of resources.values()) {
    const id = resource.identity;
    if (!resource.ready || id === undefined) continue;
    const joinIndex = Atomics.load(view.words, slotFieldOffset(id.slot, SLOT_JOIN_INDEX)) >>> 0;
    const raw = Atomics.load(view.words, joinWordOffset(joinIndex, view.capacity)) >>> 0;
    if (decodeGen(raw, view.genBits) !== id.gen) continue;
    const state = decodeJoinState(raw, view.genBits);
    if (state !== JoinState.Done && state !== JoinState.Consumed) continue;
    if (resource.doneObservedAt === undefined) resource.doneObservedAt = timers.now();
    if (timers.now() >= Math.min(resource.doneObservedAt + 10000, deadline)) {
      return id;
    }
  }
  return undefined;
}
