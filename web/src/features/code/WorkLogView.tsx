import { useMemo, useState } from "react";
import { ChevronIcon } from "../../shared/icons/icons";
import { tx } from "../../locales/i18n";
import type { WorkFile, WorkItem, WorkLog } from "./state/work";

const FILE_VERB: Record<string, string> = { add: "Added", delete: "Deleted", update: "Edited" };

/** Added and removed line counts of a unified diff. */
function diffCounts(diff: string): { added: number; removed: number } {
  let added = 0;
  let removed = 0;
  for (const line of diff.split("\n")) {
    if (line.startsWith("+") && !line.startsWith("+++")) added++;
    else if (line.startsWith("-") && !line.startsWith("---")) removed++;
  }
  return { added, removed };
}

function diffLineClass(line: string): string {
  if (line.startsWith("@@")) return "diff-hunk";
  if (line.startsWith("+") && !line.startsWith("+++")) return "diff-add-line";
  if (line.startsWith("-") && !line.startsWith("---")) return "diff-del-line";
  return "";
}

function StatusMark({ status }: { status: string }) {
  const label =
    status === "completed" ? tx("Done")
    : status === "failed" ? tx("Failed")
    : status === "declined" ? tx("Declined")
    : tx("Running…");
  return <span className={`work-status work-status-${status}`} role="img" aria-label={label} title={label} />;
}

/** A shell command. Open while it runs so its output streams in; the exit code shows when it ends. */
function CommandRow({ item }: { item: WorkItem }) {
  const running = item.status === "inProgress";
  const [open, setOpen] = useState(true);
  return (
    <div className="work-item">
      <button type="button" className="work-head" aria-expanded={open} onClick={() => setOpen(!open)}>
        <StatusMark status={item.status} />
        <code className="work-command">$ {item.command}</code>
        <ChevronIcon className={open ? "thinking-chevron thinking-chevron-open" : "thinking-chevron"} />
      </button>
      {open && (
        <>
          {item.output && <pre className="work-output">{item.output}</pre>}
          {!running && item.exitCode !== null && (
            <div className="work-foot muted small">
              {tx("exit")} {item.exitCode}
              {item.durationMs !== null ? ` · ${(item.durationMs / 1000).toFixed(1)}s` : ""}
            </div>
          )}
        </>
      )}
    </div>
  );
}

/** One changed file. Expanding shows its diff, with added and removed lines coloured. */
function FileChangeRow({ file, status }: { file: WorkFile; status: string }) {
  const [open, setOpen] = useState(false);
  const counts = diffCounts(file.diff);
  return (
    <div className="work-item">
      <button type="button" className="work-head" aria-expanded={open} onClick={() => setOpen(!open)}>
        <StatusMark status={status} />
        <span className="work-verb">{tx(FILE_VERB[file.kind] ?? "Edited")}</span>
        <code className="work-path">{file.path}</code>
        <span className="work-counts">
          <span className="diff-add-count">+{counts.added}</span> <span className="diff-del-count">−{counts.removed}</span>
        </span>
        <ChevronIcon className={open ? "thinking-chevron thinking-chevron-open" : "thinking-chevron"} />
      </button>
      {open && (
        <pre className="work-diff">
          {file.diff
            ? file.diff.split("\n").map((line, index) => (
                <span key={index} className={diffLineClass(line)}>
                  {line}
                  {"\n"}
                </span>
              ))
            : tx("No text diff.")}
        </pre>
      )}
    </div>
  );
}

/** Splits a unified diff into files. Each file's kind comes from its header: added, deleted or edited. */
function splitDiff(diff: string): WorkFile[] {
  return diff
    .split(/^(?=diff --git )/m)
    .filter((chunk) => chunk.trim() !== "")
    .map((chunk) => {
      const path =
        /^\+\+\+ b\/(.+)$/m.exec(chunk)?.[1] ??
        /^--- a\/(.+)$/m.exec(chunk)?.[1] ??
        /^diff --git a\/\S+ b\/(.+)$/m.exec(chunk)?.[1] ??
        "";
      const kind = /^--- \/dev\/null$/m.test(chunk) ? "add" : /^\+\+\+ \/dev\/null$/m.test(chunk) ? "delete" : "update";
      return { path, kind, diff: chunk };
    });
}

/**
 * Everything a code turn changed, as Codex reports it for the whole turn. It also covers files that
 * shell commands changed, which the per-file work log cannot see. Collapsed until opened.
 */
export function TurnChanges({ diff, defaultOpen = false }: { diff: string; defaultOpen?: boolean }) {
  const [open, setOpen] = useState(defaultOpen);
  const files = useMemo(() => splitDiff(diff), [diff]);
  const counts = diffCounts(diff);
  if (files.length === 0) return null;
  return (
    <div className="turn-changes">
      <button type="button" className="work-head" aria-expanded={open} onClick={() => setOpen(!open)}>
        <span className="work-verb">{tx("Changes")}</span>
        <span className="work-counts">
          {files.length} {tx(files.length === 1 ? "file" : "files")} · <span className="diff-add-count">+{counts.added}</span>{" "}
          <span className="diff-del-count">−{counts.removed}</span>
        </span>
        <ChevronIcon className={open ? "thinking-chevron thinking-chevron-open" : "thinking-chevron"} />
      </button>
      {open && files.map((file, index) => <FileChangeRow key={`${file.path}-${index}`} file={file} status="completed" />)}
    </div>
  );
}

/** The plan Codex is working from, with each step's state. */
function PlanView({ plan }: { plan: NonNullable<WorkLog["plan"]> }) {
  const mark = (status: string) => (status === "completed" ? "✓" : status === "inProgress" ? "◐" : "○");
  return (
    <div className="work-plan">
      <div className="muted small">{tx("Plan")}</div>
      {plan.explanation && <div className="muted small">{plan.explanation}</div>}
      <ul>
        {plan.steps.map((step, index) => (
          <li key={index} className={`plan-${step.status}`}>
            <span className="plan-mark" aria-hidden="true">{mark(step.status)}</span>
            <span>{step.step}</span>
          </li>
        ))}
      </ul>
    </div>
  );
}

/** Everything Codex has done in a turn so far, in order: commands, file changes and the plan. */
export function WorkLogView({ log }: { log: WorkLog }) {
  return (
    <div className="work-log">
      {log.plan && log.plan.steps.length > 0 && <PlanView plan={log.plan} />}
      {log.order.map((id) => {
        const item = log.items[id];
        if (!item) return null;
        if (item.type === "command") return <CommandRow key={id} item={item} />;
        return item.files.map((file, index) => <FileChangeRow key={`${id}-${index}`} file={file} status={item.status} />);
      })}
    </div>
  );
}
