import { accountLabels, quotaMaximum, type Quotas } from "../users/quotas";
import { api } from "../../services/http/client";
import { useState } from "react";
import { useReport } from "../useReport";
import { useI18n } from "../../locales/i18n";

export type Plan = Quotas & {
  id: string;
  members?: number;
  turns_per_minute: number;
};

export function planName(id: string | null | undefined, zh: boolean) {
  switch (id) {
    case "free":
      return zh ? "免费版" : "Free";
    case "pro":
      return zh ? "专业版" : "Pro";
    case "enterprise":
      return zh ? "企业版" : "Enterprise";
    default:
      return zh ? "未分配" : "Unassigned";
  }
}

export function AdminPlans({ revision }: { revision: number }) {
  const zh = useI18n().locale === "zh";
  const { data, error } = useReport<Plan[]>("/admin/plans", revision);
  const [saving, busy] = useState(false);
  const [notice, setNotice] = useState("");
  const labels = {
    turns_per_minute: zh ? "轮次 / 分钟" : "Turns per minute",
    ...accountLabels(zh).quotaLabels,
  };
  async function save(plan: Plan, form: HTMLFormElement) {
    const name = planName(plan.id, zh);
    if (
      !confirm(
        zh
          ? "更新" +
              name +
              "？将影响已分配的 " +
              plan.members +
              " 个账号，个人单独设置的额度保持不变。"
          : "Update " +
              name +
              " for " +
              plan.members +
              " accounts? Personal overrides are preserved.",
      )
    )
      return;
    const body = Object.fromEntries(
      Array.from(new FormData(form), ([key, v]) => [
        key,
        v === "" ? null : Number(v),
      ]),
    );
    busy(true);
    setNotice("");
    try {
      await api("PATCH", "/admin/plans/" + plan.id, body);
      setNotice(name + (zh ? "已更新" : " updated"));
    } catch (e) {
      setNotice(String(e));
    } finally {
      busy(false);
    }
  }
  return (
    <>
      <h2>{zh ? "套餐配额" : "Plan quotas"}</h2>
      <p>
        {zh
          ? "在「用户与限额」中分配套餐。个人额度优先，套餐留空表示不限，0 停用对应资源。沙箱额度不足时任务排队，附件额度不含工作卷。"
          : "Assign plans in Users & limits. Personal overrides take priority. Blank means unlimited. Zero disables that resource. Sandbox limits defer queued work. Attachment limits exclude volumes."}
      </p>
      {notice && <p role="status">{notice}</p>}
      {error ? (
        <p role="alert">{error}</p>
      ) : !data ? (
        <p>{zh ? "加载中…" : "Loading…"}</p>
      ) : (
        <div className="ba-plans">
          {data.map((p) => (
            <form
              key={p.id}
              onSubmit={(e) => {
                e.preventDefault();
                void save(p, e.currentTarget);
              }}
            >
              <div className="ba-row">
                <h2>{planName(p.id, zh)}</h2>
                <span>
                  {p.members}
                  {zh ? " 个账号" : " accounts"}
                </span>
              </div>
              {(Object.keys(labels) as (keyof typeof labels)[]).map((k) => (
                <label key={k}>
                  {labels[k]}
                  <input
                    name={k}
                    type="number"
                    min={0}
                    max={quotaMaximum(k)}
                    required={k === "turns_per_minute"}
                    defaultValue={p[k] ?? ""}
                    placeholder={zh ? "不限" : "Unlimited"}
                  />
                </label>
              ))}
              <button disabled={saving} className="ba-solid">
                {zh ? "保存套餐" : "Save plan"}
              </button>
            </form>
          ))}
        </div>
      )}
    </>
  );
}
