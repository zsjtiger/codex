# web

React + TypeScript frontend for the cloud Codex app. Talks to the Rust gateway
in `../gateway` over HTTP and WebSocket.

## Status

The app covers the workspace features of the gateway: sign-in with a username and
password, conversations with live replies (Markdown, math, charts, code highlighting),
the "Used" panel, file attachments (Markdown, Word, PDF) with a side preview, the
composer's `/` skill menu, Projects, Artifacts, Scheduled tasks, Customize (skills,
connectors, plugins), search, and a personal usage dialog. Real model runs need a
codex runtime configured on the gateway; see `../gateway/README.md`.

## Run

```sh
cd gateway && cargo run          # terminal 1: gateway on 127.0.0.1:8080
cd web && npm install            # terminal 2
npm run dev                      # http://localhost:5173, proxies /api, /healthz, /ws
```

Set `GATEWAY_URL` to point the dev proxy elsewhere.

## Frontend layout

```text
src/
├── main.tsx          React root, locale and desktop session startup
├── app/              App shell, page navigation, layouts and state coordination
├── features/         Auth, chat, Code, projects, artifacts, scheduled tasks,
│                     plugins, skills, memory, settings, search and usage
├── admin/            Dashboard, users, plans, models, execution and audit
├── services/         HTTP resources, WebSocket, session storage and desktop bridge
├── shared/           Shared UI, icons, Markdown, file previews and API types
├── locales/          English and Chinese interface text
└── styles/           Theme tokens and ordered stylesheets
```

Start with `app/App.tsx` for page composition. `app/routes.ts` defines the public
page selection and `app/router.ts` handles browser history. The page is stored
in `?view=projects` (also `artifacts`, `customize`, `scheduled`, `code` or `chat`).
The optional `mode=code` keeps the Code sidebar in other views. Active threads
and open dialogs remain in memory. Serve `/admin` through the same HTML entry.
The gateway enforces platform permissions.

`features/auth/useSession.ts` restores the session and selects a workspace.
`app/state/useChatStream.ts` owns thread subscriptions, saved turns, live
updates and approvals. `app/state/useCodex.ts` combines both hooks and exposes
chat actions. Keep transport logic under `services/` and feature-specific UI
and state together under `features/`.

Page components, chat history, Code tools and file viewers load on demand.
Preserve the import order in `styles/styles.css` when editing shared overrides.
Admin styles are scoped to the console and load with its page bundle.

Run `npm test` on Node 22.13+ for routing, stream and quota tests. Run
`npm run build` for type checking and a production build. The existing
`scripts/screenshots.mjs` and `scripts/invite-flow.mjs` exercise a live gateway
with Playwright.

## Desktop app (Tauri)

`src-tauri/` wraps this web build in a native window. The app asks for the gateway
address on first launch and keeps it in its local storage. To use a gateway from a build
instead, set `VITE_GATEWAY_URL`. The gateway must list the desktop origin in
`GATEWAY_ALLOWED_ORIGINS`, for example `tauri://localhost,http://tauri.localhost`.

```sh
npm run tauri -- dev            # desktop window on the Vite dev server
npm run tauri -- build --debug  # debug build without installers
```

Linux builds need the WebKitGTK packages (`libwebkit2gtk-4.1-dev`, `libgtk-3-dev`,
`librsvg2-dev`, `libayatana-appindicator3-dev`).
