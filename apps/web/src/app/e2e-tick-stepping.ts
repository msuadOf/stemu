export interface E2ETickStepper {
  stepOnceForE2E(): Promise<number>;
  waitCheckpointIdle(): Promise<void>;
  endCivilForE2E(): Promise<void>;
}

const CIVIL_BOUNDARY_PENDING_MESSAGE = "invalid save: fault[1294] []";

/** E2E 受控步进遇到日界屏障时，先显式提交当前自然日，再重试同一拍。 */
export async function stepOnceAcrossCivilBoundaryForE2E(stepper: E2ETickStepper): Promise<number> {
  try {
    return await stepper.stepOnceForE2E();
  } catch (error) {
    if (typeof error !== "object" || error === null || !("message" in error) || error.message !== CIVIL_BOUNDARY_PENDING_MESSAGE) throw error;
    await stepper.waitCheckpointIdle();
    await stepper.endCivilForE2E();
    return stepper.stepOnceForE2E();
  }
}
