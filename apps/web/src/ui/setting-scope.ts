/** 设置项的生效范围：必须如实标注，避免玩家误以为开关对当前局或宿主生效。 */
export type SettingScope = "runtime" | "local" | "new-game" | "unsupported";

export const SETTING_SCOPE_LABELS: Record<SettingScope, string> = {
  runtime: "运行中生效 · 写入游戏宿主",
  local: "本机显示偏好",
  "new-game": "仅新游戏生效",
  unsupported: "当前版本未接入",
};
