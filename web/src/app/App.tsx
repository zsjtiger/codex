import { lazy, Suspense, useCallback, useEffect, useRef, useState } from "react";
import { invites as invitesApi, plugins as pluginApi, projects as projectApi } from "../services/http/resources";
import type { Artifact, Project, ScheduledTask } from "../shared/types/types";
import { PreviewProvider } from "../shared/preview/Preview";
import { isDesktop, notify, onMenuAction } from "../services/desktop/desktop";
import { SignIn } from "../features/auth/SignIn";
import { GatewaySetup, isDesktopApp } from "../features/auth/GatewaySetup";
import { gatewayBase } from "../services/http/config";
import { type NavLabel, Sidebar } from "./layouts/Sidebar";
import { SidebarIcon } from "../shared/icons/icons";
import { useCodex } from "./state/useCodex";
import { type PluginDraft, draftPrompt } from "../features/plugins/pluginDraft";
import { tx } from "../locales/i18n";
import { useRouter } from "./router";
import type { View } from "./routes";

const AdminConsole = lazy(() => import("../admin/AdminConsole").then((m) => ({ default: m.AdminConsole })));
const ArtifactsPage = lazy(() => import("../features/artifacts/ArtifactsPage").then((m) => ({ default: m.ArtifactsPage })));
const PluginsPage = lazy(() => import("../features/plugins/PluginsPage").then((m) => ({ default: m.PluginsPage })));
const CodePage = lazy(() => import("../features/code/CodePage").then((m) => ({ default: m.CodePage })));
const Home = lazy(() => import("../features/chat/Home").then((m) => ({ default: m.Home })));
const ProjectsPage = lazy(() => import("../features/projects/ProjectsPage").then((m) => ({ default: m.ProjectsPage })));
const SettingsDialog = lazy(() => import("../features/settings/SettingsDialog").then((m) => ({ default: m.SettingsDialog })));
const ScheduledPage = lazy(() => import("../features/scheduled/ScheduledPage").then((m) => ({ default: m.ScheduledPage })));
const SearchDialog = lazy(() => import("../features/search/SearchDialog").then((m) => ({ default: m.SearchDialog })));

const NAV_KEY = "codex.sidebar.hidden";

function loadHidden(): NavLabel[] {
  try {
    return JSON.parse(localStorage.getItem(NAV_KEY) ?? "[]") as NavLabel[];
  } catch {
    return [];
  }
}

export function App() {
  // Open on wide screens; start closed on narrow ones, where it overlays the page.
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [sidebarOpen, setSidebarOpen] = useState(() => window.matchMedia("(min-width: 761px)").matches);
  const { view, mode, setView, admin } = useRouter();
  // Text the chat composer starts with (the Baize request), used once.
  const [prefill, setPrefill] = useState<string | null>(null);
  // The project the Projects page opens on, set when a search result points into a project.
  const [projectFocus, setProjectFocus] = useState<string | null>(null);
  // Where the Scheduled page opens: a new task for a project, or an existing task.
  const [scheduledFocus, setScheduledFocus] = useState<{ projectId: string | null; taskId: string | null } | null>(null);
  const openProject = (projectId: string) => {
    setProjectFocus(projectId);
    setView("projects");
  };
  const [searchOpen, setSearchOpen] = useState(false);
  const [hidden, setHidden] = useState<NavLabel[]>(loadHidden);
  const [projects, setProjects] = useState<Project[]>([]);
  const [notice, setNotice] = useState<string | null>(null);
  const codex = useCodex();

  const workspaceId = codex.workspace?.id ?? null;
  const isAdmin = codex.workspace ? codex.workspace.role === "admin" || codex.workspace.role === "owner" : false;
  const userId = codex.user?.id ?? "";

  const reloadProjects = useCallback(async () => {
    if (!workspaceId) return;
    setProjects(await projectApi.list(workspaceId));
  }, [workspaceId]);

  useEffect(() => {
    void reloadProjects().catch((err) => setNotice(err instanceof Error ? err.message : tx("Could not load projects.")));
  }, [reloadProjects]);

  // A sign-in link with an invite: once signed in, join that workspace, then reload into it.
  useEffect(() => {
    const token = new URLSearchParams(window.location.search).get("invite");
    if (!token || !codex.user) return;
    invitesApi
      .accept(token)
      .then(() => {
        window.history.replaceState(null, "", window.location.pathname);
        window.location.reload();
      })
      .catch((err: unknown) => {
        window.history.replaceState(null, "", window.location.pathname);
        onError(err instanceof Error ? err.message : tx("This invite is not valid."));
      });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [codex.user]);

  // Menu items of the desktop app.
  useEffect(() => {
    if (!isDesktop()) return;
    let stop: (() => void) | undefined;
    void onMenuAction((id) => {
      if (id === "new-chat") {
        setView("chat");
        codex.newChat();
      }
      else if (id === "search") setSearchOpen(true);
      else if (id === "settings") setSettingsOpen(true);
      else if (id === "toggle-sidebar") setSidebarOpen((open) => !open);
    }).then((unlisten) => {
      stop = unlisten;
    });
    return () => stop?.();
  }, []);

  // Desktop: a notification when something needs the user and the window is in the background.
  const approvalCount = codex.approvals.length;
  const seenApprovals = useRef(0);
  useEffect(() => {
    if (approvalCount > seenApprovals.current && isDesktop() && document.hidden) {
      void notify("Baize", tx("Approval needed"));
    }
    seenApprovals.current = approvalCount;
  }, [approvalCount]);

  // Cmd/Ctrl+K opens search from anywhere in the app.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "k") {
        event.preventDefault();
        setSearchOpen((open) => !open);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const changeHidden = (next: NavLabel[]) => {
    setHidden(next);
    try {
      localStorage.setItem(NAV_KEY, JSON.stringify(next));
    } catch {
      // Preferences are optional; the sidebar still works without storage.
    }
  };

  if (isDesktopApp() && !gatewayBase()) return <GatewaySetup />;
  if (codex.checking) return <div className="loading">{tx("Loading…")}</div>;
  if (!codex.user || !workspaceId) return <SignIn onSignIn={codex.signIn} onRegister={codex.register} />;
  if (admin) {
    return (
      <Suspense fallback={<div className="loading">{tx("Loading…")}</div>}>
        <AdminConsole key={codex.user.id} user={codex.user} onSignOut={() => void codex.signOut()} />
      </Suspense>
    );
  }

  const error = notice ?? codex.error;
  const dismiss = () => {
    setNotice(null);
    codex.dismissError();
  };
  const onError = (message: string) => setNotice(message);
  const failWith = (err: unknown) => onError(err instanceof Error ? err.message : tx("Something went wrong."));
  const canEditOwned = (createdBy: string | null) => isAdmin || createdBy === userId;
  // On a phone the sidebar covers the page, so it closes once something is chosen from it.
  const closeOnPhone = () => {
    if (!window.matchMedia("(min-width: 761px)").matches) setSidebarOpen(false);
  };
  const navigate = (next: View) => {
    setView(next);
    closeOnPhone();
  };
  const openThread = (threadId: string) => {
    const thread = codex.threads.find((t) => t.id === threadId);
    setView("chat", thread ? (thread.repo_id ? "code" : "chat") : mode);
    closeOnPhone();
    void codex.selectThread(threadId);
  };
  const newChat = () => {
    if (mode === "code") {
      setView("code");
      codex.newChat();
      closeOnPhone();
      return;
    }
    setView("chat");
    codex.newChat();
    closeOnPhone();
  };
  // Chat and code are separate: each mode lists only its own sessions.
  const changeMode = (next: "chat" | "code") => {
    setView(next, next);
    codex.newChat();
    closeOnPhone();
  };
  // "Create with Baize" opens a new chat and asks for the plugin there; the chat's reply is read back.
  // The composer starts with the request; the person describes the plugin and sends it.
  const createPluginWithBaize = () => {
    if (!codex.environment) {
      onError(tx("Set up an environment before creating a plugin with Baize."));
      return;
    }
    setView("chat", "chat");
    codex.newChat();
    setPrefill(draftPrompt(tx("（在这里描述你想要的插件）")));
    closeOnPhone();
  };
  // "Save plugin" on a design in a chat: the plugin is added to the workspace, ready to install.
  const savePluginFromChat = async (draft: PluginDraft) => {
    if (!workspaceId) return;
    try {
      await pluginApi.create(workspaceId, { name: draft.name, description: draft.description, manifest: draft.manifest });
    } catch (err) {
      onError(err instanceof Error ? err.message : tx("Could not save the plugin."));
      throw err;
    }
  };
  const activeThread = codex.threads.find((t) => t.id === codex.activeId) ?? null;

  return (
    <PreviewProvider>
    <div className="app">
      <Sidebar
        open={sidebarOpen}
        onOpenSettings={() => setSettingsOpen(true)}
        onToggle={() => setSidebarOpen(!sidebarOpen)}
        threads={codex.threads.filter((t) => (mode === "code") === Boolean(t.repo_id))}
        mode={mode}
        onMode={changeMode}
        chatActive={codex.threads.some((t) => !t.repo_id && t.state === "running")}
        activeId={codex.activeId}
        activeView={view}
        onSelect={openThread}
        onRenameThread={(id, title) => codex.renameThread(id, title).catch(failWith)}
        onArchiveThread={(id) => codex.archiveThread(id).catch(failWith)}
        onDeleteThread={(id) => codex.deleteThread(id).catch(failWith)}
        onNew={newChat}
        onSearch={() => setSearchOpen(true)}
        onView={navigate}
        hidden={hidden}
        onHiddenChange={changeHidden}
        user={codex.user}
        workspaceName={codex.workspace?.name ?? ""}
        workspaceId={codex.workspace?.id ?? null}
        socketStatus={codex.socketStatus}
        onSignOut={() => void codex.signOut()}
      />
      <Suspense fallback={null}>
        {settingsOpen && <SettingsDialog user={codex.user!} workspace={codex.workspace} threads={codex.threads} onClose={() => setSettingsOpen(false)} onError={onError} />}
        {searchOpen && (
          <SearchDialog
            workspaceId={workspaceId}
            threads={codex.threads}
            onOpenThread={openThread}
            onOpenArtifacts={() => setView("artifacts")}

            onOpenProjects={() => setView("projects")}
            onOpenProject={openProject}
            onOpenScheduled={(taskId) => {
              setScheduledFocus({ projectId: null, taskId });
              setView("scheduled");
            }}
            onNew={newChat}
            onClose={() => setSearchOpen(false)}
            onError={onError}
          />
        )}
      </Suspense>
      <div className="workspace">
        {isDesktop() && <div className="desktop-drag-strip" data-tauri-drag-region />}
        {!sidebarOpen && (
          <button className="icon-button reopen" onClick={() => setSidebarOpen(true)} aria-label={tx("Open sidebar")}>
            <SidebarIcon />
          </button>
        )}
        <Suspense fallback={<div className="loading">{tx("Loading…")}</div>}>
          {view === "projects" && (
            <ProjectsPage
              workspaceId={workspaceId}
              projects={projects}
              threads={codex.threads}
              reload={reloadProjects}
              canEdit={(p: Project) => canEditOwned(p.created_by)}
              onNewScheduled={(projectId) => {
                setScheduledFocus({ projectId, taskId: null });
                setView("scheduled");
              }}
              onOpenScheduled={(taskId) => {
                setScheduledFocus({ projectId: null, taskId });
                setView("scheduled");
              }}
              onStartChat={(projectId) => {
                codex.setDraftProjectId(projectId);
                newChat();
              }}
              onOpenThread={openThread}
              onBack={() => setView("chat")}
              onError={onError}
              initialProjectId={projectFocus}
            />
          )}
          {view === "artifacts" && (
            <ArtifactsPage
              workspaceId={workspaceId}
              userId={userId}
              projects={projects}
              canEdit={(a: Artifact) => canEditOwned(a.created_by)}
              onBack={() => setView("chat")}
              onError={onError}
            />
          )}
          {view === "code" && (
            <CodePage
              workspaceId={workspaceId}
              environmentId={codex.environment?.id ?? null}
              onOpenThread={openThread}
              onError={onError}
            />
          )}
          {view === "customize" && (
            <PluginsPage
              workspaceId={workspaceId}
              environmentId={codex.environment?.id ?? null}
              isAdmin={isAdmin}
              onBack={() => setView("chat")}
              onError={onError}
              onCreateWithBaize={createPluginWithBaize}
            />
          )}
          {view === "scheduled" && (
            <ScheduledPage
              workspaceId={workspaceId}
              focus={scheduledFocus}
              projects={projects}
              canEdit={(t: ScheduledTask) => canEditOwned(t.created_by)}
              onOpenThread={openThread}
              onBack={() => setView("chat")}
              onError={onError}
            />
          )}
          {view === "chat" && (
            <Home
              onAddPlugin={savePluginFromChat}
              onAction={codex.runAction}
              predictions={codex.predictions}
              prefill={prefill}
              onPrefillUsed={() => setPrefill(null)}
              user={codex.user}
              threads={codex.threads}
              onOpenThread={openThread}
              workspaceId={workspaceId}
              thread={activeThread}
              turns={codex.turns}
              agentText={codex.agentText}
              streamText={codex.streamText}
              toolUses={codex.toolUses}
              environment={codex.environment}
              pools={codex.pools}
              activity={codex.activity}
              work={codex.work}
              diffs={codex.diffs}
              commandOutput={codex.commandOutput}
              approvals={codex.approvals}
              sending={codex.sending}
              projects={projects}
              draftProjectId={codex.draftProjectId}
              onDraftProject={codex.setDraftProjectId}
              onCreateProject={async (name: string) => {
                const created = await projectApi.create(workspaceId, { name, instructions: "" });
                await reloadProjects();
                return created.id;
              }}
              onThreadChanged={() => void codex.refreshThreads()}
              onSend={(text, options, poolId) => void codex.sendMessage(text, options, poolId)}
              onStop={(turnId) => void codex.interrupt(turnId)}
              onAnswer={codex.answerApproval}
              onFeedback={codex.setFeedback}
              onOpenArtifacts={() => setView("artifacts")}
              upload={codex.uploadAttachment}
              error={error}
              onError={onError}
              onDismissError={dismiss}
              notices={codex.notices}
              onDismissNotice={codex.dismissNotice}
            />
          )}
        </Suspense>
      </div>
    </div>
    </PreviewProvider>
  );
}
