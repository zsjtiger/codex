import { apiUrl } from "./config";
// Typed calls for the gateway's resource routes. Each function maps to one route in
// gateway/src/routes; see the gateway README for the full list.

import { api, ApiError } from "./client";
import { getToken } from "../storage/session";
import type {
  BackgroundTerminal,
  ConfigValueWrite,
  ExperimentalFeatures,
  Goal,
  WorkspaceDiff,
  CodexMemory,
  CodexPlugins,
  CodexSkills,
  McpServer,
  RateLimits,
  CheckoutEntry,
  CommandResult,
  CheckoutFile,
  FileMatch,
  TurnDiff,
  Artifact,
  ArtifactVersion,
  CatalogPlugin,
  Environment,
  Plugin,
  PluginManifest,
  ArtifactKind,
  Attachment,
  CodeRepo,
  CommitResult,
  GitHubRepo,
  MemoryImportResult,
  AuditEntry,
  Member,
  Workspace,
  FromChatResult,
  MemoryNote,
  MemoryView,
  ProjectNote,
  ProjectFileHit,
  ScheduledRun,
  Connector,
  Frequency,
  Project,
  ScheduledTask,
  SearchResults,
  Skill,
  Thread,
  ToolUseRecord,
  Turn,
  UsageReport,
} from "../../shared/types/types";

export const projects = {
  list: (ws: string) => api<Project[]>("GET", `/workspaces/${ws}/projects`),
  create: (ws: string, body: { name: string; instructions: string }) =>
    api<Project>("POST", `/workspaces/${ws}/projects`, body),
  update: (id: string, body: { name?: string; instructions?: string }) =>
    api<Project>("PATCH", `/projects/${id}`, body),
  remove: (id: string) => api<void>("DELETE", `/projects/${id}`),
};

export const skills = {
  list: (ws: string, kind: "skill" | "plugin") => api<Skill[]>("GET", `/workspaces/${ws}/skills?kind=${kind}`),
  create: (ws: string, body: { kind: "skill" | "plugin"; name: string; description: string; instructions: string }) =>
    api<Skill>("POST", `/workspaces/${ws}/skills`, body),
  update: (id: string, body: { enabled?: boolean; name?: string; description?: string; instructions?: string }) =>
    api<Skill>("PATCH", `/skills/${id}`, body),
  remove: (id: string) => api<void>("DELETE", `/skills/${id}`),
};

export const artifacts = {
  list: (ws: string, query = "") => api<Artifact[]>("GET", `/workspaces/${ws}/artifacts${query}`),
  create: (ws: string, body: { title: string; kind: ArtifactKind; content?: string; project_id?: string; thread_id?: string }) =>
    api<Artifact>("POST", `/workspaces/${ws}/artifacts`, body),
  update: (id: string, body: { title?: string; content?: string; project_id?: string | null }) =>
    api<Artifact>("PATCH", `/artifacts/${id}`, body),
  /** Earlier versions of a document, newest first. */
  versions: (id: string) => api<ArtifactVersion[]>("GET", `/artifacts/${id}/versions`),
  remove: (id: string) => api<void>("DELETE", `/artifacts/${id}`),
};

export interface TaskInput {
  name: string;
  prompt: string;
  frequency: Frequency;
  time_of_day: string;
  weekday?: number | null;
  project_id?: string | null;
}

export const members = {
  list: (ws: string) => api<Member[]>("GET", `/workspaces/${ws}/members`),
  add: (ws: string, body: { email: string; role: "admin" | "member" }) => api<Member>("POST", `/workspaces/${ws}/members`, body),
  changeRole: (ws: string, userId: string, role: "admin" | "member") =>
    api<Member>("PATCH", `/workspaces/${ws}/members/${userId}`, { role }),
  remove: (ws: string, userId: string) => api<void>("DELETE", `/workspaces/${ws}/members/${userId}`),
};

/** Single-use invite links for a workspace. */
export const invites = {
  create: (ws: string, role: "admin" | "member") =>
    api<{ token: string; role: string; expires_at: string }>("POST", `/workspaces/${ws}/invites`, { role }),
  preview: (token: string) => api<{ workspace_name: string; role: string; expires_at: string }>("GET", `/invites/${token}`),
  accept: (token: string) => api<{ workspace_id: string }>("POST", `/invites/${token}/accept`),
};

export const workspaceSettings = {
  update: (id: string, body: { name: string }) => api<Workspace>("PATCH", `/workspaces/${id}`, body),
  remove: (id: string) => api<void>("DELETE", `/workspaces/${id}`),
};

export const audit = {
  list: (ws: string, offset: number, limit = 50) =>
    api<AuditEntry[]>("GET", `/workspaces/${ws}/audit-logs?limit=${limit}&offset=${offset}`),
};

/** Notes kept for a project; they are added to the project's new chats. */
export const projectMemory = {
  list: (projectId: string) => api<ProjectNote[]>("GET", `/projects/${projectId}/memory`),
  add: (projectId: string, content: string) => api<ProjectNote>("POST", `/projects/${projectId}/memory`, { content }),
  remove: (projectId: string, noteId: string) => api<void>("DELETE", `/projects/${projectId}/memory/${noteId}`),
};

export const memory = {
  get: () => api<MemoryView>("GET", "/me/memory"),
  add: (content: string) => api<MemoryNote>("POST", "/me/memory", { content }),
  edit: (id: string, content: string) => api<MemoryNote>("PATCH", `/me/memory/${id}`, { content }),
  remove: (id: string) => api<void>("DELETE", `/me/memory/${id}`),
  setEnabled: (enabled: boolean) => api<void>("PUT", "/me/memory/enabled", { enabled }),
  setSearchChats: (enabled: boolean) => api<void>("PUT", "/me/memory/search-chats", { enabled }),
  /** Starts reading one chat for durable facts; returns the helper chat to poll. */
  startFromChat: (threadId: string) => api<{ helper: string }>("POST", "/me/memory/from-chat", { thread_id: threadId }),
  fromChatResult: (helper: string) => api<FromChatResult>("GET", `/me/memory/from-chat/${helper}`),
  /** Imports notes from pasted text (a string) or a file (a zip, .md or .txt). */
  importNotes: async (input: string | File): Promise<MemoryImportResult> => {
    const headers: Record<string, string> = { "content-type": typeof input === "string" ? "text/plain" : contentTypeOf(input) };
    const token = getToken();
    if (token) headers.authorization = `Bearer ${token}`;
    const response = await fetch(apiUrl("/me/memory/import"), { method: "POST", headers, body: input });
    if (!response.ok) {
      const data = await response.json().catch(() => null);
      throw new ApiError(response.status, data?.error?.code ?? "error", data?.error?.message ?? response.statusText);
    }
    return response.json();
  },
};

export const scheduled = {
  list: (ws: string) => api<ScheduledTask[]>("GET", `/workspaces/${ws}/scheduled-tasks`),
  create: (ws: string, body: TaskInput) => api<ScheduledTask>("POST", `/workspaces/${ws}/scheduled-tasks`, body),
  update: (id: string, body: Partial<TaskInput> & { enabled?: boolean }) =>
    api<ScheduledTask>("PATCH", `/scheduled-tasks/${id}`, body),
  remove: (id: string) => api<void>("DELETE", `/scheduled-tasks/${id}`),
  runs: (id: string) => api<ScheduledRun[]>("GET", `/scheduled-tasks/${id}/runs`),
  runNow: (id: string) => api<{ thread_id: string }>("POST", `/scheduled-tasks/${id}/run`),
};

export const search = (ws: string, q: string) =>
  api<SearchResults>("GET", `/workspaces/${ws}/search?q=${encodeURIComponent(q)}`);

/** A model the environment's codex runtime offers. */
export interface ModelOption {
  model: string;
  display_name: string;
  is_default: boolean;
  efforts: string[];
}

export const environments = {
  list: (ws: string) => api<Environment[]>("GET", `/workspaces/${ws}/environments`),
  models: (id: string) => api<ModelOption[]>("GET", `/environments/${id}/models`),
  /** The plugins codex has installed in this environment, and any marketplace it could not load. */
  codexPlugins: (id: string) => api<CodexPlugins>("GET", `/environments/${id}/codex-plugins`),
  /** The skills codex discovers in this environment now, with any that it could not read. */
  codexSkills: (id: string) => api<CodexSkills>("GET", `/environments/${id}/codex-skills`),
  /** Clears codex's own memory in this environment. Only workspace admins can do this. */
  resetCodexMemory: (id: string) => api<void>("POST", `/environments/${id}/memory/reset`),
  /** Codex's own memory in this environment: how many past threads it has learned from, and whether it is ready. */
  codexMemory: (id: string) => api<CodexMemory>("GET", `/environments/${id}/memory`),
  /** Codex's config requirements in this environment, as codex reports them. Admins only. */
  configRequirements: (id: string) => api<unknown>("GET", `/environments/${id}/config/requirements`),
  /** Sets one codex config value. The key must not look like a secret. Admins only. */
  writeConfigValue: (id: string, body: ConfigValueWrite) => api<unknown>("PUT", `/environments/${id}/config/value`, body),
  /** Reloads codex's MCP servers from its config. Admins only. */
  reloadMcpServers: (id: string) => api<void>("POST", `/environments/${id}/config/mcp-reload`),
  /** Codex's experimental features and whether each is on. Admins only. */
  experimentalFeatures: (id: string) => api<ExperimentalFeatures>("GET", `/environments/${id}/experimental-features`),
  /** Turns experimental features on or off, by name. Admins only. */
  setExperimentalFeatures: (id: string, enablement: Record<string, boolean>) =>
    api<unknown>("PUT", `/environments/${id}/experimental-features`, { enablement }),
  /** Switches one of codex's skills on or off, by the name codex lists it under. Admins only. */
  setSkillEnabled: (id: string, name: string, enabled: boolean) =>
    api<{ effectiveEnabled: boolean }>("POST", `/environments/${id}/codex-skills/config`, { name, enabled }),
  /** Codex's own diagnostics for this environment. Admins only. */
  diagnostics: (id: string) => api<unknown>("GET", `/environments/${id}/diagnostics`),
  /** Every MCP server codex has in this environment, with its state and tools, as it is now. */
  mcpServers: (id: string) => api<McpServer[]>("GET", `/environments/${id}/mcp-servers`),
  /** The codex account's rate limits in this environment. */
  rateLimits: (id: string) => api<RateLimits>("GET", `/environments/${id}/rate-limits`),
};

/** GitHub repositories linked to the workspace for code sessions. */
export const repos = {
  list: (ws: string) => api<CodeRepo[]>("GET", `/workspaces/${ws}/repos`),
  link: (
    ws: string,
    body: { full_name?: string; url?: string; username?: string; token?: string; default_branch?: string },
  ) => api<CodeRepo>("POST", `/workspaces/${ws}/repos`, body),
  /** Adds an SSH repository: the gateway makes its key and pins the host. Not ready until checked. */
  addSsh: (ws: string, body: { url: string; default_branch?: string }) =>
    api<{ repo: CodeRepo; host_fingerprints: string }>("POST", `/workspaces/${ws}/repos/ssh`, body),
  /** Looks at the server's host key again. A changed key makes the repository wait for confirmation. */
  rescanHost: (id: string) => api<{ changed: boolean; repo: CodeRepo }>("POST", `/repos/${id}/rescan-host`),
  /** Confirms the host fingerprint, clones with the key, and makes the repository ready. */
  check: (id: string, fingerprint: string) => api<CodeRepo>("POST", `/repos/${id}/check`, { fingerprint }),
  /** Reads a git address's branches; nothing is stored. */
  probe: (ws: string, body: { url: string; username?: string; token?: string }) =>
    api<{ name: string | null; default_branch: string | null; branches: string[] }>("POST", `/workspaces/${ws}/repos/probe`, body),
  remove: (id: string) => api<void>("DELETE", `/repos/${id}`),
};

/** The user's GitHub account: connect through OAuth, then the repositories and branches it can reach. */
export const github = {
  status: () => api<{ connected: boolean; login: string | null }>("GET", "/github/status"),
  connect: () => api<{ url: string }>("POST", "/github/connect"),
  disconnect: () => api<void>("DELETE", "/github"),
  repos: (q: string) => api<GitHubRepo[]>("GET", `/github/repos?q=${encodeURIComponent(q)}`),
  branches: (fullName: string) => {
    const [owner, name] = fullName.split("/").map(encodeURIComponent);
    return api<string[]>("GET", `/github/repos/${owner}/${name}/branches`);
  },
};

export const threads = {
  create: (ws: string, body: { title: string; environment_id: string; project_id?: string | null; repo_id?: string | null }) =>
    api<Thread>("POST", `/workspaces/${ws}/threads`, body),
  /** Commits the code session's changes and pushes its branch. */
  commit: (id: string, message: string) => api<CommitResult>("POST", `/threads/${id}/commit`, { message }),
  setProject: (id: string, projectId: string | null) =>
    api<Thread>("PATCH", `/threads/${id}`, { project_id: projectId }),
  rename: (id: string, title: string) => api<Thread>("PATCH", `/threads/${id}`, { title }),
  archive: (id: string) => api<Thread>("PATCH", `/threads/${id}`, { archived: true }),
  remove: (id: string) => api<void>("DELETE", `/threads/${id}`),
  /** Saves a snapshot of the chat as a Markdown file in a project. */
  saveToProject: (id: string, projectId: string) =>
    api<Attachment>("POST", `/threads/${id}/save-to-project`, { project_id: projectId }),
  turns: (id: string) => api<Turn[]>("GET", `/threads/${id}/turns?limit=100`),
  toolUses: (id: string) => api<ToolUseRecord[]>("GET", `/threads/${id}/tool-uses?limit=100`),
  /** Screenshots an HTML file of the session's checkout. The gateway draws it in headless Chromium. */
  preview: (id: string, path: string) => postForImage(`/threads/${id}/preview`, { path }),
  /** Starts a code review of the chat's changes, as a turn of the chat. */
  review: (id: string, target: { type: "uncommittedChanges" } | { type: "baseBranch"; branch: string } | { type: "commit"; sha: string }) =>
    api<Turn>("POST", `/threads/${id}/review`, { target }),
  /** Compacts the chat's history, so a long chat keeps room to work. */
  compact: (id: string) => api<Turn>("POST", `/threads/${id}/compact`),
  /** Starts a new chat from a finished reply of this one. */
  /** Asks codex for a suggestion of what to write next, made from a finished turn. It arrives on the chat. */
  suggestNext: (turnId: string) => api<void>("POST", `/turns/${turnId}/prediction`),
  /** Rewinds the chat to before a finished turn, through codex. The turn and the ones after it stay, marked. */
  revert: (turnId: string) => api<void>("POST", `/turns/${turnId}/revert`),
  fork: (id: string, turnId: string) => api<Thread>("POST", `/threads/${id}/fork`, { turn_id: turnId }),
  /** Adds a note to the turn running in the chat. */
  steer: (id: string, input: string) => api<Turn>("POST", `/threads/${id}/steer`, { input }),
  /** Asks the model to write a turn's reply as a document of the chat. The summary is a turn of its own. */
  summarize: (id: string, turnId: string) => api<Turn>("POST", `/threads/${id}/summaries`, { turn_id: turnId }),
  /** Files in a code chat's checkout whose paths match the query. */
  files: (id: string, query: string) => api<FileMatch[]>("GET", `/threads/${id}/files?q=${encodeURIComponent(query)}`),
  /** The entries of a folder in a code chat's checkout; "" is the root. */
  listFiles: (id: string, path: string) =>
    api<CheckoutEntry[]>("GET", `/threads/${id}/files/list?path=${encodeURIComponent(path)}`),
  /** The chat's goal, or null when it has none. */
  goal: (id: string) => api<Goal | null>("GET", `/threads/${id}/goal`),
  /** Sets the chat's goal, or changes part of it. A budget of null removes it. */
  setGoal: (id: string, body: { objective?: string; status?: string; token_budget?: number | null }) =>
    api<Goal>("PUT", `/threads/${id}/goal`, body),
  /** Clears the chat's goal. */
  clearGoal: (id: string) => api<void>("DELETE", `/threads/${id}/goal`),
  /** The background terminals codex runs for the chat. */
  backgroundTerminals: (id: string) =>
    api<{ terminals: BackgroundTerminal[]; next_cursor: string | null }>("GET", `/threads/${id}/background-terminals`),
  /** Stops one of the chat's background terminals. */
  stopTerminal: (id: string, processId: string) =>
    api<void>("POST", `/threads/${id}/background-terminals/${processId}/terminate`),
  /** Stops the background terminals codex has finished with. */
  cleanTerminals: (id: string) => api<void>("POST", `/threads/${id}/background-terminals/clean`),
  /** Writes a text file in a code chat's checkout, creating it if needed. */
  writeFile: (id: string, path: string, content: string) => api<void>("PUT", `/threads/${id}/files/content`, { path, content }),
  /** Creates a folder in a code chat's checkout. Its parent folder must exist. */
  createFolder: (id: string, path: string) => api<void>("POST", `/threads/${id}/files/folder`, { path }),
  /** Starts watching a code chat's checkout; its changes are sent to the chat as they happen. */
  watchFiles: (id: string) => api<{ watch_id: string }>("POST", `/threads/${id}/files/watch`),
  /** Stops a watch started for a code chat's checkout. */
  unwatchFiles: (id: string, watchId: string) => api<void>("DELETE", `/threads/${id}/files/watch/${watchId}`),
  /** Moves or renames a file or folder in a code chat's checkout. */
  moveFile: (id: string, from: string, to: string) => api<void>("POST", `/threads/${id}/files/move`, { from, to }),
  /** Deletes a file or folder in a code chat's checkout, with everything in it. */
  deleteFile: (id: string, path: string) => api<void>("DELETE", `/threads/${id}/files?path=${encodeURIComponent(path)}`),
  /** One file of a code chat's checkout, as text. */
  readFile: (id: string, path: string) => api<CheckoutFile>("GET", `/threads/${id}/files/read?path=${encodeURIComponent(path)}`),
  /** Runs one command in a code chat's checkout, under the sandbox, and waits for it to finish. */
  run: (id: string, command: string, processId: string, options: { interactive?: boolean; tty?: boolean } = {}) =>
    api<CommandResult>("POST", `/threads/${id}/run`, { command, process_id: processId, interactive: options.interactive ?? false, tty: options.tty ?? false }),
  /** Writes text to a running command's input, and/or closes its input. Only a command started for input takes it. */
  sendInput: (id: string, processId: string, body: { text?: string; close_stdin?: boolean }) =>
    api<void>("POST", `/threads/${id}/run/${processId}/input`, body),
  /** Sets the size of a running command's terminal. Only a command started in a terminal has one. */
  resizeTerminal: (id: string, processId: string, rows: number, cols: number) =>
    api<void>("POST", `/threads/${id}/run/${processId}/resize`, { rows, cols }),
  /** Stops a command run that is going. Its run then ends with the output it had. */
  stopRun: (id: string, processId: string) => api<void>("POST", `/threads/${id}/run/${processId}/stop`),
  /** Everything in the checkout that differs from the remote's copy of its branch, as codex computes it. */
  workspaceDiff: (id: string) => api<WorkspaceDiff>("GET", `/threads/${id}/workspace-diff`),
  /** The diff of everything each code turn changed, in turn order. */
  diffs: (id: string) => api<TurnDiff[]>("GET", `/threads/${id}/diffs`),
  /** The finished commands and file changes of a thread, grouped by Codex turn. */
  work: (id: string) => api<{ codex_turn_id: string; items: unknown[] }[]>("GET", `/threads/${id}/work`),
  send: (id: string, body: { input: string; model?: string; effort?: string; attachment_ids?: string[]; skill_ids?: string[] }) =>
    api<Turn>("POST", `/threads/${id}/turns`, body),
};

export const interruptTurn = (id: string) => api<void>("POST", `/turns/${id}/interrupt`);

/** Rates a reply. `null` clears the rating. */
export const rateTurn = (id: string, rating: "up" | "down" | null) => api<void>("PUT", `/turns/${id}/feedback`, { rating });

/** The content type to record for a file. Browsers leave it empty for some types (e.g. .md). */
export function contentTypeOf(file: { name: string; type: string }): string {
  if (file.type) return file.type;
  const name = file.name.toLowerCase();
  if (name.endsWith(".md") || name.endsWith(".markdown")) return "text/markdown";
  if (name.endsWith(".pdf")) return "application/pdf";
  if (name.endsWith(".docx")) return "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
  if (name.endsWith(".pptx")) return "application/vnd.openxmlformats-officedocument.presentationml.presentation";
  if (name.endsWith(".xlsx")) return "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
  return "application/octet-stream";
}

/** GETs a path under the API and returns its bytes, with the session token when there is one. */
async function fetchBytes(path: string): Promise<ArrayBuffer> {
  const headers: Record<string, string> = {};
  const token = getToken();
  if (token) headers.authorization = `Bearer ${token}`;
  const response = await fetch(apiUrl(path), { headers });
  if (!response.ok) {
    const data = await response.json().catch(() => null);
    throw new ApiError(response.status, data?.error?.code ?? "error", data?.error?.message ?? response.statusText);
  }
  return response.arrayBuffer();
}

/** Posts JSON and returns the PNG or other bytes the gateway sends back. */
async function postForImage(path: string, body: unknown): Promise<Blob> {
  const headers: Record<string, string> = { "content-type": "application/json" };
  const token = getToken();
  if (token) headers.authorization = `Bearer ${token}`;
  const response = await fetch(apiUrl(path), { method: "POST", headers, body: JSON.stringify(body) });
  if (!response.ok) {
    const data = await response.json().catch(() => null);
    throw new ApiError(response.status, data?.error?.code ?? "error", data?.error?.message ?? response.statusText);
  }
  return response.blob();
}

export const attachments = {
  create: (ws: string, body: { filename: string; content_type: string; size_bytes: number; project_id?: string }) =>
    api<Attachment>("POST", `/workspaces/${ws}/attachments`, body),
  /** Files kept with a project. */
  listForProject: (ws: string, projectId: string) =>
    api<Attachment[]>("GET", `/workspaces/${ws}/attachments?project_id=${projectId}`),
  remove: (id: string) => api<void>("DELETE", `/attachments/${id}`),
  /** Project files whose name or text matches the query. */
  searchProjectFiles: (ws: string, q: string) =>
    api<ProjectFileHit[]>("GET", `/workspaces/${ws}/project-files/search?q=${encodeURIComponent(q)}`),
  /** The stored bytes of an attachment, for previewing. */
  download: (id: string): Promise<ArrayBuffer> => fetchBytes(`/attachments/${id}/content`),
  /** An Office document (pptx, docx, xlsx) converted to PDF by the gateway, for previewing. */
  previewPdf: (id: string): Promise<ArrayBuffer> => fetchBytes(`/attachments/${id}/preview`),
  upload: async (id: string, file: File) => {
    const headers: Record<string, string> = { "content-type": contentTypeOf(file) };
    const token = getToken();
    if (token) headers.authorization = `Bearer ${token}`;
    const response = await fetch(apiUrl(`/attachments/${id}/content`), { method: "PUT", headers, body: file });
    if (!response.ok) {
      const data = await response.json().catch(() => null);
      throw new ApiError(response.status, data?.error?.code ?? "error", data?.error?.message ?? response.statusText);
    }
  },
};

export const marketplace = {
  list: () => api<CatalogPlugin[]>("GET", "/marketplace"),
  /** Adds a marketplace entry to the workspace as a plugin, ready to install. */
  add: (ws: string, key: string) => api<Plugin>("POST", `/workspaces/${ws}/plugins/from-catalog`, { key }),
};

export const plugins = {
  list: (ws: string) => api<Plugin[]>("GET", `/workspaces/${ws}/plugins`),
  create: (ws: string, body: { name: string; description?: string; manifest: PluginManifest }) =>
    api<Plugin>("POST", `/workspaces/${ws}/plugins`, body),
  install: (id: string) => api<Plugin>("POST", `/plugins/${id}/install`),
  uninstall: (id: string) => api<Plugin>("POST", `/plugins/${id}/uninstall`),
  remove: (id: string) => api<void>("DELETE", `/plugins/${id}`),
};

export const connectors = {
  list: (ws: string) => api<Connector[]>("GET", `/workspaces/${ws}/connectors`),
  create: (ws: string, body: { name: string; url: string; enabled?: boolean }) =>
    api<Connector>("POST", `/workspaces/${ws}/connectors`, body),
  update: (id: string, body: { name?: string; url?: string; enabled?: boolean }) =>
    api<Connector>("PATCH", `/connectors/${id}`, body),
  remove: (id: string) => api<void>("DELETE", `/connectors/${id}`),
  /** Starts OAuth sign-in; returns the provider's page to open. */
  signIn: (id: string) => api<{ authorization_url: string }>("POST", `/connectors/${id}/sign-in`),
};

/** The signed-in user's own token usage over the last `days` days. */
export const usage = {
  mine: (days: number) => {
    const to = new Date();
    const from = new Date(to.getTime() - days * 24 * 60 * 60 * 1000);
    const query = `from=${encodeURIComponent(from.toISOString())}&to=${encodeURIComponent(to.toISOString())}`;
    return api<UsageReport>("GET", `/me/usage?${query}`);
  },
};
