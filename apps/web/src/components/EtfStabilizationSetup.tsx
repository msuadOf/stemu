import { Segmented, ToggleSwitch, type SegmentedOption } from "../ui/primitives.tsx";
import type {
  EtfStabilizationDraft,
  SimulationTickGranularity,
} from "./etf-stabilization-draft.ts";
import type { StabilizationInventoryPolicy, StabilizationPreset } from "../types/engine.ts";

export interface EtfStabilizationSetupProps {
  readonly value: EtfStabilizationDraft;
  readonly onChange: (next: EtfStabilizationDraft) => void;
}

const GRANULARITY_OPTIONS: readonly SegmentedOption<SimulationTickGranularity>[] = [
  { value: "1s", label: "精细 1秒（默认）" },
  { value: "10s", label: "加速 10秒" },
  { value: "1m", label: "快节奏 1分钟" },
];

const GRANULARITY_HINTS: Readonly<Record<SimulationTickGranularity, string>> = {
  "1s": "每日 15300 tick，与标准 A 股逐秒节拍一致。",
  "10s": "每日 1530 tick（10 倍时间缩放简化），保留开盘/收盘集合竞价阶段。",
  "1m": "每日 255 tick（1 分钟/tick 游戏时间缩放简化），保留开盘 15 拍与收盘 3 拍集合竞价。",
};

const STABILIZATION_PRESET_OPTIONS: readonly SegmentedOption<
  Exclude<StabilizationPreset, "Custom">
>[] = [
  { value: "Mild", label: "温和" },
  { value: "Standard", label: "标准" },
  { value: "Strong", label: "强力" },
];

const STABILIZATION_PRESET_HINTS: Readonly<Record<Exclude<StabilizationPreset, "Custom">, string>> = {
  Mild: "温和档：日内偏离 ±3.5% 触发托底或降温，保留较大市场自然波动空间。",
  Standard: "标准档：日内下跌 -2.5% 分批托底，过热上涨 +3.0% 分批减仓降温。",
  Strong: "强力档：日内下跌 -1.5% 提前托底，上涨 +2.2% 提前介入降温。",
};

const INVENTORY_POLICY_OPTIONS: readonly SegmentedOption<StabilizationInventoryPolicy>[] = [
  { value: "CounterCyclicalHoldCash", label: "逆周期持现（默认）" },
  { value: "RebalanceToTarget", label: "高位企稳回补底仓" },
];

const INVENTORY_POLICY_HINTS: Readonly<Record<StabilizationInventoryPolicy, string>> = {
  CounterCyclicalHoldCash: "高位卖出耗尽后绝不追高回补，持现金等待未来暴跌再托底。",
  RebalanceToTarget: "高位卖出后，仅在市场进入平稳观望期时以小步温和买回至目标底仓。",
};

/**
 * 新游戏初始化设置：宽基 ETF 与做市商、平准基金（国家队）与仿真时间步长。
 * 全部为开局可选项，随 SessionSetup 固化进存档；复用项目统一 ToggleSwitch / Segmented 原语。
 */
export function EtfStabilizationSetup({ value, onChange }: EtfStabilizationSetupProps) {
  return (
    <fieldset className="new-game-etf-stabilization" aria-label="宽基 ETF、平准基金与时间步长">
      <legend>市场机制与节奏（仅新游戏生效）</legend>

      <div className="new-game-etf-section">
        <ToggleSwitch
          label="启用宽基 ETF（510300 全市场宽基ETF）与做市商"
          checked={value.etfEnabled}
          onChange={(etfEnabled) =>
            onChange({
              ...value,
              etfEnabled,
              stabilizationEnabled: etfEnabled ? value.stabilizationEnabled : false,
            })
          }
          hint="后端按成份股初始流通市值加权计算实时参考净值（IOPV），分时图叠加紫色参考线，卖出免征印花税（0.01 元最小变动价位为游戏简化）。"
        />
        {value.etfEnabled && (
          <div className="new-game-etf-subpanel">
            <ToggleSwitch
              label="开启做市商成份股联动对冲"
              checked={value.hedgingEnabled}
              onChange={(hedgingEnabled) => onChange({ ...value, hedgingEnabled })}
              hint="将 ETF 净买卖库存压力传导至成份股，使宽基 ETF 与大盘联动更紧密。"
            />
          </div>
        )}
      </div>

      <div className="new-game-etf-section">
        <ToggleSwitch
          label="启用平准基金（国家队，绑定宽基 ETF）"
          checked={value.stabilizationEnabled}
          onChange={(stabilizationEnabled) =>
            onChange({
              ...value,
              etfEnabled: stabilizationEnabled ? true : value.etfEnabled,
              stabilizationEnabled,
            })
          }
          hint="非对称逆周期控制：大跌时分批托底、过热时分批减仓、库存卖完即止（绝不裸空）。"
        />
        {value.stabilizationEnabled && (
          <div className="new-game-etf-subpanel">
            <div className="new-game-etf-field">
              <span className="new-game-etf-field-label">干预强度</span>
              <Segmented
                label="平准基金干预强度"
                value={value.stabilizationPreset}
                options={STABILIZATION_PRESET_OPTIONS}
                onChange={(stabilizationPreset) =>
                  onChange({ ...value, stabilizationPreset })
                }
              />
              <small className="new-game-etf-field-hint">
                {STABILIZATION_PRESET_HINTS[value.stabilizationPreset]}
              </small>
            </div>
            <div className="new-game-etf-field">
              <span className="new-game-etf-field-label">高位仓位策略</span>
              <Segmented
                label="平准基金高位仓位策略"
                value={value.stabilizationInventoryPolicy}
                options={INVENTORY_POLICY_OPTIONS}
                onChange={(stabilizationInventoryPolicy) =>
                  onChange({ ...value, stabilizationInventoryPolicy })
                }
              />
              <small className="new-game-etf-field-hint">
                {INVENTORY_POLICY_HINTS[value.stabilizationInventoryPolicy]}
              </small>
            </div>
          </div>
        )}
      </div>

      <div className="new-game-etf-section">
        <div className="new-game-etf-field">
          <span className="new-game-etf-field-label">仿真时间步长</span>
          <Segmented
            label="仿真时间步长"
            value={value.tickGranularity}
            options={GRANULARITY_OPTIONS}
            onChange={(tickGranularity) => onChange({ ...value, tickGranularity })}
          />
          <small className="new-game-etf-field-hint">
            {GRANULARITY_HINTS[value.tickGranularity]}
          </small>
        </div>
      </div>
    </fieldset>
  );
}
