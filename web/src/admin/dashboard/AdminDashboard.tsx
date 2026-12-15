import { useState } from "react";
import { useReport } from "../useReport";
import { useI18n } from "../../locales/i18n";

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
