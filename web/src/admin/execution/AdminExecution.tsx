import { useState, useEffect } from "react";
import { api } from "../../services/http/client";
import { useI18n } from "../../locales/i18n";

type Job = {
  elapsed_ms: number | null;
  executor: string | null;
  id: string;
  kind: string;
  model: string | null;
  email: string | null;
  status: string;
  created: string;
  finished: string | null;
  environment: string | null;
  workspace: string;
};
type Runtime = {
  isolated: boolean;
  pool: boolean;
  authorized: boolean;
  slots: { name: string; job: string | null }[];
  id: string;
  name: string;
  workspace: string;
  paused: boolean;
  read_only: boolean;
  remote: boolean;
  connected: boolean;
  queued: number;
  running: number;
  monitor: boolean;
  seen: string | null;
  online: boolean;
  cores: number;
  load: number;
  total: number;
  available: number;
  disk: number;
  reachable: boolean;
};
export function executionLabel(action: string, zh: boolean) {
  const names: Record<string, [string, string]> = {
    create_pool: ["新建隔离执行池", "Create isolated pool"],
    rotate_pool: ["签发执行令牌", "Issue execution token"],
    revoke_pool: ["撤销执行令牌", "Revoke execution token"],
    pause: ["暂停调度", "Pause"],
    resume: ["恢复调度", "Resume"],
    read_only: ["设为只读", "Set read-only"],
    restore_policy: ["恢复默认策略", "Restore default policy"],
    issue_monitor: ["生成监控令牌", "Issue monitor token"],
    revoke_monitor: ["撤销监控", "Revoke monitoring"],
    request_interrupt: ["请求中断", "Request interrupt"],
    cancel_job: ["取消排队", "Cancel queued job"],
  };
  return names[action]?.[zh ? 0 : 1] ?? action;
}
export function AdminExecution({
  tab,
  revision,
}: {
  tab: string;
  revision: number;
}) {
  const zh = useI18n().locale === "zh";
  const tr = (a: string, b: string) => (zh ? a : b);
  const jobs = tab === "jobs",
    workers = tab === "workers";
  const [filter, select] = useState("");
  const [offset, page] = useState(0);
  const [rows, show] = useState<(Job | Runtime)[]>();
  const [error, fail] = useState("");
  const [notice, notify] = useState("");
  const [poolId, setPoolId] = useState("");
  const [token, reveal] = useState("");
  const [busy, saving] = useState(false);
  const [tick, refresh] = useState(0);
  const statuses: Record<string, string> = {
    queued: tr("排队中", "Queued"),
    starting: tr("启动中", "Starting"),
    running: tr("运行中", "Running"),
    completed: tr("已完成", "Completed"),
    interrupted: tr("已中断", "Interrupted"),
    failed: tr("失败", "Failed"),
  };
  const url =
    (jobs ? "/admin/jobs" : "/admin/runtimes") +
    "?status=" +
    (workers ? "workers" : filter) +
    "&offset=" +
    offset;
  useEffect(() => {
    let live = true;
    let timer: number;
    async function read() {
      try {
        const data = await api<(Job | Runtime)[]>("GET", url);
        if (live) {
          show(data);
          fail("");
        }
      } catch (e) {
        if (live) {
          show(undefined);
          fail(String(e));
          reveal("");
        }
      } finally {
        if (live) timer = window.setTimeout(read, 15000);
      }
    }
    void read();
    return () => {
      live = false;
      window.clearTimeout(timer);
    };
  }, [url, tick, revision]);
  function go(n: number) {
    page(n);
    show(undefined);
    notify("");
    reveal("");
  }
  async function act(row: Runtime | Job, action: string) {
    const label = executionLabel(action, zh);
    const hint =
      action === "create_pool"
        ? tr(
            "每个任务使用新容器，工作卷按用户和会话隔离。只向受信任的执行节点提供令牌。",
            "Each task uses a fresh container with storage scoped to its user and chat. Only share credentials with trusted workers.",
          )
        : action === "rotate_pool" || action === "revoke_pool"
          ? tr(
              "旧令牌将失效，所有执行节点会断开，正在运行的任务可能失败。",
              "All existing workers will disconnect. Active jobs may fail.",
            )
          : action === "issue_monitor"
            ? tr(
                "原令牌将失效，历史心跳会清除。",
                "Replaces the previous token and clears heartbeat data.",
              )
            : action === "pause"
              ? tr(
                  "已启动任务将继续，排队任务保留。",
                  "Started jobs continue. Queued jobs wait.",
                )
              : "";
    if (
      !confirm(
        label +
          " · " +
          ("name" in row ? row.workspace + " / " + row.name : row.id) +
          "?\n" +
          hint,
      )
    )
      return;
    saving(true);
    notify("");
    reveal("");
    try {
      const result = jobs
        ? await api<void>("POST", "/admin/jobs/" + row.id + "/stop")
        : await api<{ token?: string; id?: string; name?: string }>(
            "POST",
            "/admin/runtimes/" + row.id,
            {
              action,
            },
          );
      if (result?.token) {
        setPoolId(result.id ?? "");
        reveal(result.token);
      }
      notify(label + " ✓");
      refresh((v) => v + 1);
    } catch (e) {
      notify(String(e));
    } finally {
      saving(false);
    }
  }
  const button = (r: Runtime | Job, a: string) => (
    <button disabled={busy} onClick={() => void act(r, a)}>
      {executionLabel(a, zh)}
    </button>
  );
  const cols = jobs
    ? [
        tr("任务", "Task"),
        tr("账号", "Account"),
        tr("环境", "Environment"),
        tr("状态", "Status"),
        tr("提交 / 结束", "Submitted / finished"),
        tr("操作", "Action"),
      ]
    : workers
      ? [
          tr("监控节点", "Monitor"),
          tr("心跳", "Heartbeat"),
          tr("服务端口", "Service port"),
          tr("1 分钟负载 / 核数", "1m load / cores"),
          tr("可用 / 总内存", "Available / total RAM"),
          tr("磁盘可用", "Free disk"),
          tr("操作", "Action"),
        ]
      : [
          tr("执行环境", "Environment"),
          tr("连接", "Connection"),
          tr("运行 / 排队", "Running / queued"),
          tr("轮次策略", "Turn policy"),
          tr("操作", "Action"),
        ];
  const time = (s: string) => new Date(s).toLocaleString();
  const gb = (n: number) => (n / 1024).toFixed(1) + " GiB";
  return (
    <div className="ba-execution">
      <div className="ba-row">
        <h2>
          {jobs
            ? tr("Agent 任务", "Agent jobs")
            : workers
              ? tr("Worker 监控", "Worker monitoring")
              : tr("沙箱与执行环境", "Sandboxes & environments")}
        </h2>
        {jobs && (
          <select
            aria-label={tr("任务状态", "Job status")}
            value={filter}
            onChange={(e) => {
              select(e.target.value);
              go(0);
            }}
          >
            <option value="">{tr("全部状态", "All statuses")}</option>
            {Object.entries(statuses)
              .filter(([k]) => k !== "starting")
              .map(([k, v]) => (
                <option key={k} value={k}>
                  {k === "queued" ? tr("排队及启动中", "Queued & starting") : v}
                </option>
              ))}
          </select>
        )}
        <small>{tr("每 15 秒刷新", "Refreshes every 15s")}</small>
      </div>
      <p>
        {jobs
          ? tr(
              "启动中的任务已被领取。中断请求发出后，请以最终状态为准。",
              "Starting jobs have been claimed. Check final status after requesting an interrupt.",
            )
          : workers
            ? tr(
                "执行池显示已连接的执行节点及任务，主机资源见「集群」。其他环境由 worker_heartbeat.py 上报主机指标，超过 90 秒无心跳显示为离线。",
                "Pools show live slots. See Cluster for host resources. Other environments use worker_heartbeat.py for metrics and go offline after 90 seconds without a heartbeat.",
              )
            : tr(
                "执行池显示所有实例的连接，直连环境只显示当前实例。只读策略为后续普通轮次禁写、禁网，暂停调度保留队列。",
                "Pool connections are cluster-wide. Direct connections reflect this server only. Read-only restricts writes and network for future regular turns. Pausing preserves the queue.",
              )}
      </p>
      {notice && <p role="status">{notice}</p>}
      {token && (
        <div className="ba-secret">
          <label>
            {poolId ? (
              <>
                {tr("执行池 ID", "Pool ID")} <code>{poolId}</code>
                <p>
                  {tr(
                    "仅显示一次，请安全保存 WORKER_EXECUTION_TOKEN",
                    "Save WORKER_EXECUTION_TOKEN securely. Shown once.",
                  )}
                </p>
              </>
            ) : (
              tr(
                "仅显示一次，请安全保存 WORKER_MONITOR_TOKEN",
                "Save WORKER_MONITOR_TOKEN securely. Shown once.",
              )
            )}
            <input readOnly onFocus={(e) => e.target.select()} value={token} />
          </label>
          <button onClick={() => reveal("")}>{tr("关闭", "Dismiss")}</button>
        </div>
      )}
      {error ? (
        <p role="alert">{error}</p>
      ) : !rows ? (
        <p>{tr("加载中…", "Loading…")}</p>
      ) : (
        <>
          <div className="ba-scroll">
            <table>
              <thead>
                <tr>
                  {cols.map((c) => (
                    <th key={c}>{c}</th>
                  ))}
                </tr>
              </thead>
              <tbody>
                {rows.slice(0, 30).map((r) => {
                  if ("kind" in r)
                    return (
                      <tr key={r.id}>
                        <td title={r.id}>
                          <b>{r.kind}</b> · {r.model ?? "—"}
                          <small className="ba-email">{r.id.slice(0, 8)}</small>
                        </td>
                        <td>{r.email ?? "—"}</td>
                        <td>
                          {r.workspace}
                          <small className="ba-email">
                            {r.environment ?? "—"}
                            {r.executor ? " / " + r.executor : ""}
                          </small>
                        </td>
                        <td>{statuses[r.status] ?? r.status}</td>
                        <td>
                          {time(r.created)}
                          <small className="ba-email">
                            {r.finished ? time(r.finished) : "—"}
                            {r.elapsed_ms != null && (
                              <> · {tr("执行耗时", "Elapsed")} {(r.elapsed_ms / 1000).toFixed(2)} s</>
                            )}
                          </small>
                        </td>
                        <td>
                          {r.status === "queued"
                            ? button(r, "cancel_job")
                            : r.status === "running"
                              ? button(r, "request_interrupt")
                              : "—"}
                        </td>
                      </tr>
                    );
                  const name = (
                    <td title={r.id}>
                      <b>{r.name}</b>
                      <small className="ba-email">
                        {r.workspace} ·{" "}
                        {r.pool
                          ? tr("执行池", "Pool")
                          : r.remote
                            ? tr("远程", "Remote")
                            : tr("本地", "Local")}
                      </small>
                    </td>
                  );
                  if (workers && r.pool)
                    return (
                      <tr key={r.id}>
                        {name}
                        <td colSpan={5}>
                          {r.slots.length === 0
                            ? tr("无执行节点在线", "No connected executors")
                            : r.slots.map((s) => (
                                <div key={s.name}>
                                  {s.name} ·{" "}
                                  {s.job
                                    ? tr("忙碌", "Busy") +
                                      " · " +
                                      s.job.slice(0, 8)
                                    : tr("空闲", "Idle")}
                                </div>
                              ))}
                        </td>
                        <td>
                          {r.paused
                            ? tr("已暂停", "Paused")
                            : r.authorized
                              ? tr("可调度", "Enabled")
                              : tr("令牌已撤销", "Revoked")}
                        </td>
                      </tr>
                    );
                  return workers ? (
                    <tr key={r.id}>
                      {name}
                      <td>
                        <span className={r.online ? "ba-on" : "ba-off"}>
                          {!r.seen
                            ? tr("待上报", "Pending")
                            : r.online
                              ? tr("在线", "Online")
                              : tr("离线", "Offline")}
                        </span>
                        <small className="ba-email">
                          {r.seen ? time(r.seen) : "—"}
                        </small>
                      </td>
                      <td>
                        {!r.seen
                          ? "—"
                          : r.reachable
                            ? tr("可达", "Reachable")
                            : tr("不可达", "Unreachable")}
                      </td>
                      <td>
                        {r.seen ? r.load.toFixed(2) + " / " + r.cores : "—"}
                      </td>
                      <td>
                        {r.seen ? gb(r.available) + " / " + gb(r.total) : "—"}
                      </td>
                      <td>{r.seen ? gb(r.disk) : "—"}</td>
                      <td>{button(r, "revoke_monitor")}</td>
                    </tr>
                  ) : (
                    <tr key={r.id}>
                      {name}
                      <td>
                        {r.pool ? (
                          <>
                            <span>
                              {r.isolated ? tr("按会话隔离", "Isolated chats") : tr("共享工作卷", "Shared volume")}
                              {" · "}{r.slots.length} {tr("节点在线", "online")}
                            </span>
                            {r.slots.map((s) => (
                              <small key={s.name} className="ba-email">
                                {s.name} ·{" "}
                                {s.job
                                  ? tr("忙碌", "Busy")
                                  : tr("空闲", "Idle")}
                              </small>
                            ))}
                          </>
                        ) : r.connected ? (
                          tr("已连接", "Connected")
                        ) : (
                          tr("未连接", "Disconnected")
                        )}
                      </td>
                      <td>
                        {r.running} / {r.queued}
                      </td>
                      <td>
                        {r.read_only
                          ? tr("只读", "Read-only")
                          : tr("默认", "Default")}{" "}
                        ·{" "}
                        {r.pool && !r.authorized
                          ? tr("令牌已撤销", "Revoked")
                          : r.paused
                            ? tr("已暂停", "Paused")
                            : tr("可调度", "Enabled")}
                      </td>
                      <td>
                        <div className="ba-row">
                          {button(r, r.paused ? "resume" : "pause")}
                          {button(
                            r,
                            r.read_only ? "restore_policy" : "read_only",
                          )}
                          {r.pool ? (
                            <>
                              {button(r, "rotate_pool")}
                              {r.authorized && button(r, "revoke_pool")}
                            </>
                          ) : (
                            <>
                              {button(r, "issue_monitor")}
                              {button(r, "create_pool")}
                            </>
                          )}
                        </div>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
            {!rows.length && <p>{tr("暂无记录", "No records")}</p>}
          </div>
          <footer>
            <button disabled={!offset} onClick={() => go(offset - 30)}>
              {tr("上一页", "Previous")}
            </button>
            <span>{offset / 30 + 1}</span>
            <button
              disabled={rows.length <= 30}
              onClick={() => go(offset + 30)}
            >
              {tr("下一页", "Next")}
            </button>
          </footer>
        </>
      )}
    </div>
  );
}
