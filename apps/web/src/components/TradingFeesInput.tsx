import { useId } from "react";
import { Segmented, ToggleSwitch } from "../ui/primitives.tsx";
import {
  TRADING_FEES_PRESETS,
  type CommissionMinMode,
  type TradingFeesDraft,
  type TradingFeesPresetId,
} from "./trading-fees.ts";

export interface TradingFeesInputProps {
  readonly value: TradingFeesDraft;
  readonly onChange: (next: TradingFeesDraft) => void;
  /** 公司系统启用且税务模式为「不扣税（Exempt）」时，卖出印花税固定为 0%。 */
  readonly stampTaxLockedZero?: boolean;
  readonly error?: string | null;
}

const MIN_MODE_OPTIONS: readonly { readonly value: CommissionMinMode; readonly label: string }[] = [
  { value: "standard", label: "5元保底" },
  { value: "none", label: "免最低" },
  { value: "custom", label: "自定义" },
];

/**
 * 新游戏交易手续费与印花税配置面板（位于启动选择界面，开局固化进 SessionSetup.config）。
 */
export function TradingFeesInput({
  value,
  onChange,
  stampTaxLockedZero = false,
  error = null,
}: TradingFeesInputProps) {
  const commissionRateId = useId();
  const commissionMinId = useId();
  const stampTaxRateId = useId();
  const patch = (changes: Partial<TradingFeesDraft>) => onChange({ ...value, ...changes });

  const applyPreset = (id: TradingFeesPresetId) => {
    const preset = TRADING_FEES_PRESETS[id].draft;
    onChange(stampTaxLockedZero ? { ...preset, stampTaxEnabled: false, stampTaxRatePct: "0" } : preset);
  };

  return (
    <fieldset className="new-game-fees">
      <legend>交易税费规则（仅新游戏生效）</legend>
      <div className="new-game-fees-presets" role="group" aria-label="交易税费快捷预设">
        {(Object.keys(TRADING_FEES_PRESETS) as TradingFeesPresetId[]).map((id) => (
          <button
            key={id}
            type="button"
            className="new-game-fees-preset-btn"
            onClick={() => applyPreset(id)}
          >
            {TRADING_FEES_PRESETS[id].label}
          </button>
        ))}
      </div>

      <div className="new-game-fees-section">
        <ToggleSwitch
          label="收取交易佣金（买卖双边按成交额计收）"
          checked={value.commissionEnabled}
          onChange={(commissionEnabled) =>
            patch({
              commissionEnabled,
              ...(commissionEnabled && value.commissionRatePct === "0" ? { commissionRatePct: "0.025" } : {}),
            })
          }
          hint="关闭后交易佣金与最低佣金均为 0，不向市场抽血。"
        />
        {value.commissionEnabled && (
          <div className="new-game-fees-grid">
            <div className="new-game-fees-field">
              <label htmlFor={commissionRateId}>佣金费率（%，双边）</label>
              <input
                id={commissionRateId}
                type="text"
                inputMode="decimal"
                value={value.commissionRatePct}
                onChange={(e) => patch({ commissionRatePct: e.currentTarget.value })}
                aria-label="佣金费率百分比"
              />
            </div>
            <div className="new-game-fees-field">
              <span>最低佣金方式</span>
              <Segmented
                label="最低佣金方式"
                value={value.commissionMinMode}
                options={MIN_MODE_OPTIONS}
                onChange={(commissionMinMode) =>
                  patch({
                    commissionMinMode,
                    ...(commissionMinMode === "standard"
                      ? { commissionMinYuan: "5.00" }
                      : commissionMinMode === "none"
                        ? { commissionMinYuan: "0.00" }
                        : {}),
                  })
                }
              />
            </div>
            {value.commissionMinMode === "custom" && (
              <div className="new-game-fees-field">
                <label htmlFor={commissionMinId}>自定义最低佣金（元）</label>
                <input
                  id={commissionMinId}
                  type="text"
                  inputMode="decimal"
                  value={value.commissionMinYuan}
                  onChange={(e) => patch({ commissionMinYuan: e.currentTarget.value })}
                  aria-label="自定义最低佣金"
                />
              </div>
            )}
          </div>
        )}
      </div>

      <div className="new-game-fees-section">
        <ToggleSwitch
          label="收取卖出印花税（仅卖出单边按成交额计收）"
          checked={!stampTaxLockedZero && value.stampTaxEnabled}
          disabledReason={
            stampTaxLockedZero ? "已选择公司系统「不扣税」模式，卖出印花税固定免收（0%）" : null
          }
          onChange={(stampTaxEnabled) =>
            patch({
              stampTaxEnabled,
              ...(stampTaxEnabled && value.stampTaxRatePct === "0" ? { stampTaxRatePct: "0.05" } : {}),
            })
          }
          hint="A 股现行标准为卖出单边 0.05%（千分之 0.5）；可设为 0% 免收或自定义百分比。"
        />
        {!stampTaxLockedZero && value.stampTaxEnabled && (
          <div className="new-game-fees-grid">
            <div className="new-game-fees-field">
              <label htmlFor={stampTaxRateId}>卖出印花税率（%，仅卖出）</label>
              <input
                id={stampTaxRateId}
                type="text"
                inputMode="decimal"
                value={value.stampTaxRatePct}
                onChange={(e) => patch({ stampTaxRatePct: e.currentTarget.value })}
                aria-label="卖出印花税率百分比"
              />
            </div>
          </div>
        )}
      </div>

      <p className="new-game-fees-note">
        过户费按当前 A 股基线双边 0.001%（0.01‰）收取；以上税费对玩家与全部 NPC 账户统一生效。
      </p>
      {error !== null && (
        <p className="new-game-fees-error" role="alert">
          {error}
        </p>
      )}
    </fieldset>
  );
}
