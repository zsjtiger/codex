# gateway

Rust + axum backend for the cloud Codex web app. It is the control plane between the
browser and per-session `codex app-server` processes (see `../codex-rs/app-server`).

[平台管理后台与首次授权](docs/admin.md)

## Status

- REST control plane under `/api/v1`: accounts and sessions, workspaces, members,
  environments, threads, turns, attachments, projects, skills, connectors, artifacts,
  scheduled tasks, search, usage and the audit log. Backed by Postgres.
- Turns run on codex app-server: local launching per environment, or a configured
  `endpoint`. Turns on a thread run one at a time, oldest first.
- Browser WebSocket at `/ws`: authenticated, streams a thread's app-server events, and
  routes approval requests to the browser.
- Lease recovery preserves active turns across Gateway restarts and fails expired claims without replay.
- Idle local app-servers are stopped after `GATEWAY_IDLE_SECS`.
- Attachment bytes are stored on local disk or in S3 (`GATEWAY_STORAGE`).
- Accounts sign in with a username and password. Email-only sign-in exists for
  development only.

Not implemented yet: rate limiting, and resuming an interrupted turn with `thread/resume`.

## Configuration

| Variable | Default | Meaning |
|---|---|---|
| `DATABASE_URL` | required | Postgres connection string |
| `GATEWAY_ADDR` | `127.0.0.1:8080` | Listen address |
| `GATEWAY_CODE_DIR` | `code-data` | Where code sessions keep clones (`repos/`) and checkouts (`worktrees/`) |
| `GATEWAY_GIT_BASE` | `https://github.com` | Base for clone and push URLs |
| `GATEWAY_SECRET_KEY` | unset | 64 hex characters. Encrypts GitHub tokens; required to link a repository with a token |

| `GATEWAY_SCREENSHOT_CMD` | unset | Enables page previews in code sessions. The command is run as `<command> <url> <output.png>`, for example `node tools/screenshot.cjs`. Needs Node, Playwright and Chromium on the gateway host |

SSH repositories need the OpenSSH client on the gateway host: `ssh`, `ssh-keygen` and `ssh-keyscan`. Host keys are always checked; a repository's key is pinned when it is added.
| `GATEWAY_DEV_LOGIN` | unset | `1` or `true` also allows sign-in with only an email, through `POST /api/v1/auth/sessions`. Dev only |
| `GATEWAY_CODEX_BIN` | unset | Path to the `codex` binary. Environments with no `endpoint` get a local app-server |
| `GATEWAY_CODEX_HOME` | unset | Root for per-environment `CODEX_HOME`s. Required with `GATEWAY_CODEX_BIN` |
| `GATEWAY_IDLE_SECS` | `1800` | Stop a local app-server after this long without a lease |
| `GATEWAY_STORAGE` | `local` | Attachment bytes: `local` (disk) or `s3` |
| `GATEWAY_STORAGE_DIR` | `storage` | Directory for attachment bytes when `GATEWAY_STORAGE=local` |
| `GATEWAY_S3_BUCKET` | unset | Bucket for attachment bytes. Required when `GATEWAY_STORAGE=s3` |
| `GATEWAY_S3_PREFIX` | unset | Key prefix inside the bucket |
| `GATEWAY_S3_ENDPOINT` | unset | Custom endpoint for S3-compatible services such as MinIO |
| `GATEWAY_S3_REGION` | from AWS config | Region for the bucket |
| `GATEWAY_S3_FORCE_PATH_STYLE` | `false` | Set `true` for MinIO and other services that need path-style URLs |

Migrations in `migrations/` run automatically at startup. Each environment's
app-server log is written to `<GATEWAY_CODEX_HOME>/<environment id>/app-server.log`.

## Run and test

```sh
export DATABASE_URL=postgres://postgres@127.0.0.1:5432/codex_gateway
export GATEWAY_DEV_LOGIN=1       # optional: allows email-only sign-in for development
cargo run                        # applies migrations, then listens on 127.0.0.1:8080
cargo test                       # integration tests; sqlx creates a fresh database per test
cargo clippy --all-targets

# Also start a real app-server through the gateway (needs a built codex binary):
GATEWAY_TEST_CODEX_BIN=../codex-rs/target/debug/codex cargo test --test realtime -- --ignored
```

The test database role needs `CREATEDB`.

## Data model

Migrations `0001` to `0012` in `migrations/`, applied in order:

| Table               | Purpose                                                                 |
|---------------------|-------------------------------------------------------------------------|
| `users`             | Accounts: email (unique), display name, optional `username` and `password_hash` |
| `sessions`          | Bearer sessions. Stores `sha256(token)` only, with expiry and revocation |
| `workspaces`        | Tenants, addressed by a unique slug                                     |
| `workspace_members` | `owner` / `admin` / `member`. Exactly one owner per workspace           |
| `environments`      | Runtimes that execute threads. `endpoint` is the app-server `ws://` URL |
| `threads`           | Conversations. `codex_thread_id` links to the app-server thread; optional project |
| `turns`             | Ordered inputs per thread (`seq`), with status, error, codex turn id, model, effort, reply, feedback, skill and attachment ids |
| `thread_tool_uses`  | Completed tool, search, command and file actions, shown in the "Used" panel |
| `attachments`       | File metadata. Bytes live in local storage or S3 under `storage_key`    |
| `projects`          | Shared instructions applied to new threads                              |
| `skills`            | Skills and plugins (`kind`): instructions, enabled flag                 |
| `connectors`        | MCP servers, with the last startup status reported by codex             |
| `artifacts`         | Documents, slides, designs and dashboards, stored as text               |
| `scheduled_tasks`   | Recurring runs of a prompt in an environment                            |
| `usage_records`     | Token usage written by the runtime when a turn finishes                 |
| `audit_logs`        | Append-only record of changes, written in the same transaction          |

## Authorization

- Every workspace request needs a bearer token. Non-members get `404`, so workspace
  existence is not revealed.
- Workspace roles: `member` < `admin` < `owner`.
  - Members: read workspace data, create threads and turns, upload attachments, and
    modify their own threads and attachments.
  - Admins: manage members (except owners and other admins), environments, usage and
    audit logs, and modify any thread or attachment.
  - Owner: change roles, delete the workspace.
- The owner role cannot be assigned or removed through the API.

## API

All responses are JSON. Errors use `{"error": {"code", "message"}}`.

| Method | Path | Notes |
|---|---|---|
| POST | `/api/v1/auth/users` | Create an account `{username, email, password, display_name?}` and sign in. Username 3-32 characters (letters, digits, `_ . -`), password 8-200 characters |
| POST | `/api/v1/auth/sessions` | Sign in with `{username, password}`, returns `{token, expires_at, user}`. Wrong password and unknown username get the same `401`. With `GATEWAY_DEV_LOGIN`, `{email, display_name?}` is also accepted |
| DELETE | `/api/v1/auth/sessions` | Revoke the current session |
| GET | `/api/v1/me` | Current user |
| GET, POST | `/api/v1/workspaces` | List mine / create (caller becomes owner) |
| GET, PATCH, DELETE | `/api/v1/workspaces/{id}` | PATCH: admin. DELETE: owner |
| GET, POST | `/api/v1/workspaces/{id}/members` | POST `{email, role?}`: admin. Email must already have an account |
| PATCH, DELETE | `/api/v1/workspaces/{id}/members/{user_id}` | PATCH role: owner. DELETE: admin, or self to leave |
| GET, POST | `/api/v1/workspaces/{id}/environments` | POST: admin |
| GET, PATCH, DELETE | `/api/v1/environments/{id}` | PATCH: admin (status, endpoint, name) |
| GET, POST | `/api/v1/workspaces/{id}/threads` | List: `?archived=&limit=&offset=`. Create: `{title?, environment_id?}` |
| GET, PATCH, DELETE | `/api/v1/threads/{id}` | Modify: creator or admin. PATCH `{title?, archived?}` |
| GET, POST | `/api/v1/threads/{id}/turns` | Create returns `201` with status `queued`. Rejected on archived threads |
| GET, POST | `/api/v1/workspaces/{id}/attachments` | Metadata only. `?thread_id=` filters the list |
| DELETE | `/api/v1/attachments/{id}` | Uploader or admin |
| GET | `/api/v1/workspaces/{id}/usage` | Admin. `?from=&to=` (RFC 3339), defaults to the last 30 days |
| GET | `/api/v1/me/usage` | The signed-in user's own usage over a window, same shape as the workspace report |
| GET | `/api/v1/workspaces/{id}/audit-logs` | Admin. `?limit=&offset=`. Not implemented yet: the audit log is written but has no read endpoint |
| GET, POST | `/api/v1/workspaces/{id}/projects` | POST `{name, instructions?}`. Instructions go into every new thread in the project |
| GET, PATCH, DELETE | `/api/v1/projects/{id}` | Edit or delete: creator or admin |
| GET, POST | `/api/v1/workspaces/{id}/skills` | Members read. Create: admin. Enabled skills go into new threads |
| GET, PATCH, DELETE | `/api/v1/skills/{id}` | PATCH `{enabled?, name?, description?, instructions?}`: admin |
| GET, POST | `/api/v1/workspaces/{id}/artifacts` | List filters: `?project_id=&kind=`. Kinds: document, slides, design, dashboard |
| GET, PATCH, DELETE | `/api/v1/artifacts/{id}` | Edit or delete: creator or admin. `project_id: null` removes the project |
| GET | `/api/v1/workspaces/{id}/search?q=` | Case-insensitive search of chats, message text, artifacts and projects |
| GET, POST | `/api/v1/workspaces/{id}/scheduled-tasks` | POST `{name, prompt, frequency, time_of_day, weekday?, project_id?}`. Times are UTC |
| GET, PATCH, DELETE | `/api/v1/scheduled-tasks/{id}` | Changing the schedule or re-enabling recomputes the next run |
| POST | `/api/v1/scheduled-tasks/{id}/run` | Start a run now; the schedule is unchanged |
| POST | `/api/v1/turns/{id}/interrupt` | Interrupt a running turn (202). The turn ends as `interrupted` |
| PUT | `/api/v1/turns/{id}/feedback` | Rate a reply: `{rating: "up" \| "down" \| null}`. Members only |
| GET | `/api/v1/threads/{id}/tool-uses` | Tool, search, command and file actions completed in the thread |
| PUT, GET | `/api/v1/attachments/{id}/content` | Upload bytes once (uploader only), then download. Size and SHA-256 are checked |
| GET, POST | `/api/v1/workspaces/{id}/connectors` | Connectors are MCP servers. Members read. Create: admin. URL must be http or https |
| GET, PATCH, DELETE | `/api/v1/connectors/{id}` | PATCH `{name?, url?, enabled?}`: admin. `status` is the last startup status codex reported (`starting`, `ready`, `failed`, `cancelled`), or null until a chat starts with it |
| GET, POST | `/api/v1/workspaces/{id}/skills?kind=skill|plugin` | Plugins are skills with `kind: "plugin"` |

Turn creation also accepts `model`, `effort`, `attachment_ids` and `skill_ids`. Text
attachments are added to the turn input as fenced blocks. Binary attachments (for example
PDF and Word) are listed on the message, but their contents are not sent to the model.
Thread creation and PATCH accept `project_id`. Enabled connectors are passed to each new codex thread as
`mcp_servers`; a connector's status is updated from codex's startup reports.

Turns start as `queued`, and the runtime moves them through `running` to `completed`,
`failed` or `interrupted`.

## Turn dispatch

Creating a turn returns `201` with status `queued`. A drain task then runs the
thread's queued turns, oldest first, while holding a lock for that thread:

1. Lease the environment's connection: its `endpoint` if set, otherwise a local
   app-server started with `CODEX_HOME=<root>/<environment id>`.
2. On the thread's first turn, send `thread/start` and store the id in
   `threads.codex_thread_id`. Later turns reuse it.
3. Send `turn/start`, store the id in `turns.codex_turn_id`, and mark the turn `running`.
4. Wait for `turn/completed`. Per-call token usage from `thread/tokenUsage/updated` is
   summed into one `usage_records` row.
5. Mark the turn `completed`, `failed` or `interrupted`. Errors from app-server or the
   database are stored on the turn.

Limits: a turn times out after 30 minutes. A lagging event stream fails the turn.

## Browser WebSocket

Request a single-use ticket with an authenticated `POST /api/v1/ws-tickets`.
Connect to `/ws?ticket=<ticket>` within 60 seconds. Any Gateway sharing the
primary database can redeem the ticket once. Redact query strings in access logs.
Request a fresh ticket when reconnecting.

Client messages:

- `{"type":"subscribe","threadId"}` starts the event stream for a thread you can read.
- `{"type":"unsubscribe","threadId"}`
- `{"type":"approvalResponse","requestId","result"}` answers an `approvalRequest`.
  `result` is the app-server response for that request kind, for example
  `{"decision":"accept"}` for command approvals.

Server messages:

- `{"type":"event","threadId","method","params"}`: app-server notifications, with the
  codex thread id replaced by the gateway thread id.
- `{"type":"approvalRequest","requestId","threadId","method","params"}`
- `{"type":"subscribed"}`, `{"type":"unsubscribed"}`, `{"type":"approvalAccepted"}`,
  `{"type":"error","message"}`

Approvals: while no browser is subscribed to the thread, or after 5 minutes without an
answer, the gateway declines the request so the turn can continue. Requests the
gateway does not know how to answer get a JSON-RPC "method not found" error.

## Layout

```
migrations/          schema applied in order at startup
src/
├── main.rs          Tokio entry point
├── lib.rs           module exports and compatibility paths
├── app/             bootstrap, router assembly, config, shared state
├── api/             REST handlers and browser WebSocket
│   ├── admin/       accounts, plans, model administration, operations
│   ├── chat/        thread CRUD, turns, review and other actions
│   ├── code/        repositories, checkouts, GitHub integration
│   ├── environments/ runtime settings and environment management
│   └── websocket/   subscriptions, tickets, approval responses
├── services/        chat submission, account policy, billing, models, OAuth, audit, code
├── repositories/    PostgreSQL queries for threads, turns, models, usage, users, workers
├── middleware/      authentication, workspace authorization, rate limits, CORS
├── infrastructure/  storage, GitHub client, provider relay, password hashes
├── shared/          errors, extractors, validation, serialization
└── runtime/
    ├── mod.rs       connection leases, launch, idle reaping and thread locks
    ├── executor/    queue, context, commands, completion and side effects
    ├── events/      browser event routing, approvals and persistence
    ├── relay/       cross-Gateway frames and acknowledged control requests
    ├── workers/     worker sessions and private sandbox connections
    ├── sandbox.rs   direct and pooled executor selection
    ├── scheduler.rs scheduled tasks
    └── rpc.rs       JSON-RPC over WebSocket to app-server
tests/turn_repository.rs transaction visibility, sequence allocation and local claims
tests/api.rs        REST API tests
tests/auth_password.rs  username and password sign-in and registration
tests/features.rs   projects, skills, artifacts, search, attachments
tests/connectors.rs connectors and status reporting
tests/scheduled.rs  scheduled tasks
tests/tool_uses.rs  tool-use recording and listing
tests/turn_skills.rs and turn_attachments.rs  turn options
tests/feedback.rs   reply ratings
tests/usage.rs      per-user and workspace usage reports
tests/storage.rs    S3 storage against a mock endpoint
tests/runtime.rs    turn dispatch against a mock app-server
tests/realtime.rs   WebSocket, approvals, ordering, recovery, local launch
tests/relay.rs      two-Gateway ticket, frame, approval and interrupt tests
tests/common/       mock app-server and helpers
```

### Following a chat turn

1. The handler in `api/chat/turns.rs` extracts the request. `services/chat.rs` validates
   workspace access, attachments, model permissions and skills.
2. The service opens a rate-limited transaction. `repositories/turns.rs` locks the
   thread, assigns its next sequence number and inserts the turn. The service commits
   before notifying the executor.
3. `runtime/executor/queue.rs` drains local and direct remote queues. Pool workers
   claim work through `repositories/workers.rs`. Both paths enter the same executor.
4. `runtime/events/` delivers live events and records replies. The executor collects
   token counts and records usage through `services/billing.rs` before releasing the slot.

Keep HTTP extraction in `api/`. Put shared policies in `services/` and reusable SQL
in `repositories/`. Some resource-specific handlers still own their queries.
Runtime code can use services directly without importing HTTP handlers.
The library keeps the original `routes`, `runtime::dispatch`, `runtime::hub` and
`runtime::schedule` paths available for existing callers.

### Shared execution leases

Migration 0042 adds PostgreSQL turn ownership and named Worker sessions. Drain legacy
Gateways before the upgrade. Earlier binaries can invalidate all running work on startup.
A live turn renews its 90-second lease every 15 seconds. Every Gateway checks for expired
claims on boot and every 30 seconds. Completion, thread state and token usage commit
together. An expired operation may have produced external effects, so inspect it before
submitting a replacement.

Worker slots are visible across Gateways. A slot expires after 60 seconds without
renewal. Migration 0043 adds cross-Gateway WebSocket tickets, stream forwarding,
approval responses and interrupts. The binary starts the relay before scheduling work.
If embedding the router, call `runtime::relay::start(&state).await` once and keep
its guard alive for the lifetime of the server.

Use PostgreSQL session connections for LISTEN. Each Gateway reserves one connection.
Notifications contain no message body. Short-lived unlogged tables carry frames
and commands, so restrict database access to trusted operators. Live events can be
lost during overload or a database restart. Reload the stored conversation after
reconnecting. Approval and interrupt requests wait up to ten seconds for the
owner's acknowledgement. Check the current state before retrying a timed-out request.

Local checkout files, app-server processes and terminal sessions still belong to
their original hosts. See [execution pools](docs/execution-pools.md) for storage
and upgrade requirements.

## Cross-origin access (desktop app)

Front ends served from another origin, such as the Tauri desktop app, call the gateway
across origins. List their origins in `GATEWAY_ALLOWED_ORIGINS` as a comma-separated list,
for example `GATEWAY_ALLOWED_ORIGINS=tauri://localhost,http://tauri.localhost`. Allowed
origins get CORS headers, and WebSocket upgrades from other origins are refused. The web
app served by the gateway needs no entry.
