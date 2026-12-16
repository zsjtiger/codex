import { Cluster } from "./cluster/Cluster";
import { AdminExecution } from "./execution/AdminExecution";
import { AdminDashboard } from "./dashboard/AdminDashboard";
import { AdminPlans, planName, type Plan } from "./plans/AdminPlans";
import { AdminModels } from "./models/AdminModels";
import { useEffect, useRef, useState } from "react";
import { api } from "../services/http/client";
import type { User } from "../shared/types/types";
import { useI18n } from "../locales/i18n";
import { SparkIcon } from "../shared/icons/icons";
import "./admin.css";

import { AuditLog, type Entry } from "./audit/AuditLog";
import { QuotaForm } from "./users/QuotaForm";
import {
  accountLabels,
  type Account,
  type Action,
  type Quotas,
} from "./users/quotas";

type Report = {
  plans: Record<string, Plan>;
  total: number;
  disabled: number;
  workspaces: number;
  tokens: number;
  default_limit: number;
  matched: number;
  users: Account[];
};

export function AdminConsole({
  user,
  onSignOut,
}: {
  user: User;
  onSignOut: () => void;
}) {
  const { locale } = useI18n();
  const { labels, tr, fallback } = accountLabels(locale === "zh");
  const [report, setReport] = useState<Report>();
  const [audit, setAudit] = useState<Entry[]>([]);
  const [tab, setTab] = useState("dashboard");
  const zh = locale === "zh";

  const history = tab === "audit";
  const [text, setText] = useState("");
  const [query, setQuery] = useState("");
  const [offset, setOffset] = useState(0);
  const [revision, refresh] = useState(0);
  const [target, setTarget] = useState<Account>();
  const [limit, setLimit] = useState("");
  const [saving, setSaving] = useState(false);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const dialog = useRef<HTMLDialogElement>(null);
  const inherited = target?.plan_id ? report?.plans[target.plan_id] : undefined;

  useEffect(() => {
    if (!user.platform_admin) return;
    if (tab !== "users" && !history) {
      setLoading(false);
      setError("");
      return;
    }
    let active = true;
    setLoading(true);
    setError("");
    const request = history
      ? api<Entry[]>("GET", "/admin/audit").then((rows) => {
          if (active) setAudit(rows);
        })
      : api<Report>(
          "GET",
          `/admin/users?q=${encodeURIComponent(query)}&offset=${offset}`,
        ).then((data) => {
          if (active) setReport(data);
        });
    request
      .catch((err) => {
        if (active) {
          setError(err.message);
          setAudit([]);
          setReport(undefined);
        }
      })
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => {
      active = false;
    };
  }, [user.platform_admin, tab, history, query, offset, revision]);

  useEffect(() => {
    if (target) dialog.current?.showModal();
  }, [target]);

  async function change(action: Action, quotas?: Quotas, plan?: string) {
    if (!target || saving) return;
    if (
      (action === "disable" || action === "revoke") &&
      !window.confirm(
        `${labels[action]} · ${target.email}\n${tr("所有登录会话将失效。已运行的任务会继续。", "All sessions will expire. Running jobs will continue.")}`,
      )
    )
      return;
    setSaving(true);
    setError("");
    try {
      await api(
        "PATCH",
        `/admin/users/${target.id}` + (action === "assign_plan" ? "/plan" : ""),
        action === "assign_plan"
          ? { plan_id: plan || null }
          : action === "set_limit"
            ? { action, limit: Number(limit) }
            : { action, ...quotas },
      );
      setNotice(`${target.email} · ${labels[action]} ✓`);
      dialog.current?.close();
      refresh((v) => v + 1);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  }

  return (
    <main className="ba-admin">
      <div className="ba-wrap">
        <header>
          <a href="/">
            <SparkIcon /> Baize
          </a>
          <span>{user.email}</span>
          <button onClick={onSignOut}>{tr("退出登录", "Sign out")}</button>
        </header>
        {!user.platform_admin ? (
          <section>
            <h1>
              {tr(
                "需要平台管理员权限",
                "Platform administrator access required",
              )}
            </h1>
            <a href="/">{tr("返回工作空间", "Back to workspace")}</a>
          </section>
        ) : (
          <>
            <div className="ba-row">
              <h1>{tr("平台管理", "Platform admin")}</h1>
              <button disabled={loading} onClick={() => refresh((v) => v + 1)}>
                ↻ {tr("刷新", "Refresh")}
              </button>
            </div>
            {report && tab === "users" && (
              <div className="ba-stats">
                {[
                  [tr("用户总数", "Users"), report.total],
                  [tr("已禁用", "Disabled"), report.disabled],
                  [tr("工作空间", "Workspaces"), report.workspaces],
                  [tr("近 30 天 Token", "Tokens · 30 days"), report.tokens],
                ].map(([key, value]) => (
                  <div key={key}>
                    {key}
                    <strong>{value.toLocaleString()}</strong>
                  </div>
                ))}
              </div>
            )}
            <nav>
              {[
                ["dashboard", tr("仪表盘", "Dashboard")],
                ["users", tr("用户与限额", "Users & limits")],
                ["plans", tr("套餐管理", "Plans")],
                ["models", tr("模型与密钥", "Models & keys")],
                ["cluster", tr("集群", "Cluster")],
                ["jobs", tr("任务管理", "Jobs")],
                ["sandboxes", tr("沙箱", "Sandboxes")],
                ["workers", "Worker"],
                ["audit", tr("操作记录", "Audit log")],
              ].map(([index, name]) => (
                <button
                  key={name}
                  aria-pressed={tab === index}
                  onClick={() => {
                    setTab(index);
                    setNotice("");
                  }}
                >
                  {name}
                </button>
              ))}
            </nav>
            {tab === "users" && (
              <form
                className="ba-row"
                onSubmit={(e) => {
                  e.preventDefault();
                  setOffset(0);
                  setQuery(text.trim());
                  refresh((v) => v + 1);
                  setNotice("");
                }}
              >
                <input
                  type="search"
                  aria-label={tr("搜索用户", "Search users")}
                  placeholder={tr(
                    "姓名、用户名或邮箱",
                    "Name, username or email",
                  )}
                  value={text}
                  onChange={(e) => setText(e.target.value)}
                />
                <button className="ba-solid">{tr("搜索", "Search")}</button>
                {report && (
                  <span>
                    {tr("默认每分钟对话轮次", "Default turns/min")} ·{" "}
                    {report.default_limit}
                  </span>
                )}
              </form>
            )}
            {notice && <p role="status">{notice}</p>}
            {error && !target && <p role="alert">{error}</p>}
            {tab === "cluster" ? (
              <Cluster revision={revision} />
            ) : ["jobs", "sandboxes", "workers"].includes(tab) ? (
              <AdminExecution key={tab} tab={tab} revision={revision} />
            ) : tab === "dashboard" ? (
              <AdminDashboard revision={revision} />
            ) : tab === "plans" ? (
              <AdminPlans revision={revision} />
            ) : tab === "models" ? (
              <AdminModels key={revision} />
            ) : loading ? (
              <p>{tr("加载中…", "Loading…")}</p>
            ) : history ? (
              <AuditLog audit={audit} />
            ) : (
              report && (
                <>
                  <div className="ba-scroll">
                    <table>
                      <thead>
                        <tr>
                          {[
                            tr("用户", "User"),
                            tr("状态", "Status"),
                            tr("套餐", "Plan"),
                            tr("有效会话", "Sessions"),
                            tr("轮次 / 分钟", "Turns/min"),
                            tr(
                              "输入 / 输出 Token · 30 天",
                              "Input / output tokens · 30 days",
                            ),
                            tr("操作", "Action"),
                          ].map((s) => (
                            <th key={s}>{s}</th>
                          ))}
                        </tr>
                      </thead>
                      <tbody>
                        {report.users.map((u) => (
                          <tr key={u.id}>
                            <td>
                              <b>{u.display_name}</b>{" "}
                              {u.username && <small>@{u.username}</small>}
                              <small className="ba-email">{u.email}</small>
                            </td>
                            <td>
                              <span className={u.disabled ? "ba-off" : "ba-on"}>
                                {u.disabled
                                  ? tr("已禁用", "Disabled")
                                  : tr("正常", "Active")}
                              </span>
                            </td>
                            <td>{planName(u.plan_id, zh)}</td>
                            <td>{u.sessions}</td>
                            <td>
                              {u.turns_per_minute ??
                                report.plans[u.plan_id ?? ""]
                                  ?.turns_per_minute ??
                                fallback}
                            </td>
                            <td>
                              {u.input.toLocaleString()} /{" "}
                              {u.output.toLocaleString()}
                            </td>
                            <td>
                              {u.platform_admin ? (
                                tr("平台管理员", "Admin")
                              ) : (
                                <button
                                  onClick={() => {
                                    setTarget(u);
                                    setLimit(
                                      String(
                                        u.turns_per_minute ??
                                          report.plans[u.plan_id ?? ""]
                                            ?.turns_per_minute ??
                                          report.default_limit,
                                      ),
                                    );
                                    setError("");
                                    setNotice("");
                                  }}
                                >
                                  {tr("管理", "Manage")}
                                </button>
                              )}
                            </td>
                          </tr>
                        ))}
                      </tbody>
                    </table>
                    {!report.users.length && (
                      <p>{tr("没有匹配的用户", "No matching users")}</p>
                    )}
                  </div>
                  <footer>
                    <span>
                      {report.matched} {tr("个账号", "accounts")} ·{" "}
                      {Math.floor(offset / 20) + 1} /{" "}
                      {Math.max(1, Math.ceil(report.matched / 20))}
                    </span>
                    <button
                      disabled={!offset}
                      onClick={() => setOffset(offset - 20)}
                    >
                      {tr("上一页", "Previous")}
                    </button>
                    <button
                      disabled={offset + 20 >= report.matched}
                      onClick={() => setOffset(offset + 20)}
                    >
                      {tr("下一页", "Next")}
                    </button>
                  </footer>
                </>
              )
            )}
            <dialog
              ref={dialog}
              aria-labelledby="account-heading"
              onCancel={(e) => {
                if (saving) e.preventDefault();
              }}
              onClose={() => {
                setTarget(undefined);
                setError("");
              }}
            >
              {target && (
                <>
                  <div className="ba-row">
                    <h2 id="account-heading">{target.display_name}</h2>
                    <button
                      disabled={saving}
                      onClick={() => dialog.current?.close()}
                    >
                      {tr("关闭", "Close")}
                    </button>
                  </div>
                  <p>{target.email}</p>
                  <form
                    className="ba-row"
                    onSubmit={(e) => {
                      e.preventDefault();
                      void change(
                        "assign_plan",
                        undefined,
                        String(new FormData(e.currentTarget).get("plan")),
                      );
                    }}
                  >
                    <select
                      aria-label={tr("套餐", "Plan")}
                      name="plan"
                      defaultValue={target.plan_id ?? ""}
                    >
                      <option value="">{planName(null, zh)}</option>
                      {["free", "pro", "enterprise"].map((id) => (
                        <option key={id} value={id}>
                          {planName(id, zh)}
                        </option>
                      ))}
                    </select>
                    <button disabled={saving}>{labels.assign_plan}</button>
                  </form>
                  <p>
                    {tr(
                      "分配后保留个人额度，未单独设置的项目继承套餐。",
                      "Personal overrides remain in effect. Other limits follow the plan.",
                    )}
                  </p>
                  <form
                    onSubmit={(e) => {
                      e.preventDefault();
                      void change("set_limit");
                    }}
                  >
                    <label>
                      {tr(
                        "每分钟最多提交的对话轮次",
                        "Maximum turns per minute",
                      )}
                      <input
                        type="number"
                        required
                        min={0}
                        max={10000}
                        value={limit}
                        onChange={(e) => setLimit(e.target.value)}
                      />
                    </label>
                    <p>
                      {tr(
                        "设为 0 可暂停新轮次，不影响现有任务。",
                        "Zero blocks new turns without stopping existing jobs.",
                      )}
                    </p>
                    <div className="ba-row">
                      <button className="ba-solid" disabled={saving}>
                        {tr("保存限额", "Save limit")}
                      </button>
                      <button
                        type="button"
                        disabled={saving}
                        onClick={() => change("reset_limit")}
                      >
                        {labels.reset_limit}
                      </button>
                    </div>
                  </form>
                  <QuotaForm
                    target={target}
                    inherited={inherited}
                    saving={saving}
                    onSave={(values) => void change("set_quotas", values)}
                  />
                  <footer>
                    <button
                      disabled={saving || !target.sessions}
                      onClick={() => change("revoke")}
                    >
                      {labels.revoke}
                    </button>
                    <button
                      className="ba-danger"
                      disabled={saving}
                      onClick={() =>
                        change(target.disabled ? "enable" : "disable")
                      }
                    >
                      {target.disabled ? labels.enable : labels.disable}
                    </button>
                  </footer>
                  {error && <p role="alert">{error}</p>}
                </>
              )}
            </dialog>
          </>
        )}
      </div>
    </main>
  );
}
