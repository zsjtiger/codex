import { useEffect, useState } from "react";
import { api, ApiError } from "../../services/http/client";
import { useI18n } from "../../locales/i18n";
import { warnings, type Metrics } from "./health";
import "./cluster.css";

type NodeRow = {
  id: string;
  started_at: string;
  last_seen: string;
  online: boolean;
  workers: number;
  jobs: number;
};
type Worker = {
  pool: string;
  workspace: string;
  environment: string;
  name: string;
  gateway: string;
  metrics: Metrics | null;
  job: string | null;
  isolated: boolean;
};
type Job = {
  id: string;
  environment: string;
  workspace: string;
  pool: string;
  worker: string | null;
  status: "queued" | "starting" | "running";
  paused: boolean;
  blocked: boolean;
  movable: boolean;
  created_at: string;
};
type Report = {
  at: string;
  current: string;
  nodes: NodeRow[];
  workers: Worker[];
  jobs: Job[];
  blocked: number;
  failed: number;
  expired: number;
  total: number;
};
const short = (id: string) => <code title={id}>{id.slice(0, 8)}</code>;
const size = (mb: number) => (mb / 1024).toFixed(1) + " GiB";

export function Cluster({ revision }: { revision: number }) {
  const zh = useI18n().locale === "zh";
  const tr = (a: string, b: string) => (zh ? a : b);
  const [offset, page] = useState(0);
  const [tick, refresh] = useState(0);
  const [data, show] = useState<Report>();
  const [error, fail] = useState("");
  const [result, notify] = useState("");
  const [busy, lock] = useState(false);
  useEffect(() => {
    let live = true;
    let timer: number;
    async function read() {
      try {
        const next = await api<Report>(
          "GET",
          "/admin/cluster?offset=" + offset,
        );
        if (!live) return;
        if (offset && !next.jobs.length) {
          page(Math.max(0, offset - 30));
          return;
        }
        show(next);
        fail("");
      } catch (e) {
        if (live) {
          fail(String(e));
          show(undefined);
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
  }, [offset, tick, revision]);

  async function act(job: Job, worker?: string) {
    const assign = worker !== undefined;
    const label = assign
      ? tr("改派至", "Assign to") +
        " " +
        (worker || tr("自动调度", "Automatic"))
      : job.status === "queued"
        ? tr("取消排队", "Cancel queued job")
        : tr("请求中断", "Interrupt");
    if (
      !confirm(
        label +
          " · " +
          job.id +
          "?" +
          (assign
            ? "\n" +
              tr(
                "后续轮次也将使用首次领取任务的节点。",
                "Future turns stay with the first worker to claim the job.",
              )
            : ""),
      )
    )
      return;
    lock(true);
    notify("");
    try {
      await api(
        "POST",
        "/admin/jobs/" + job.id + (assign ? "/assign" : "/stop"),
        assign ? { worker, expected: job.worker ?? "" } : undefined,
      );
      notify(label + " ✓");
    } catch (e) {
      notify(
        e instanceof ApiError && e.status === 409
          ? tr(
              "任务或节点状态已变化，请核对最新状态。",
              "Job or worker changed. Check the latest status.",
            )
          : String(e),
      );
    } finally {
      lock(false);
      refresh((n) => n + 1);
    }
  }
  if (!data)
    return (
      <p role={error ? "alert" : "status"}>
        {error || tr("加载中…", "Loading…")}
      </p>
    );
  const online = data.nodes.filter((n) => n.online).length;
  const alerts: string[] = [];
  const issues = {
    missing: tr("缺少近期指标", "No recent metrics"),
    load: tr("负载超过核数", "Load exceeds cores"),
    memory: tr("可用内存低于 10%", "Under 10% memory free"),
    disk: tr("可用磁盘低于 1 GiB", "Under 1 GiB disk free"),
  };
  for (const node of data.nodes)
    if (!node.online)
      alerts.push(
        "Gateway " +
          node.id.slice(0, 8) +
          tr(" 心跳超时", " heartbeat overdue"),
      );
  for (const w of data.workers) {
    const flags = warnings(w.metrics);
    if (flags.length)
      alerts.push(
        [
          w.workspace,
          w.environment,
          w.name,
          flags.map((f) => issues[f]).join(" / "),
        ].join(" · "),
      );
  }
  if (data.blocked)
    alerts.push(
      data.blocked +
        tr(
          " 个任务没有匹配的在线节点",
          " jobs without an eligible online worker",
        ),
    );
  if (data.expired)
    alerts.push(
      data.expired + tr(" 个执行租约已过期", " expired execution leases"),
    );
  if (data.failed)
    alerts.push(
      data.failed +
        tr(
          " 个任务在过去一小时因租约过期失败",
          " jobs failed due to lease expiry in the last hour",
        ),
    );
  const statuses = {
    running: tr("运行中", "Running"),
    starting: tr("启动中", "Starting"),
    queued: tr("排队中", "Queued"),
  };
  const time = (v: string) =>
    new Date(v).toLocaleString(zh ? "zh-CN" : "en-US", { hour12: false });
  return (
    <section className="ba-cluster ba-execution">
      <div className="ba-row">
        <h2>{tr("集群概览", "Cluster overview")}</h2>
        <small>
          {time(data.at)} · {tr("每 15 秒刷新", "Refreshes every 15s")}
        </small>
      </div>
      <div className="ba-stats">
        {[
          [
            tr("在线网关", "Online gateways"),
            online + " / " + data.nodes.length,
          ],
          [
            tr("忙碌节点", "Busy workers"),
            data.workers.filter((w) => w.job).length +
              " / " +
              data.workers.length,
          ],
          [tr("私有沙箱任务", "Private sandbox jobs"), data.total],
          [tr("告警", "Alerts"), alerts.length],
        ].map(([k, v]) => (
          <div key={k}>
            {k}
            <strong>{v}</strong>
          </div>
        ))}
      </div>
      {alerts.length > 0 && (
        <details open className="ba-alerts">
          <summary>
            {tr("需要关注", "Needs attention")} · {alerts.length}
          </summary>
          <ul>
            {alerts.map((a, i) => (
              <li key={i}>{a}</li>
            ))}
          </ul>
        </details>
      )}
      <h3>Gateway</h3>
      <div className="ba-scroll">
        <table>
          <thead>
            <tr>
              {[
                tr("实例", "Instance"),
                tr("状态", "Status"),
                "Worker",
                tr("在途任务", "Active jobs"),
                tr("启动时间", "Started"),
                tr("最近心跳", "Last heartbeat"),
              ].map((h) => (
                <th key={h}>{h}</th>
              ))}
            </tr>
          </thead>
          <tbody>
            {data.nodes.map((n) => (
              <tr key={n.id}>
                <td>
                  {short(n.id)}{" "}
                  {n.id === data.current && (
                    <small>{tr("当前", "Current")}</small>
                  )}
                </td>
                <td>
                  <span className={n.online ? "ba-on" : "ba-off"}>
                    {n.online ? tr("在线", "Online") : tr("离线", "Offline")}
                  </span>
                </td>
                <td>{n.workers}</td>
                <td>{n.jobs}</td>
                <td>{time(n.started_at)}</td>
                <td>{time(n.last_seen)}</td>
              </tr>
            ))}
          </tbody>
        </table>
        {!data.nodes.length && (
          <p>{tr("暂无网关心跳", "No gateway heartbeat yet")}</p>
        )}
      </div>
      <h3>{tr("Worker 主机资源", "Worker host resources")}</h3>
      <div className="ba-scroll">
        <table>
          <thead>
            <tr>
              {[
                tr("节点 / 执行池", "Worker / pool"),
                "Gateway",
                tr("任务", "Job"),
                tr("1 分钟负载 / 核数", "1m load / cores"),
                tr("可用 / 总内存", "Available / total RAM"),
                tr("根分区可用", "Root disk free"),
              ].map((h) => (
                <th key={h}>{h}</th>
              ))}
            </tr>
          </thead>
          <tbody>
            {data.workers.map((w) => (
              <tr key={w.pool + w.name}>
                <td>
                  {w.name}
                  <small className="ba-email">
                    {w.workspace} / {w.environment}
                  </small>
                </td>
                <td>{short(w.gateway)}</td>
                <td>{w.job ? short(w.job) : tr("空闲", "Idle")}</td>
                <td>
                  {w.metrics
                    ? w.metrics.load.toFixed(2) + " / " + w.metrics.cores
                    : "—"}
                </td>
                <td>
                  {w.metrics ? (
                    <>
                      {size(w.metrics.available)} / {size(w.metrics.total)}{" "}
                      <meter
                        value={w.metrics.total - w.metrics.available}
                        max={w.metrics.total}
                        aria-label={tr("已用内存", "RAM used")}
                      />
                    </>
                  ) : (
                    "—"
                  )}
                </td>
                <td>{w.metrics ? size(w.metrics.disk) : "—"}</td>
              </tr>
            ))}
          </tbody>
        </table>
        {!data.workers.length && (
          <p>{tr("暂无在线执行节点", "No workers connected")}</p>
        )}
      </div>
      <h3>{tr("私有沙箱任务", "Private sandbox jobs")}</h3>
      <p>
        {tr(
          "仅首次执行前可以在同一池内改派。已有工作卷的会话固定在原节点。",
          "Only new chats can be reassigned within their pool. Existing volumes stay on the original worker.",
        )}
      </p>
      {result && <p role="status">{result}</p>}
      <div className="ba-scroll">
        <table>
          <thead>
            <tr>
              {[
                tr("任务 / 执行池", "Job / pool"),
                tr("状态", "Status"),
                "Worker",
                tr("提交时间", "Submitted"),
                tr("操作", "Actions"),
              ].map((h) => (
                <th key={h}>{h}</th>
              ))}
            </tr>
          </thead>
          <tbody>
            {data.jobs.map((j) => (
              <tr key={j.id}>
                <td>
                  {short(j.id)}
                  <small className="ba-email">
                    {j.workspace} / {j.environment}
                  </small>
                </td>
                <td>
                  {j.blocked ? (
                    <span className="ba-off">
                      {tr("等待节点", "Waiting for worker")}
                    </span>
                  ) : j.paused && j.status === "queued" ? (
                    tr("调度暂停", "Paused")
                  ) : (
                    statuses[j.status]
                  )}
                </td>
                <td>{j.worker || tr("自动调度", "Automatic")}</td>
                <td>{time(j.created_at)}</td>
                <td>
                  {j.movable &&
                    (j.worker ||
                      data.workers.some((w) => w.pool === j.pool)) && (
                      <select
                        aria-label={tr("改派任务", "Reassign job") + " " + j.id}
                        value=":pick:"
                        disabled={busy}
                        onChange={(e) => void act(j, e.target.value)}
                      >
                        <option disabled value=":pick:">
                          {tr("改派…", "Assign…")}
                        </option>
                        {j.worker && (
                          <option value="">
                            {tr("自动调度", "Automatic")}
                          </option>
                        )}
                        {data.workers
                          .filter(
                            (w) => w.pool === j.pool && w.name !== j.worker,
                          )
                          .map((w) => (
                            <option key={w.name} value={w.name}>
                              {w.name}
                            </option>
                          ))}
                      </select>
                    )}
                  {j.status !== "starting" && (
                    <button disabled={busy} onClick={() => void act(j)}>
                      {j.status === "queued"
                        ? tr("取消排队", "Cancel")
                        : tr("请求中断", "Interrupt")}
                    </button>
                  )}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
        {!data.jobs.length && (
          <p>{tr("暂无排队或运行中的沙箱任务", "No active sandbox jobs")}</p>
        )}
      </div>
      {data.total > 30 && (
        <footer>
          <button disabled={offset === 0} onClick={() => page(offset - 30)}>
            {tr("上一页", "Previous")}
          </button>
          {offset + 1}–{offset + data.jobs.length} / {data.total}
          <button
            disabled={offset + 30 >= data.total}
            onClick={() => page(offset + 30)}
          >
            {tr("下一页", "Next")}
          </button>
        </footer>
      )}
    </section>
  );
}
