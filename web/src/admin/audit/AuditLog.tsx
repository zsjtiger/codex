import { useI18n } from "../../locales/i18n";
import {
  accountLabels,
  fields,
  type Action,
  type Quotas,
} from "../users/quotas";
import { planName } from "../plans/AdminPlans";
import { executionLabel } from "../execution/AdminExecution";

export type Entry = {
  id: number;
  actor: string;
  target: string;
  time: string;
  action:
    | Action
    | "model_change"
    | "edit_plan"
    | "runtime_control"
    | "cancel_job"
    | "assign_job"
    | "request_interrupt";
  details: {
    model?: string;
    job?: string;
    from?: string | null;
    to?: string | null;
    name?: string;
    environment?: string;
    operation?: string;
    label?: string;
    previous?: Quotas & { turns_per_minute?: number };
    current?: Quotas & { id?: string; turns_per_minute?: number };
    old_plan?: string | null;
    new_plan?: string | null;
    before: number | null;
    after: number | null;
  };
};

export function AuditLog({ audit }: { audit: Entry[] }) {
  const zh = useI18n().locale === "zh";
  const { labels, quotaLabels, tr, fallback } = accountLabels(zh);
  return (
    <>
      <p>{tr("最近 100 条管理操作", "Latest 100 administrative actions")}</p>
      <div className="ba-scroll">
        <table>
          <thead>
            <tr>
              {[
                tr("时间", "Time"),
                tr("管理员", "Admin"),
                tr("用户", "User"),
                tr("操作", "Action"),
              ].map((s) => (
                <th key={s}>{s}</th>
              ))}
            </tr>
          </thead>
          <tbody>
            {audit.map((row) => (
              <tr key={row.id}>
                <td>{new Date(row.time).toLocaleString()}</td>
                <td>{row.actor}</td>
                <td>
                  {row.action === "runtime_control"
                    ? row.details.name
                    : row.action === "edit_plan"
                      ? planName(row.details.current?.id, zh)
                      : row.action === "model_change"
                        ? row.details.model
                        : row.target}
                </td>
                <td>
                  {row.action === "assign_job" ? (
                    <>
                      {tr("改派任务", "Assign job")} · {row.details.job} ·{" "}
                      {row.details.from ?? tr("自动", "Auto")} →{" "}
                      {row.details.to ?? tr("自动", "Auto")}
                    </>
                  ) : row.action === "runtime_control" ? (
                    executionLabel(row.details.operation ?? "", zh)
                  ) : row.action === "request_interrupt" ||
                    row.action === "cancel_job" ? (
                    executionLabel(row.action, zh) + " · " + row.details.job
                  ) : row.action === "edit_plan" ? (
                    <>
                      {tr("更新套餐", "Edit plan")}
                      {(["turns_per_minute", ...fields] as const).map(
                        (k) =>
                          row.details.previous?.[k] !==
                            row.details.current?.[k] && (
                            <div key={k}>
                              {k === "turns_per_minute"
                                ? tr("轮次 / 分钟", "Turns/min")
                                : quotaLabels[k]}{" "}
                              {row.details.previous?.[k] ?? "∞"} →{" "}
                              {row.details.current?.[k] ?? "∞"}
                            </div>
                          ),
                      )}
                    </>
                  ) : row.action === "assign_plan" ? (
                    <>
                      {planName(row.details.old_plan, zh)} →{" "}
                      {planName(row.details.new_plan, zh)}
                    </>
                  ) : row.action === "model_change" ? (
                    <>
                      {row.details.operation === "save_model"
                        ? tr("保存模型", "Save model")
                        : row.details.operation === "add_key"
                          ? tr("添加密钥", "Add key")
                          : tr("移除密钥", "Remove key")}{" "}
                      {row.details.label}
                    </>
                  ) : (
                    labels[row.action]
                  )}{" "}
                  {row.action === "set_quotas" &&
                    fields.map((k) => (
                      <div key={k}>
                        {quotaLabels[k]} {row.details.previous?.[k] ?? "∞"} →{" "}
                        {row.details.current?.[k] ?? "∞"}
                      </div>
                    ))}
                  {row.action.endsWith("limit") && (
                    <span>
                      {row.details.before ?? fallback} →{" "}
                      {row.details.after ?? fallback}
                    </span>
                  )}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
        {!audit.length && <p>{tr("暂无操作记录", "No actions yet")}</p>}
      </div>
    </>
  );
}
