import { useState, useEffect } from "react";
import { api } from "../api/client";
import { useI18n } from "../i18n";

export type Plan = {
  id: string;
  members?: number;
  turns_per_minute: number;
  daily_tokens: number | null;
  monthly_tokens: number | null;
  max_sandboxes: number | null;
  daily_sandbox_seconds: number | null;
  storage_mib: number | null;
  max_active: number | null;
};
type Day = {
  day: string;
  signups: number;
  input: number;
  output: number;
  cost: number;
};
type Dashboard = {
  active: number;
  trend: Day[];
  models: {
    model: string | null;
    input: number;
    output: number;
    cost: number | null;
  }[];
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
function useReport<T>(path: string, revision: number) {
  const [data, setData] = useState<T>();
  const [error, setError] = useState("");
  useEffect(() => {
    let live = true;
    setData(undefined);
    setError("");
    api<T>("GET", path)
      .then((d) => {
        if (live) setData(d);
      })
      .catch((e) => {
        if (live) setError(String(e));
      });
    return () => {
      live = false;
    };
  }, [path, revision]);
  return { data, error };
}
const money = (v: number) =>
  "$" +
  v.toLocaleString("en-US", {
    minimumFractionDigits: 2,
    maximumFractionDigits: 6,
  });
export function AdminDashboard({ revision }: { revision: number }) {
  const zh = useI18n().locale === "zh";
  const [days, setDays] = useState(30);
  const [metric, select] = useState<"tokens" | "signups" | "cost">("tokens");
  const [index, inspect] = useState<number>();
  const { data, error } = useReport<Dashboard>(
    "/admin/dashboard?days=" + days,
    revision,
  );
  const points = data?.trend ?? [];
  const label = {
    tokens: zh ? "Token 用量" : "Tokens",
    signups: zh ? "新增用户" : "New users",
    cost: zh ? "预估成本" : "Est. cost",
  };
  const value = (d: Day) =>
    metric === "tokens" ? d.input + d.output : d[metric];
  const peak = Math.max(0, ...points.map(value));
  const focus = points[index ?? points.length - 1] ?? points.at(-1);
  const fmt = (v: number) =>
    metric === "cost" ? money(v) : v.toLocaleString();
  return (
    <>
      <div className="ba-row ba-period">
        <h2>{zh ? "运营概览" : "Overview"}</h2>
        {[7, 30, 90].map((n) => (
          <button
            aria-pressed={n === days}
            key={n}
            onClick={() => {
              setDays(n);
              inspect(undefined);
            }}
          >
            {n}
            {zh ? " 天" : " days"}
          </button>
        ))}
      </div>
      {error ? (
        <p role="alert">{error}</p>
      ) : !data ? (
        <p>{zh ? "加载中…" : "Loading…"}</p>
      ) : (
        <>
          <div className="ba-stats">
            {[
              [
                label.signups,
                points.reduce((s, d) => s + d.signups, 0).toLocaleString(),
              ],
              [
                zh ? "有用量的用户" : "Users with usage",
                data.active.toLocaleString(),
              ],
              [
                label.tokens,
                points
                  .reduce((s, d) => s + d.input + d.output, 0)
                  .toLocaleString(),
              ],
              [
                zh ? "托管模型预估成本" : "Est. managed cost",
                money(points.reduce((s, d) => s + d.cost, 0)),
              ],
            ].map(([k, v]) => (
              <div key={k}>
                {k}
                <strong>{v}</strong>
              </div>
            ))}
          </div>
          <section className="ba-chart">
            <div className="ba-row ba-period">
              {(["tokens", "signups", "cost"] as const).map((k) => (
                <button
                  key={k}
                  aria-pressed={metric === k}
                  onClick={() => select(k)}
                >
                  {label[k]}
                </button>
              ))}
              {focus && (
                <strong>
                  {focus.day} UTC · {fmt(value(focus))}
                </strong>
              )}
            </div>
            <div className="ba-bars" onMouseLeave={() => inspect(undefined)}>
              {points.map((d, i) => (
                <button
                  key={d.day}
                  aria-label={d.day + " " + fmt(value(d))}
                  onFocus={() => inspect(i)}
                  onClick={() => inspect(i)}
                  onMouseEnter={() => inspect(i)}
                  aria-pressed={focus === d}
                >
                  <span
                    style={{ height: peak ? (100 * value(d)) / peak + "%" : 0 }}
                  />
                </button>
              ))}
            </div>
            <div className="ba-axis">
              <span>{points[0]?.day}</span>
              <span>
                {zh ? "峰值" : "Peak"} {fmt(peak)}
              </span>
              <span>{points.at(-1)?.day}</span>
            </div>
          </section>
          <h2>{zh ? "模型用量与成本" : "Model usage and cost"}</h2>
          <p>
            {zh
              ? "按 UTC 自然日统计，含今天。未计价用量不计入成本。"
              : "UTC calendar days including today. Unpriced usage is excluded from costs."}
          </p>
          <div className="ba-scroll">
            <table>
              <thead>
                <tr>
                  {[
                    zh ? "模型" : "Model",
                    zh ? "输入 Token" : "Input tokens",
                    zh ? "输出 Token" : "Output tokens",
                    label.cost,
                  ].map((k) => (
                    <th key={k}>{k}</th>
                  ))}
                </tr>
              </thead>
              <tbody>
                {data.models.map((m) => (
                  <tr key={m.model ?? ""}>
                    <td>{m.model ?? (zh ? "未托管" : "Unmanaged")}</td>
                    <td>{m.input.toLocaleString()}</td>
                    <td>{m.output.toLocaleString()}</td>
                    <td>{m.cost == null ? "—" : money(m.cost)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
            {!data.models.length && <p>{zh ? "暂无用量" : "No usage yet"}</p>}
          </div>
        </>
      )}
    </>
  );
}

export function AdminPlans({ revision }: { revision: number }) {
  const zh = useI18n().locale === "zh";
  const { data, error } = useReport<Plan[]>("/admin/plans", revision);
  const [saving, busy] = useState(false);
  const [notice, setNotice] = useState("");
  const labels = {
    turns_per_minute: zh ? "轮次 / 分钟" : "Turns per minute",
    daily_tokens: zh ? "每日 Token" : "Daily tokens",
    monthly_tokens: zh ? "每月 Token" : "Monthly tokens",
    max_sandboxes: zh ? "同时运行的沙箱" : "Running sandboxes",
    daily_sandbox_seconds: zh ? "每日沙箱时长（秒）" : "Sandbox seconds/day",
    storage_mib: zh ? "附件存储（MiB）" : "Attachment storage (MiB)",
    max_active: zh ? "并发任务（含排队）" : "Active jobs (including queued)",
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
                    max={
                      k.endsWith("tokens")
                        ? Number.MAX_SAFE_INTEGER
                        : k === "storage_mib" || k === "daily_sandbox_seconds"
                          ? 2147483647
                          : 10000
                    }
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
