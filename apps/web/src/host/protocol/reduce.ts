import { effectsFromFacts, civilBarrierEffects } from "./effects.ts";
import { normalizeEngineUpdate } from "./normalize.ts";
import { parseEngineUpdate } from "./parse.ts";
import { applyRuntimeDelta } from "./runtime-delta.ts";
import { translateEngineUpdate, type WireEngineUpdate } from "./stock-identity.ts";
import {
  type NormalizedEngineUpdate,
  type ProtocolEffect,
  type ProtocolReduction,
  type ProtocolState,
  ProtocolError,
} from "./types.ts";
import { canonicalEngineUpdate, validateEngineUpdate } from "./validate.ts";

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

function exactRetry(state: ProtocolState, range: ReturnType<typeof updateRange>, canonical: string): boolean {
  const accepted = state.accepted.get(`${range.tick}\u0000${range.to}`);
  if (accepted === undefined) return false;
  if (accepted === canonical) return true;
  throw new ProtocolError("PROTOCOL_REPLAY", "protocol.reduce.replay", "相同结束游标包含不同规范更新");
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

function appliedState(state: ProtocolState, generation: string, update: WireEngineUpdate, canonical: string, normalized: NormalizedEngineUpdate): ProtocolState {
  const range = updateRange(update);
  const replayKey = `${range.tick}\u0000${range.to}`;
  if ("TickBatch" in update) {
    const accepted = new Map(state.accepted);
    accepted.set(replayKey, canonical);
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
      ...state,
      cursor: { generation, tick: range.tick, seq: range.to },
      snapshot: runtimeSnapshot ?? state.snapshot,
      ...(deltaState === null ? {} : deltaState),
      intraday: [...state.intraday, ...frames],
      accepted,
    };
  }
  const civil = update.CivilUpdate;
  if (normalized.kind !== "civil-update") {
    throw new ProtocolError("PROTOCOL_MALFORMED", "protocol.reduce", "CivilUpdate 归一化类型不匹配");
  }
  return {
    ...state,
    cursor: { generation, tick: range.tick, seq: range.to },
    // normalized 已按 civil-update 收窄，携带同一份翻译后 CodedCivilUpdate（含 refresh.snapshot）。
    snapshot: normalized.refresh.snapshot,
    securities: civil.refresh.securities,
    publicPublicationIds: civil.refresh.public_publication_ids,
    // 日界清空旧分时与重放记录，只保留本次更新用于判重。
    intraday: [],
    accepted: new Map([[replayKey, canonical]]),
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
  const canonical = canonicalEngineUpdate(update);
  const normalizedUpdate = normalizeEngineUpdate(translateEngineUpdate(update, "EngineUpdate", state.catalogResolver));
  if (exactRetry(state, range, canonical)) {
    return { kind: "exact-retry", state, update: normalizedUpdate, effects: [] };
  }
  validateMirrorOriginTransition(state, update);
  expectedCursor(state, range);
  return {
    kind: "applied",
    state: appliedState(state, generation, update, canonical, normalizedUpdate),
    update: normalizedUpdate,
    effects: updateEffects(normalizedUpdate),
  };
}
