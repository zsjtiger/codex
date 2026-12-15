import { useEffect, useState } from "react";
import { scheduled as scheduledApi, type TaskInput } from "../../services/http/resources";
import type { Frequency, Project, ScheduledRun, ScheduledTask } from "../../shared/types/types";
import { PlusIcon, SearchIcon } from "../../shared/icons/icons";
import { tx } from "../../locales/i18n";

const weekdays = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];

/** How a task repeats, in the times the scheduler uses (UTC). */
function describeRepeat(task: ScheduledTask): string {
  switch (task.frequency) {
    case "hourly":
      return `${tx("Hourly at")} :${task.time_of_day.slice(3)} UTC`;
    case "daily":
      return `${tx("Daily at")} ${task.time_of_day} UTC`;
    case "weekdays":
      return `${tx("Weekdays at")} ${task.time_of_day} UTC`;
    case "weekly":
      return `${tx(weekdays[(task.weekday ?? 1) - 1])}${tx("s at")} ${task.time_of_day} UTC`;
  }
}

/** "Today at 8:05 AM", "Yesterday at …", "Tomorrow at …" or a date, in the viewer's time zone. */
function whenLabel(iso: string): string {
  const date = new Date(iso);
  const now = new Date();
  const time = date.toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" });
  const offset = (days: number) => {
    const d = new Date(now);
    d.setDate(now.getDate() + days);
    return d.toDateString();
  };
  const day = date.toDateString();
  if (day === now.toDateString()) return `${tx("Today at")} ${time}`;
  if (day === offset(-1)) return `${tx("Yesterday at")} ${time}`;
  if (day === offset(1)) return `${tx("Tomorrow at")} ${time}`;
  return `${date.toLocaleDateString(undefined, { month: "short", day: "numeric" })} ${tx("at")} ${time}`;
}

interface ScheduledPageProps {
  workspaceId: string;
  /** Where the page opens: a new task for a project, or an existing task. */
  focus?: { projectId: string | null; taskId: string | null } | null;
  projects: Project[];
  canEdit: (task: ScheduledTask) => boolean;
  onOpenThread: (threadId: string) => void;
  onBack: () => void;
  onError: (message: string) => void;
}

/** Starting points for common scheduled tasks. Using one opens the new-task form filled in. */
const TEMPLATES: { id: string; name: string; prompt: string; frequency: Frequency; time_of_day: string; weekday: number }[] = [
  {
    id: "daily-news",
    name: "Daily news digest",
    prompt: "Summarise the most important news from today in five short bullet points, in the language I use with you.",
    frequency: "daily",
    time_of_day: "08:00",
    weekday: 1,
  },
  {
    id: "weekday-followups",
    name: "Weekday follow-ups",
    prompt: "List open items from my recent chats that need follow-up today, grouped by project, most urgent first.",
    frequency: "weekdays",
    time_of_day: "09:00",
    weekday: 1,
  },
  {
    id: "weekly-review",
    name: "Weekly review",
    prompt: "Summarise what I worked on this week and suggest three priorities for next week.",
    frequency: "weekly",
    time_of_day: "17:00",
    weekday: 5,
  },
];

const emptyForm = { name: "", prompt: "", frequency: "daily" as Frequency, time_of_day: "08:00", weekday: 1, project_id: "" };

/** Scheduled tasks start a new chat with their prompt on a schedule. Times are UTC. */
export function ScheduledPage({ workspaceId, focus, projects, canEdit, onOpenThread, onBack, onError }: ScheduledPageProps) {
  const [items, setItems] = useState<ScheduledTask[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);
  const [editingTask, setEditingTask] = useState<ScheduledTask | null>(null);
  const [form, setForm] = useState(emptyForm);
  const [query, setQuery] = useState("");
  const [tab, setTab] = useState<"yours" | "templates">("yours");
  const [showSearch, setShowSearch] = useState(false);
  const [runs, setRuns] = useState<ScheduledRun[]>([]);
  const [busy, setBusy] = useState(false);

  const reload = () =>
    scheduledApi
      .list(workspaceId)
      .then(setItems)
      .catch((err: unknown) => onError(err instanceof Error ? err.message : tx("Could not load scheduled tasks.")));

  useEffect(() => {
    void reload();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [workspaceId]);

  // Opened from a project: start a new task there, or show the task that was picked.
  useEffect(() => {
    if (!focus) return;
    if (focus.taskId) {
      setSelectedId(focus.taskId);
      setCreating(false);
    } else if (focus.projectId) {
      setSelectedId(null);
      setForm({ ...emptyForm, project_id: focus.projectId });
      setCreating(true);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [focus]);

  const selected = items.find((task) => task.id === selectedId) ?? null;

  useEffect(() => {
    setRuns([]);
    if (!selectedId) return;
    scheduledApi
      .runs(selectedId)
      .then(setRuns)
      .catch(() => setRuns([]));
  }, [selectedId, items]);

  /** Opens the form filled in with a task's current settings. */
  const startEdit = (task: ScheduledTask) => {
    setForm({
      name: task.name,
      prompt: task.prompt,
      frequency: task.frequency,
      time_of_day: task.time_of_day,
      weekday: task.weekday ?? 1,
      project_id: task.project_id ?? "",
    });
    setEditingTask(task);
  };

  const closeForm = () => {
    setCreating(false);
    setEditingTask(null);
    setForm(emptyForm);
  };

  const create = async () => {
    const body: TaskInput = {
      name: form.name.trim(),
      prompt: form.prompt.trim(),
      frequency: form.frequency,
      time_of_day: form.time_of_day,
      weekday: form.frequency === "weekly" ? form.weekday : null,
      project_id: form.project_id || null,
    };
    setBusy(true);
    try {
      if (editingTask) {
        await scheduledApi.update(editingTask.id, body);
        const id = editingTask.id;
        closeForm();
        await reload();
        setSelectedId(id);
        return;
      }
      const created = await scheduledApi.create(workspaceId, body);
      closeForm();
      setForm(emptyForm);
      await reload();
      setSelectedId(created.id);
    } catch (err) {
      onError(err instanceof Error ? err.message : tx("Could not create the task."));
    } finally {
      setBusy(false);
    }
  };

  const setEnabled = async (task: ScheduledTask, enabled: boolean) => {
    try {
      await scheduledApi.update(task.id, { enabled });
      await reload();
    } catch (err) {
      onError(err instanceof Error ? err.message : tx("Could not change the task."));
    }
  };

  const runNow = async (task: ScheduledTask) => {
    try {
      const result = await scheduledApi.runNow(task.id);
      await reload();
      onOpenThread(result.thread_id);
    } catch (err) {
      onError(err instanceof Error ? err.message : tx("Could not run the task."));
    }
  };

  const remove = async (task: ScheduledTask) => {
    try {
      await scheduledApi.remove(task.id);
      setSelectedId(null);
      await reload();
    } catch (err) {
      onError(err instanceof Error ? err.message : tx("Could not delete the task."));
    }
  };

  // The new task form.
  if (creating || editingTask) {
    return (
      <main className="customize-page">
        <div className="customize-inner">
          <button className="link-button" onClick={closeForm}>{tx("← Scheduled tasks")}</button>
          <h1 className="projects-header">{editingTask ? tx("Edit scheduled task") : tx("New scheduled task")}</h1>
          <form
            className="form-card"
            onSubmit={(event) => {
              event.preventDefault();
              void create();
            }}
          >
            <label className="field">
              <span>{tx("Name")}</span>
              <input value={form.name} onChange={(e) => setForm({ ...form, name: e.target.value })} maxLength={100} required />
            </label>
            <label className="field">
              <span>{tx("Instructions")}</span>
              <textarea
                value={form.prompt}
                onChange={(e) => setForm({ ...form, prompt: e.target.value })}
                rows={6}
                maxLength={100000}
                required
                placeholder={tx("What should the chat do each time it runs?")}
              />
            </label>
            <label className="field">
              <span>{tx("Repeats")}</span>
              <select value={form.frequency} onChange={(e) => setForm({ ...form, frequency: e.target.value as Frequency })}>
                <option value="hourly">{tx("Hourly")}</option>
                <option value="daily">{tx("Daily")}</option>
                <option value="weekdays">{tx("Weekdays")}</option>
                <option value="weekly">{tx("Weekly")}</option>
              </select>
            </label>
            {form.frequency === "weekly" && (
              <label className="field">
                <span>{tx("Day")}</span>
                <select value={form.weekday} onChange={(e) => setForm({ ...form, weekday: Number(e.target.value) })}>
                  {weekdays.map((day, index) => (
                    <option key={day} value={index + 1}>
                      {tx(day)}
                    </option>
                  ))}
                </select>
              </label>
            )}
            <label className="field">
              <span>{form.frequency === "hourly" ? tx("Minute past the hour (UTC)") : tx("Time (UTC)")}</span>
              <input
                type="time"
                value={form.frequency === "hourly" ? `00:${form.time_of_day.slice(3) || "00"}` : form.time_of_day}
                onChange={(e) => setForm({ ...form, time_of_day: e.target.value })}
                required
              />
            </label>
            <label className="field">
              <span>{tx("Project (optional)")}</span>
              <select value={form.project_id} onChange={(e) => setForm({ ...form, project_id: e.target.value })}>
                <option value="">{tx("No project")}</option>
                {projects.map((project) => (
                  <option key={project.id} value={project.id}>
                    {project.name}
                  </option>
                ))}
              </select>
            </label>
            <div className="form-actions">
              <button type="button" onClick={closeForm}>
                {tx("Cancel")}
              </button>
              <button className="primary" type="submit" disabled={busy || !form.name.trim() || !form.prompt.trim()}>
                {editingTask ? tx("Save changes") : tx("Create task")}
              </button>
            </div>
          </form>
        </div>
      </main>
    );
  }

  // The task page: next run, history, instructions and repeat.
  if (selected) {
    return (
      <main className="customize-page project-page">
        <div className="customize-inner">
          <nav className="project-crumbs">
            <button className="link-button" onClick={() => setSelectedId(null)}>{tx("Scheduled tasks")}</button>
            <span aria-hidden="true">/</span>
            <span>{selected.name}</span>
          </nav>
          <div className="task-heading">
            <h1 className="project-title">{selected.name}</h1>
            <div className="task-actions">
              <button className="primary" onClick={() => void runNow(selected)}>{tx("Run now")}</button>
              {canEdit(selected) && <button onClick={() => startEdit(selected)}>{tx("Edit")}</button>}
              <label className="switch-label">
                <span>{selected.enabled ? tx("Active") : tx("Paused")}</span>
                <input type="checkbox" className="switch" checked={selected.enabled} onChange={(e) => void setEnabled(selected, e.target.checked)} aria-label={tx("Active")} />
              </label>
            </div>
          </div>
          <p className="muted">
            {selected.enabled ? `${tx("Next run:")} ${whenLabel(selected.next_run_at)}` : tx("Paused. It will not run until it is turned on.")}
          </p>

          <div className="project-layout">
            <section className="project-main">
              <h2 className="section-label">{tx("History")}</h2>
              {runs.length === 0 && <p className="muted small">{tx("No runs yet.")}</p>}
              <div className="recent-list">
                {runs.map((run) => (
                  <button
                    key={run.id}
                    className="recent-row"
                    disabled={!run.thread_id}
                    onClick={() => run.thread_id && onOpenThread(run.thread_id)}
                  >
                    <span>{whenLabel(run.started_at)}</span>
                    <span className="muted small">
                      {run.needs_approval ? tx("Needed approval, skipped") : run.title ? tx("Open chat") : tx("Chat removed")}
                    </span>
                  </button>
                ))}
              </div>
            </section>

            <aside className="project-side">
              <div className="detail-rows">
                <div className="detail-row">
                  <div>
                    <div className="detail-label">{tx("Instructions")}</div>
                    <div className="muted small detail-value task-prompt">{selected.prompt}</div>
                  </div>
                </div>
                <div className="detail-row">
                  <div>
                    <div className="detail-label">{tx("Repeats")}</div>
                    <div className="muted small detail-value">{describeRepeat(selected)}</div>
                  </div>
                </div>
                <div className="detail-row">
                  <div>
                    <div className="detail-label">{tx("Permissions")}</div>
                    <div className="muted small detail-value">{tx("Asks before running commands.")}</div>
                  </div>
                </div>
                {canEdit(selected) && (
                  <div className="detail-actions">
                    <button onClick={() => void remove(selected)}>{tx("Delete task")}</button>
                  </div>
                )}
              </div>
            </aside>
          </div>
        </div>
      </main>
    );
  }

  // The list.
  const shown = items.filter((task) => {
    const q = query.trim().toLowerCase();
    return !q || task.name.toLowerCase().includes(q) || task.prompt.toLowerCase().includes(q);
  });
  return (
    <main className="customize-page">
      <div className="customize-inner">
        <button className="link-button" onClick={onBack}>{tx("← Back to chat")}</button>
        <div className="projects-header">
          <h1>{tx("Scheduled tasks")}</h1>
          <div className="task-toolbar">
            {showSearch && (
              <input
                className="project-search task-search"
                placeholder={tx("Search tasks")}
                aria-label={tx("Search tasks")}
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                autoFocus
              />
            )}
            <button className="icon-button" aria-label={tx("Search tasks")} onClick={() => setShowSearch(!showSearch)}>
              <SearchIcon />
            </button>
            <button className="primary add-button" onClick={() => setCreating(true)}>
              <PlusIcon width={16} height={16} /> {tx("New task")}
            </button>
          </div>
        </div>
        <div className="tabs-row" role="tablist">
          <button role="tab" aria-selected={tab === "yours"} className={`tab ${tab === "yours" ? "tab-active" : ""}`} onClick={() => setTab("yours")}>{tx("Yours")}</button>
          <button role="tab" aria-selected={tab === "templates"} className={`tab ${tab === "templates" ? "tab-active" : ""}`} onClick={() => setTab("templates")}>{tx("Templates")}</button>
        </div>
        {tab === "templates" && (
          <div className="projects-grid">
            {TEMPLATES.map((template) => (
              <button
                key={template.id}
                className="project-card task-card"
                onClick={() => {
                  setForm({
                    ...emptyForm,
                    name: template.name,
                    prompt: template.prompt,
                    frequency: template.frequency,
                    time_of_day: template.time_of_day,
                    weekday: template.weekday,
                  });
                  setCreating(true);
                }}
              >
                <span className="task-card-text">
                  <span className="project-card-name">{tx(template.name)}</span>
                  <span className="muted small task-card-prompt">{template.prompt}</span>
                </span>
              </button>
            ))}
          </div>
        )}
        {tab === "yours" && items.length === 0 && <p className="empty-state">{tx("No scheduled tasks yet.")}</p>}
        {tab === "yours" && items.length > 0 && shown.length === 0 && <p className="empty-state">{tx("No tasks match")} “{query}”.</p>}
        {tab === "yours" && <div className="projects-grid">
          {shown.map((task) => (
            <button key={task.id} className="project-card task-card" onClick={() => setSelectedId(task.id)}>
              <span className="task-card-text">
                <span className="project-card-name">{task.name}</span>
                <span className="muted small task-card-prompt">{task.prompt}</span>
                <span className="muted small">
                  {task.enabled ? tx("Active") : tx("Paused")} · {describeRepeat(task)}
                </span>
              </span>
            </button>
          ))}
        </div>}
      </div>
    </main>
  );
}
