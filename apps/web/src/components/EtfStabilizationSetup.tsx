import type {
  EtfStabilizationDraft,
  SimulationTickGranularity,
} from "./etf-stabilization-draft.ts";
import type { StabilizationInventoryPolicy, StabilizationPreset } from "../types/engine.ts";

export interface EtfStabilizationSetupProps {
  readonly value: EtfStabilizationDraft;
  readonly onChange: (next: EtfStabilizationDraft) => void;
}

const GRANULARITY_OPTIONS: readonly {
  readonly value: SimulationTickGranularity;
  readonly label: string;
  readonly detail: string;
}[] = [
  { value: "1s", label: "精细（1 秒/tick，默认）", detail: "15300 tick/日" },
  { value: "10s", label: "标准加速（10 秒/tick）", detail: "1530 tick/日" },
  { value: "1m", label: "快节奏（1 分钟/tick）", detail: "255 tick/日" },
];

const STABILIZATION_PRESET_OPTIONS: readonly {
  readonly value: Exclude<StabilizationPreset, "Custom">;
  readonly label: string;
}[] = [
  { value: "Mild", label: "温和（±3.5% 日内触发）" },
  { value: "Standard", label: "标准（-2.5% 托底 / +3.0% 降温）" },
  { value: "Strong", label: "强力（-1.5% 托底 / +2.2% 降温）" },
];

/**
 * 新游戏初始化设置：宽基 ETF 与做市商、平准基金（国家队）与仿真时间步长。
 * 全部为开局可选项，随 SessionSetup 固化进存档。
 */
export function EtfStabilizationSetup({ value, onChange }: EtfStabilizationSetupProps) {
  return (
    <fieldset className="new-game-etf-stabilization" aria-label="宽基 ETF、平准基金与时间步长">
      <legend>市场机制与节奏（可选）</legend>

      <div className="new-game-option-row">
        <label>
          <input
            type="checkbox"
            checked={value.etfEnabled}
            onChange={(event) => {
              const etfEnabled = event.target.checked;
              onChange({
                ...value,
                etfEnabled,
                stabilizationEnabled: etfEnabled ? value.stabilizationEnabled : false,
              });
            }}
          />
          启用宽基 ETF（510300 全市场宽基ETF）与做市商
        </label>
        <p className="new-game-option-hint">
          按成份股初始流通市值加权计算实时参考净值（IOPV），免征卖出印花税（最小变动价位沿用 0.01 元游戏简化）。
        </p>
      </div>

      {value.etfEnabled && (
        <div className="new-game-option-subrow">
          <label>
            <input
              type="checkbox"
              checked={value.hedgingEnabled}
              onChange={(event) => onChange({ ...value, hedgingEnabled: event.target.checked })}
            />
            开启做市商成份股联动对冲（将 ETF 净买卖压力传导至个股）
          </label>
        </div>
      )}

      <div className="new-game-option-row">
        <label>
          <input
            type="checkbox"
            checked={value.stabilizationEnabled}
            onChange={(event) => {
              const stabilizationEnabled = event.target.checked;
              onChange({
                ...value,
                etfEnabled: stabilizationEnabled ? true : value.etfEnabled,
                stabilizationEnabled,
              });
            }}
          />
          启用平准基金（国家队，绑定宽基 ETF）
        </label>
        <p className="new-game-option-hint">
          非对称逆周期控制：大跌时分批托底、过热时分批减仓、库存卖完即止（绝不裸空）；下方可选高位持现不回补或企稳温和回补底仓。
        </p>
      </div>

      {value.stabilizationEnabled && (
        <>
          <div className="new-game-option-subrow">
            <label>
              干预强度：
              <select
                value={value.stabilizationPreset}
                onChange={(event) =>
                  onChange({
                    ...value,
                    stabilizationPreset: event.target.value as Exclude<StabilizationPreset, "Custom">,
                  })
                }
              >
                {STABILIZATION_PRESET_OPTIONS.map((opt) => (
                  <option key={opt.value} value={opt.value}>
                    {opt.label}
                  </option>
                ))}
              </select>
            </label>
          </div>
          <div className="new-game-option-subrow">
            <label>
              仓位策略：
              <select
                value={value.stabilizationInventoryPolicy}
                onChange={(event) =>
                  onChange({
                    ...value,
                    stabilizationInventoryPolicy: event.target.value as StabilizationInventoryPolicy,
                  })
                }
              >
                <option value="CounterCyclicalHoldCash">
                  逆周期持现（默认：高位卖出后不回补，现金等暴跌）
                </option>
                <option value="RebalanceToTarget">
                  高位回补底仓（市场企稳后温和买回至目标底仓）
                </option>
              </select>
            </label>
          </div>
        </>
      )}

      <div className="new-game-option-row">
        <label>
          仿真时间步长：
          <select
            value={value.tickGranularity}
            onChange={(event) =>
              onChange({
                ...value,
                tickGranularity: event.target.value as SimulationTickGranularity,
              })
            }
          >
            {GRANULARITY_OPTIONS.map((opt) => (
              <option key={opt.value} value={opt.value}>
                {opt.label}（{opt.detail}）
              </option>
            ))}
          </select>
        </label>
        <p className="new-game-option-hint">
          调整每个交易 tick 对应的模拟时长；快节奏 1 分钟/tick 属于游戏时间缩放简化，保留开盘/收盘集合竞价阶段。
        </p>
      </div>
    </fieldset>
  );
}
