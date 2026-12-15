import type { User } from "../../shared/types/types";

export const fields = [
  "daily_tokens",
  "monthly_tokens",
  "max_active",
  "max_sandboxes",
  "daily_sandbox_seconds",
  "storage_mib",
] as const;
export type Quotas = Record<(typeof fields)[number], number | null>;
export type Account = User &
  Quotas & {
    plan_id: string | null;
    username: string | null;
    disabled: boolean;
    turns_per_minute: number | null;
    sessions: number;
    stored_bytes: number;
    sandbox_active: number;
    sandbox_seconds: number;
    input: number;
    output: number;
  };
export type Action =
  | "disable"
  | "enable"
  | "revoke"
  | "set_limit"
  | "reset_limit"
  | "set_quotas"
  | "assign_plan";

export function quotaMaximum(key: keyof Quotas | "turns_per_minute") {
  if (key.endsWith("tokens")) return Number.MAX_SAFE_INTEGER;
  return key === "storage_mib" || key === "daily_sandbox_seconds"
    ? 2147483647
    : 10000;
}

export function accountLabels(zh: boolean) {
  const tr = (cn: string, en: string) => (zh ? cn : en);
  const quotaLabels = {
    daily_tokens: tr("每日 Token", "Daily tokens"),
    monthly_tokens: tr("每月 Token", "Monthly tokens"),
    max_sandboxes: tr("同时运行的沙箱", "Running sandboxes"),
    daily_sandbox_seconds: tr("每日沙箱时长（秒）", "Sandbox seconds/day"),
    storage_mib: tr("附件存储（MiB）", "Attachment storage (MiB)"),
    max_active: tr("并发任务（含排队）", "Active jobs (including queued)"),
  };
  const labels: Record<Action, string> = {
    disable: tr("禁用账号", "Disable account"),
    enable: tr("恢复账号", "Enable account"),
    revoke: tr("撤销所有会话", "Revoke sessions"),
    assign_plan: tr("分配套餐", "Assign plan"),
    set_quotas: tr("更新配额", "Update quotas"),
    set_limit: tr("设置限额", "Set limit"),
    reset_limit: tr("恢复默认", "Reset limit"),
  };
  return { quotaLabels, labels, tr, fallback: tr("默认", "Default") };
}
