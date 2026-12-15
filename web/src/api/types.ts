// Shapes returned by the gateway's /api/v1 routes.

export interface User {
  platform_admin?: boolean;
  id: string;
  email: string;
  display_name: string;
}

export interface Workspace {
  id: string;
  slug: string;
  name: string;
  role: string;
}

export interface Environment {
  id: string;
  workspace_id: string;
  name: string;
  status: string;
  endpoint: string | null;
}

export interface Thread {
  id: string;
  workspace_id: string;
  /** Set for a code session: the repository it works in, and its own branch. */
  repo_id: string | null;
  work_branch: string | null;
  environment_id: string | null;
  project_id: string | null;
  title: string;
  state: "idle" | "running" | "failed";
  codex_thread_id: string | null;
  archived_at: string | null;
  created_at: string;
  last_activity_at: string;
}

export type TurnStatus = "queued" | "running" | "completed" | "failed" | "interrupted";

/** A tool, search, or file action Codex completed in a thread. */
export interface ToolUseRecord {
  id: string;
  item_id: string;
  kind: string;
  label: string;
  created_at: string;
}

/** The unified diff of everything a code turn changed, as Codex last reported it. */
/** A chat's goal, as codex keeps it. */
export interface Goal {
  objective: string;
  /** active, paused, blocked, usageLimited, budgetLimited, or complete. */
  status: string;
  token_budget: number | null;
  tokens_used: number;
  time_used_seconds: number;
}

/** A background terminal codex runs for a chat. */
export interface BackgroundTerminal {
  process_id: string;
  command: string;
  cwd: string;
  os_pid: number | null;
  cpu_percent: number | null;
  rss_kb: number | null;
}

export interface TurnDiff {
  /** The chat's turn, when the gateway still knows it. */
  turn_id: string | null;
  seq: number | null;
  input: string | null;
  codex_turn_id: string;
  diff: string;
}

/** A file in a code chat's checkout that matches an "@" mention. */
export interface FileMatch {
  path: string;
  file_name: string;
}

/** One entry of a folder in a code chat's checkout. */
export interface CheckoutEntry {
  name: string;
  is_directory: boolean;
}

/** One file of a code chat's checkout, as text. */
export interface CheckoutFile {
  path: string;
  /** The text, cut when the file is long. None for a binary file. */
  content: string | null;
  binary: boolean;
  truncated: boolean;
  bytes: number;
}

/** What a command printed when it finished in a code chat's checkout. */
export interface CommandResult {
  exit_code: number;
  stdout: string;
  stderr: string;
}

/** One rate-limit window of a codex account. */
export interface RateWindow {
  used_percent: number;
  window_minutes: number | null;
  resets_at: number | null;
}

/** The codex account's limits in an environment. */
export interface RateLimits {
  limit_name: string | null;
  plan_type: string | null;
  primary: RateWindow | null;
  secondary: RateWindow | null;
  credits: { has_credits: boolean; unlimited: boolean; balance: string | null } | null;
  reached_type: string | null;
}

/** An MCP server codex has loaded in an environment, with its connection state and tools. */
export interface McpServer {
  name: string;
  runtime_status: string | null;
  auth_status: string | null;
  tool_names: string[];
  tools_error: string | null;
}

/** Codex's own memory in an environment: past threads it has learned from, and whether it is ready. */
/** One edit to codex's config. Values are JSON; a secret-looking key is refused by the gateway. */
export interface ConfigValueWrite {
  key_path: string;
  value: unknown;
  merge_strategy: "replace" | "upsert";
  expected_version?: string | null;
}

/** An experimental feature codex has, and whether it is on in this environment. */
export interface ExperimentalFeature {
  name: string;
  stage: string;
  displayName: string | null;
  description: string | null;
  enabled: boolean;
  defaultEnabled: boolean;
}

export interface ExperimentalFeatures {
  data: ExperimentalFeature[];
  nextCursor: string | null;
}

export interface CodexMemory {
  consolidated_threads: number;
  ready: boolean;
}

/** A skill codex found in an environment. */
export interface CodexSkill {
  name: string;
  description: string;
  /** user, repo, system, or admin. */
  scope: string;
  enabled: boolean;
  path: string;
}

/** What codex found in an environment's skill folders, and what it could not read. */
export interface CodexSkills {
  skills: CodexSkill[];
  errors: { path: string; message: string }[];
}

/** A plugin codex has installed in an environment. */
export interface CodexPlugin {
  id: string;
  name: string;
  marketplace: string;
  version: string | null;
  enabled: boolean;
}

/** The plugins codex has installed in an environment, and any marketplace it could not load. */
export interface CodexPlugins {
  plugins: CodexPlugin[];
  errors: { marketplace_path: string; message: string }[];
}

/** The changes in a code chat's checkout against the remote's copy of its branch. */
export interface WorkspaceDiff {
  sha: string;
  diff: string;
}

export interface Turn {
  id: string;
  /** The assistant's reply, kept on the turn once its messages complete. */
  reply?: string | null;
  /** The user's rating of the reply. */
  feedback?: "up" | "down" | null;
  /** Files sent with the message. */
  attachments?: AttachmentRef[];
  thread_id: string;
  seq: number;
  status: TurnStatus;
  /** When codex was rewound to before this turn. Null for a turn that is still in the chat's history. */
  reverted_at?: string | null;
  input: string;
  error: string | null;
  codex_turn_id: string | null;
  model: string | null;
  effort: string | null;
  created_at: string;
  completed_at: string | null;
}

export interface LoginResponse {
  token: string;
  expires_at: string;
  user: User;
}

export interface Project {
  id: string;
  workspace_id: string;
  name: string;
  instructions: string;
  created_by: string | null;
  created_at: string;
  updated_at: string;
}

export interface Connector {
  id: string;
  workspace_id: string;
  name: string;
  /** Server key used in codex's configuration, derived from the name. */
  key: string;
  url: string;
  enabled: boolean;
  /** Last startup status codex reported, or null if not checked yet. */
  status: "starting" | "ready" | "failed" | "cancelled" | null;
  status_error: string | null;
  /** Sign-in for connectors that use OAuth. Null until a sign-in has been started. */
  oauth_state: "pending" | "signed_in" | "failed" | null;
  oauth_error: string | null;
  created_at: string;
  updated_at: string;
}

export interface Skill {
  id: string;
  workspace_id: string;
  kind: "skill" | "plugin";
  name: string;
  description: string;
  instructions: string;
  enabled: boolean;
  created_at: string;
  updated_at: string;
}

export type ArtifactKind = "document" | "slides" | "design" | "dashboard";

export interface Artifact {
  id: string;
  workspace_id: string;
  project_id: string | null;
  thread_id: string | null;
  title: string;
  kind: ArtifactKind;
  content: string;
  created_by: string | null;
  created_at: string;
  updated_at: string;
}

/** The skills and connectors a plugin installs. */
export interface PluginManifest {
  skills: { name: string; description: string; instructions: string }[];
  connectors: { name: string; url: string }[];
}

/** A bundle of skills and connectors that installs into a workspace in one step. */
export interface Plugin {
  id: string;
  workspace_id: string;
  name: string;
  description: string;
  manifest: PluginManifest;
  /** Whether its skills and connectors are in the workspace now. */
  installed: boolean;
  created_at: string;
  /** The marketplace entry it was added from, if any. */
  catalog_key: string | null;
}

/** A plugin in the built-in marketplace. */
export interface CatalogPlugin {
  key: string;
  name: string;
  description: string;
  publisher: string;
  manifest: PluginManifest;
  /** Installed plugins that came from this entry, across all workspaces. */
  installs: number;
}

/** An earlier version of a document, kept when its title or content was replaced. */
export interface ArtifactVersion {
  id: number;
  title: string;
  content: string;
  replaced_by: string | null;
  replaced_at: string;
}

export type Frequency = "hourly" | "daily" | "weekdays" | "weekly";

/** One run of a scheduled task: the chat it started, when it started. */
export interface ScheduledRun {
  id: string;
  thread_id: string | null;
  started_at: string;
  title: string | null;
  /** A command or file change was declined because no one was there to approve it. */
  needs_approval: boolean;
}

export interface ScheduledTask {
  id: string;
  workspace_id: string;
  name: string;
  prompt: string;
  frequency: Frequency;
  time_of_day: string;
  weekday: number | null;
  environment_id: string | null;
  project_id: string | null;
  enabled: boolean;
  next_run_at: string;
  last_run_at: string | null;
  last_thread_id: string | null;
  created_by: string | null;
  created_at: string;
  updated_at: string;
}

/** An attachment as the conversation shows it. */
export interface AttachmentRef {
  id: string;
  filename: string;
  content_type: string;
  size_bytes: number;
}

export interface Attachment {
  id: string;
  workspace_id: string;
  thread_id: string | null;
  filename: string;
  content_type: string;
  size_bytes: number;
  uploaded: boolean;
  /** Bytes of text read from a project file; null when none was read. */
  read_bytes?: number | null;
}

/** A member of a workspace, as the gateway lists them. */
export interface Member {
  user_id: string;
  email: string;
  display_name: string;
  role: "owner" | "admin" | "member";
  joined_at: string;
}

/** One entry of the workspace audit log. */
export interface AuditEntry {
  id: number;
  actor_id: string | null;
  action: string;
  target_type: string;
  target_id: string;
  metadata: unknown;
  created_at: string;
}

/** A note in the user's saved memory. */
export interface MemoryNote {
  id: string;
  content: string;
  created_at: string;
  updated_at: string;
}

export interface MemoryImportResult {
  added: number;
  duplicates: number;
  skipped: number;
}

export interface MemoryView {
  enabled: boolean;
  /** Whether earlier chats are searched for context in new turns. */
  search_chats: boolean;
  notes: MemoryNote[];
}

/** A note kept for one project. */
export interface ProjectNote {
  id: string;
  content: string;
  created_at: string;
}

/** Progress of a memory extraction from one chat. */
export interface FromChatResult {
  status: "queued" | "running" | "completed" | "failed";
  candidates: string[];
  error: string | null;
}

/** A project file that matched a search: its name, the project, and the text around the match. */
export interface ProjectFileHit {
  id: string;
  filename: string;
  project_id: string;
  project_name: string;
  snippet: string | null;
}

export interface SearchResults {
  threads: { id: string; title: string; last_activity_at: string }[];
  turns: { id: string; thread_id: string; thread_title: string; input: string }[];
  artifacts: { id: string; title: string; kind: ArtifactKind }[];
  projects: { id: string; name: string }[];
}

/** Token totals for a time window. The server returns counts in the same shape for totals and days. */
export interface UsageTotals {
  input_tokens: number;
  output_tokens: number;
}

export interface UsageDay extends UsageTotals {
  day: string;
}

export interface UsageReport {
  from: string;
  to: string;
  totals: UsageTotals;
  daily: UsageDay[];
}

/** A GitHub repository linked to the workspace for code sessions. The token is never sent to the browser. */
export interface CodeRepo {
  id: string;
  full_name: string;
  default_branch: string;
  has_token: boolean;
  /** True for a repository added by its git address. */
  by_url: boolean;
  /** True for a repository reached over SSH. */
  ssh: boolean;
  /** False until an SSH repository's deploy key has been checked. */
  ready: boolean;
  /** The public key to add as a deploy key, while the repository is not ready. */
  public_key: string | null;
  /** The pinned host key fingerprint to confirm, while the repository is not ready. */
  host_fingerprint: string | null;
  created_at: string;
  last_synced_at: string | null;
}

/** A repository the connected GitHub account can reach. */
export interface GitHubRepo {
  full_name: string;
  default_branch: string;
  private: boolean;
}

export interface CommitResult {
  sha: string;
  branch: string;
}
