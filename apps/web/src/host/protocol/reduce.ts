import { effectsFromFacts, civilBarrierEffects } from "./effects.ts";
import { normalizeEngineUpdate } from "./normalize.ts";
import { parseEngineUpdate } from "./parse.ts";
import { applyRuntimeDelta } from "./runtime-delta.ts";
import { translateEngineUpdate, type WireEngineUpdate } from "./stock-identity.ts";
import {
  type AcceptedUpdate,
  type NormalizedEngineUpdate,
  type ProtocolEffect,
  type ProtocolReduction,
  type ProtocolState,
  ProtocolError,
} from "./types.ts";
import { canonicalJson } from "./canonical.ts";
import { validateEngineUpdate } from "./validate.ts";

function updateRange(update: WireEngineUpdate): { readonly firstTick: number; readonly tick: number; readonly from: number; readonly to: number; readonly civil: boolean } {
  if ("TickBatch" in update) {
    const first = update.TickBatch.frames[0];
    const last = update.TickBatch.frames.at(-1);
    if (first === undefined || last === undefined) {
      throw new ProtocolError("PROTOCOL_MALFORMED", "protocol.reduce", "TickBatch 不得为空");
    }
    return { firstTick: first.tick, tick: last.tick, from: first.seq_from, to: last.seq_to, civil: false };
  }
  return { firstTick: update.CivilUpdate.tick, tick: update.CivilUpdate.tick, from: update.CivilUpdate.seq_from, to: update.CivilUpdate.seq_to, civil: true };
}

function updateEffects(update: NormalizedEngineUpdate): readonly ProtocolEffect[] {
  if (update.kind === "tick-batch") {
    return update.frames.flatMap((frame) => effectsFromFacts(frame.facts, frame.continuousPoints, frame.tick));
  }
  return [
    ...effectsFromFacts(update.update.facts, {}, update.update.tick),
    ...civilBarrierEffects(update.update.kinds),
  ];
}

function sameGeneration(state: ProtocolState, generation: string): void {
  if (state.cursor.generation !== generation) {
    throw new ProtocolError("PROTOCOL_CURSOR", "protocol.reduce.generation", "更新代际与当前状态不匹配");
  }
}

function replayContent(update: NormalizedEngineUpdate) {
  if (update.kind === "tick-batch") return update;
  // 比较已经排好事实顺序的分时帧，避免再比较 refresh 中未排序的副本。
  return { ...update.update, refresh: { ...update.refresh, intraday: update.intraday } };
}

function exactRetry(state: ProtocolState, range: ReturnType<typeof updateRange>, update: NormalizedEngineUpdate): boolean {
  if (range.tick > state.cursor.tick || range.to > state.cursor.seq) return false;
  for (let item = state.accepted.head; item && item.tick >= range.tick; item = item.previous) {
    if (item.tick !== range.tick || item.seq !== range.to) continue;
    if (canonicalJson(replayContent(item.update)) === canonicalJson(replayContent(update))) return true;
    throw new ProtocolError("PROTOCOL_REPLAY", "protocol.reduce.replay", "相同结束游标包含不同规范更新");
  }
  return false;
}

function intradayFrames(head: AcceptedUpdate) {
  const batches = [];
  for (let item: AcceptedUpdate | null = head; item?.update.kind === "tick-batch"; item = item.previous) {
    batches.push(item.update.frames);
  }
  return batches.reverse().flat();
}

function validateMirrorOriginTransition(state: ProtocolState, update: WireEngineUpdate): void {
  const previous = state.snapshot.mirror_origin;
  let current = previous;
  if ("TickBatch" in update) {
    const batch = update.TickBatch;
    if (batch.runtime_delta !== undefined) current = batch.runtime_delta.mirror_origin;
    else if (batch.runtime_snapshot !== null) current = batch.runtime_snapshot.mirror_origin;
  } else {
    current = update.CivilUpdate.refresh.snapshot.mirror_origin;
  }
  if (current.authority_epoch < previous.authority_epoch
    || (current.authority_epoch === previous.authority_epoch && current.install_sequence < previous.install_sequence)) {
    throw new ProtocolError("PROTOCOL_MALFORMED", "protocol.mirror_origin", "运行镜像 authority epoch 或 install_sequence 倒退");
  }
}

function expectedCursor(state: ProtocolState, range: ReturnType<typeof updateRange>): void {
  const expectedTick = range.civil ? state.cursor.tick : state.cursor.tick + 1;
  if (range.firstTick !== expectedTick || range.from !== state.cursor.seq) {
    throw new ProtocolError("PROTOCOL_CURSOR", "protocol.reduce.cursor", "更新起始 tick 或 seq 游标不连续");
  }
}

function appliedState(state: ProtocolState, generation: string, update: WireEngineUpdate, normalized: NormalizedEngineUpdate): ProtocolState {
  const range = updateRange(update);
  const head = { tick: range.tick, seq: range.to, update: normalized, previous: range.civil ? null : state.accepted.head };
  if ("TickBatch" in update) {
    if (normalized.kind !== "tick-batch") {
      throw new ProtocolError("PROTOCOL_MALFORMED", "protocol.reduce", "TickBatch 归一化类型不匹配");
    }
    const frames = normalized.frames;
    const runtimeSnapshot = normalized.runtimeSnapshot;
    const finalFrame = frames.at(-1);
    if (finalFrame === undefined) throw new ProtocolError("PROTOCOL_MALFORMED", "protocol.reduce", "TickBatch 不得为空");
    const deltaState = normalized.runtimeDelta !== null
      ? applyRuntimeDelta(state, normalized.runtimeDelta, finalFrame.markets, finalFrame.activeDailyCandles)
      : runtimeSnapshot === null ? null : { snapshot: runtimeSnapshot, playerWorkingOrders: {}, playerOrdersReady: false };
    return {
      catalogResolver: state.catalogResolver,
      securities: state.securities,
      publicPublicationIds: state.publicPublicationIds,
      playerWorkingOrders: state.playerWorkingOrders,
      playerOrdersReady: state.playerOrdersReady,
      cursor: { generation, tick: range.tick, seq: range.to },
      snapshot: runtimeSnapshot ?? state.snapshot,
      ...(deltaState === null ? {} : deltaState),
      get intraday() { return intradayFrames(head); },
      accepted: { size: state.accepted.size + 1, head },
    };
  }
  const civil = update.CivilUpdate;
  if (normalized.kind !== "civil-update") {
    throw new ProtocolError("PROTOCOL_MALFORMED", "protocol.reduce", "CivilUpdate 归一化类型不匹配");
  }
  return {
    catalogResolver: state.catalogResolver,
    cursor: { generation, tick: range.tick, seq: range.to },
    // normalized 已按 civil-update 收窄，携带同一份翻译后 CodedCivilUpdate（含 refresh.snapshot）。
    snapshot: normalized.refresh.snapshot,
    securities: civil.refresh.securities,
    publicPublicationIds: civil.refresh.public_publication_ids,
    // 日界清空旧分时与重放记录，只保留本次更新用于判重。
    intraday: [],
    accepted: { size: 1, head },
    playerWorkingOrders: {},
    playerOrdersReady: false,
  };
}

export function reduceEngineUpdate(
  state: ProtocolState,
  generation: string,
  unknownUpdate: unknown,
): ProtocolReduction {
  sameGeneration(state, generation);
  const update = parseEngineUpdate(unknownUpdate);
  // 先按原始数值形态完成稳定键/seq 校验，再翻译为代码串归一化。
  validateEngineUpdate(update, state.catalogResolver);
  const range = updateRange(update);
  const normalizedUpdate = normalizeEngineUpdate(translateEngineUpdate(update, "EngineUpdate", state.catalogResolver));
  if (exactRetry(state, range, normalizedUpdate)) {
    return { kind: "exact-retry", state, update: normalizedUpdate, effects: [] };
  }
  validateMirrorOriginTransition(state, update);
  expectedCursor(state, range);
  return {
    kind: "applied",
    state: appliedState(state, generation, update, normalizedUpdate),
    update: normalizedUpdate,
    effects: updateEffects(normalizedUpdate),
  };
}
