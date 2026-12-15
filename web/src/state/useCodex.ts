import { appendCommandOutput, type CommandOutput } from "./commandOutput";
import { useCallback, useEffect, useRef, useState } from "react";
import { api, ApiError, loadStoredToken, setToken } from "../api/client";
import { attachments as attachmentApi, contentTypeOf, interruptTurn, rateTurn, threads as threadApi } from "../api/resources";
import type { Environment, LoginResponse, Thread, Turn, User, Workspace } from "../api/types";
import { type Frame, GatewaySocket, type SocketStatus } from "../realtime/socket";
import { tx } from "../i18n";
import { type ToolUse, mergeToolUses, toolUseFromItem } from "./toolUses";
import { WORK_METHODS, applyWorkEvent, type WorkLog } from "./work";

/** A suggestion of what to write next: being made, ready to use, or not made. */
export type Prediction = { status: "pending" } | { status: "ready"; text: string } | { status: "failed" };
import { publishEnvironment } from "./environmentEvents";
import { type Notice, newNotice, noticeFor } from "./notices";
import { publishThread } from "./threadEvents";

/** The gateway's event when it changed a chat itself. Its `change` names what changed. */
const CHAT_CHANGED = "baize/thread/changed";
/** Codex's own events that mean a chat changed, and what changed. */
const CODEX_CHAT_CHANGES: Record<string, string> = {
  "thread/name/updated": "title",
  "thread/archived": "archived",
  "thread/unarchived": "archived",
  "thread/deleted": "deleted",
  "thread/closed": "status",
  "thread/reverted": "reverted",
  "thread/status/changed": "status",
  "thread/settings/updated": "status",
};

export interface SendOptions {
  model?: string;
  effort?: string;
  attachment_ids?: string[];
  /** Skills chosen with "/name" in the composer; their instructions apply to this turn. */
  skill_ids?: string[];
}

/** What Codex is doing in one turn while it runs: its reasoning and the steps it has taken. */
export interface Activity {
  reasoning: string;
  steps: ToolUse[];
}

export interface Approval {
  requestId: string;
  threadId: string;
  method: string;
  params: Record<string, unknown>;
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

/**
 * All gateway state for the app: the signed-in user, their workspace, threads and
 * turns, the live reply text streamed for each turn, and pending approvals.
 */
export function useCodex() {
  const [user, setUser] = useState<User | null>(null);
  const [checking, setChecking] = useState(true);
  const [workspace, setWorkspace] = useState<Workspace | null>(null);
  const [pools, setPools] = useState<Environment[]>([]);
  const [environment, setEnvironment] = useState<Environment | null>(null);
  const [threads, setThreads] = useState<Thread[]>([]);
  const [activeId, setActiveId] = useState<string | null>(null);
  const [turns, setTurns] = useState<Turn[]>([]);
  const [agentText, setAgentText] = useState<Record<string, string>>({});
  // The assistant message being written, as it streams, for each codex turn. Cleared when the message completes.
  const [streamText, setStreamText] = useState<Record<string, string>>({});
  const [toolUses, setToolUses] = useState<Record<string, ToolUse[]>>({});
  // Live thinking for each codex turn: reasoning text and the steps (searches, commands, ...) so far.
  const [activity, setActivity] = useState<Record<string, Activity>>({});
  const [work, setWork] = useState<Record<string, WorkLog>>({});
  // The latest diff of everything each codex turn changed, from turn/diff/updated or the saved copy.
  const [diffs, setDiffs] = useState<Record<string, string>>({});
  // Suggestions of what to write next, by the codex turn they were made from.
  const [predictions, setPredictions] = useState<Record<string, Prediction>>({});
  // Output of command runs in code chats, by process id, as it streams.
  const [commandOutput, setCommandOutput] = useState<Record<string, CommandOutput>>({});
  const [approvals, setApprovals] = useState<Approval[]>([]);
  const [socketStatus, setSocketStatus] = useState<SocketStatus>("closed");
  const [error, setError] = useState<string | null>(null);
  // Warnings and notices codex sent, newest last. Shown above the chat until dismissed.
  const [notices, setNotices] = useState<Notice[]>([]);
  const [sending, setSending] = useState(false);
  const [draftProjectId, setDraftProjectId] = useState<string | null>(null);

  // Refs let long-lived callbacks (the WebSocket handler) read current values.
  const activeRef = useRef<string | null>(null);
  const workspaceRef = useRef<Workspace | null>(null);
  const socketRef = useRef<GatewaySocket | null>(null);
  const startedRef = useRef(false);

  const fail = useCallback((err: unknown) => setError(errorMessage(err)), []);

  const refreshThreads = useCallback(async (ws: Workspace) => {
    setThreads(await api<Thread[]>("GET", `/workspaces/${ws.id}/threads?archived=false&limit=100`));
  }, []);

  const loadTurns = useCallback(async (threadId: string) => {
    const [list, uses, work, diffList] = await Promise.all([
      api<Turn[]>("GET", `/threads/${threadId}/turns?limit=100`),
      threadApi.toolUses(threadId),
      threadApi.work(threadId),
      threadApi.diffs(threadId),
    ]);
    if (activeRef.current === threadId) setTurns(list);
    const stored = uses.map((use) => ({ id: use.item_id, kind: use.kind, label: use.label }));
    setToolUses((prev) => ({ ...prev, [threadId]: mergeToolUses(stored, prev[threadId] ?? []) }));
    // Finished work from before a reload. A live log for the same turn is the newer one, so it wins.
    const saved: Record<string, WorkLog> = {};
    for (const turn of work) {
      let log: WorkLog | undefined;
      for (const item of turn.items) {
        log = applyWorkEvent(log, "item/completed", { turnId: turn.codex_turn_id, item: item as Record<string, unknown> });
      }
      if (log) saved[turn.codex_turn_id] = log;
    }
    setWork((prev) => ({ ...saved, ...prev }));
    // A live diff for the same turn is newer than the saved one, so it wins.
    const savedDiffs = Object.fromEntries(diffList.map((turn) => [turn.codex_turn_id, turn.diff]));
    setDiffs((prev) => ({ ...savedDiffs, ...prev }));
  }, []);

  /** Reloads what a tab shows after its chat changed elsewhere. A chat deleted while open is closed here. */
  const applyChatChange = useCallback(
    (threadId: string, change: string) => {
      if (workspaceRef.current) void refreshThreads(workspaceRef.current).catch(fail);
      if (activeRef.current !== threadId) return;
      if (change === "deleted") {
        activeRef.current = null;
        setActiveId(null);
        setTurns([]);
        socketRef.current?.unsubscribe(threadId);
        return;
      }
      if (change === "reverted" || change === "feedback" || change === "status") void loadTurns(threadId).catch(fail);
    },
    [fail, loadTurns, refreshThreads],
  );

  const handleFrame = useCallback(
    (frame: Frame) => {
      // A notice about an environment as a whole, such as its account's limits, goes to the components showing it.
      if (frame.type === "event" && typeof frame.environmentId === "string") {
        const params = (frame.params ?? {}) as Record<string, unknown>;
        const notice = noticeFor(String(frame.method), params);
        if (notice) setNotices((prev) => [...prev.slice(-4), newNotice(notice)]);
        publishEnvironment(frame.environmentId, String(frame.method), params);
        return;
      }
      if (frame.type === "event" && frame.method === "fs/changed" && typeof frame.threadId === "string") {
        publishThread(frame.threadId, "fs/changed", (frame.params ?? {}) as Record<string, unknown>);
        return;
      }
      // codex's suggestion for the next message is ready, or could not be made.
      if (frame.type === "event" && frame.method === "thread/prediction/updated" && typeof frame.params === "object" && frame.params !== null) {
        const params = frame.params as { sourceTurnId?: unknown; result?: { type?: unknown; text?: unknown } };
        const key = typeof params.sourceTurnId === "string" ? params.sourceTurnId : "";
        const text = typeof params.result?.text === "string" ? params.result.text.trim() : "";
        if (key) {
          setPredictions((prev) => ({
            ...prev,
            [key]: params.result?.type === "completed" && text ? { status: "ready", text } : { status: "failed" },
          }));
        }
      }
      // A chat's goal changed: the goal bar reads it again.
      if (frame.type === "event" && (frame.method === "thread/goal/updated" || frame.method === "thread/goal/cleared") && typeof frame.threadId === "string") {
        publishThread(frame.threadId, String(frame.method), (frame.params ?? {}) as Record<string, unknown>);
      }
      if (frame.type === "event") {
        const notice = noticeFor(String(frame.method), (frame.params ?? {}) as Record<string, unknown>);
        if (notice) setNotices((prev) => [...prev.slice(-4), newNotice(notice)]);
      }
      switch (frame.type) {
        case "event": {
          const method = frame.method as string;
          const params = frame.params as Record<string, any>;
          const turnKey = params.turnId as string | undefined;
          if (turnKey && (method === "item/reasoning/summaryTextDelta" || method === "item/reasoning/textDelta")) {
            const delta = String(params.delta ?? "");
            setActivity((prev) => {
              const current = prev[turnKey] ?? { reasoning: "", steps: [] };
              return { ...prev, [turnKey]: { ...current, reasoning: current.reasoning + delta } };
            });
          }
          if (method === "command/exec/outputDelta") {
            setCommandOutput((prev) => appendCommandOutput(prev, params));
          }
          if (method === "turn/diff/updated" && typeof params.turnId === "string") {
            const key = params.turnId;
            setDiffs((prev) => ({ ...prev, [key]: String(params.diff ?? "") }));
          }
          // Commands, their output, file diffs and the plan, for the code view.
          if (WORK_METHODS.has(method)) {
            const key = params.turnId as string | undefined;
            if (key) setWork((prev) => ({ ...prev, [key]: applyWorkEvent(prev[key], method, params) }));
          }
          const step = method === "item/started" || method === "item/completed" ? toolUseFromItem(params.item) : null;
          if (turnKey && step) {
            setActivity((prev) => {
              const current = prev[turnKey] ?? { reasoning: "", steps: [] };
              if (current.steps.some((existing) => existing.id === step.id)) return prev;
              return { ...prev, [turnKey]: { ...current, steps: [...current.steps, step] } };
            });
          }
          if (method === "item/agentMessage/delta" && typeof params.turnId === "string") {
            const key = params.turnId;
            const delta = String(params.delta ?? "");
            setStreamText((prev) => ({ ...prev, [key]: (prev[key] ?? "") + delta }));
          }
          if (method === "item/completed" && params.item?.type === "agentMessage") {
            const key = params.turnId as string;
            const text = params.item.text as string;
            setAgentText((prev) => ({ ...prev, [key]: prev[key] ? `${prev[key]}\n\n${text}` : text }));
            setStreamText((prev) => {
              const { [key]: _done, ...rest } = prev;
              return rest;
            });
          }
          const use = method === "item/completed" ? toolUseFromItem(params.item) : null;
          const threadId = (params.threadId ?? frame.threadId) as string | undefined;
          if (use && threadId) {
            setToolUses((prev) => {
              const list = prev[threadId] ?? [];
              if (list.some((existing) => existing.id === use.id)) return prev;
              return { ...prev, [threadId]: [...list, use] };
            });
          }
          // A chat changed on the gateway or in codex (another tab, or a device): reload what this tab shows.
          const codexChange = CODEX_CHAT_CHANGES[method];
          if (method === CHAT_CHANGED) applyChatChange(frame.threadId as string, String(params.change));
          else if (codexChange) applyChatChange(frame.threadId as string, codexChange);
          if (method === "serverRequest/resolved") {
            // Answered in another tab or by codex itself: the card is no longer waiting for this tab.
            setApprovals((prev) => prev.filter((a) => a.requestId !== params.requestId));
          }
          if (method === "turn/started" || method === "turn/completed") {
            if (frame.threadId === activeRef.current) void loadTurns(frame.threadId as string).catch(fail);
            if (workspaceRef.current) void refreshThreads(workspaceRef.current).catch(fail);
          }
          break;
        }
        case "workspaceChanged":
          // A chat in this workspace was added, changed or removed, perhaps in another tab or on another device.
          if (frame.workspaceId === workspaceRef.current?.id) applyChatChange(String(frame.threadId), String(frame.change));
          break;
        case "approvalRequest":
          setApprovals((prev) => [
            ...prev,
            {
              requestId: frame.requestId as string,
              threadId: frame.threadId as string,
              method: frame.method as string,
              params: frame.params as Record<string, unknown>,
            },
          ]);
          break;
        case "approvalAccepted":
          setApprovals((prev) => prev.filter((a) => a.requestId !== frame.requestId));
          break;
        case "error":
          setError(frame.message as string);
          break;
      }
    },
    [fail, applyChatChange, loadTurns, refreshThreads],
  );

  useEffect(() => {
    const onVisible = () => {
      if (document.visibilityState === "visible" && workspaceRef.current) void refreshThreads(workspaceRef.current).catch(() => {});
    };
    document.addEventListener("visibilitychange", onVisible);
    return () => document.removeEventListener("visibilitychange", onVisible);
  }, [refreshThreads]);

  const bootstrap = useCallback(async () => {
    const me = await api<User>("GET", "/me");
    setUser(me);

    const workspaces = await api<Workspace[]>("GET", "/workspaces");
    const ws =
      workspaces[0] ??
      (await api<Workspace>("POST", "/workspaces", { slug: `personal-${me.id.slice(0, 8)}`, name: "Personal" }));
    const environments = await api<Environment[]>("GET", `/workspaces/${ws.id}/environments`);
    const env =
      environments[0] ?? (await api<Environment>("POST", `/workspaces/${ws.id}/environments`, { name: "local" }));

    workspaceRef.current = ws;
    setWorkspace(ws);
    setEnvironment(env);
    setPools(environments.filter((e) => e.endpoint === "worker://pool" && e.id !== env.id));
    await refreshThreads(ws);

    if (!socketRef.current) {
      socketRef.current = new GatewaySocket(handleFrame, setSocketStatus);
      await socketRef.current.start();
    }
    socketRef.current.subscribeWorkspace(ws.id);
    if (activeRef.current) socketRef.current.subscribe(activeRef.current);
  }, [handleFrame, refreshThreads]);

  // Restore a stored session once. The socket then lives for the page's lifetime.
  useEffect(() => {
    if (startedRef.current) return;
    startedRef.current = true;
    const stored = loadStoredToken();
    if (!stored) {
      setChecking(false);
      return;
    }
    setToken(stored);
    bootstrap()
      .catch((err) => {
        if (err instanceof ApiError && err.status === 401) setToken(null);
        else fail(err);
      })
      .finally(() => setChecking(false));
  }, [bootstrap, fail]);

  const signIn = useCallback(
    async (username: string, password: string) => {
      setError(null);
      const session = await api<LoginResponse>("POST", "/auth/sessions", { username, password });
      setToken(session.token);
      await bootstrap();
    },
    [bootstrap],
  );

  const register = useCallback(
    async (details: { username: string; email: string; password: string; display_name: string }) => {
      setError(null);
      const session = await api<LoginResponse>("POST", "/auth/users", details);
      setToken(session.token);
      await bootstrap();
    },
    [bootstrap],
  );

  const signOut = useCallback(async () => {
    await api("DELETE", "/auth/sessions").catch(() => undefined);
    socketRef.current?.stop();
    socketRef.current = null;
    setToken(null);
    workspaceRef.current = null;
    activeRef.current = null;
    setUser(null);
    setWorkspace(null);
    setEnvironment(null);
    setPools([]);
    setThreads([]);
    setActiveId(null);
    setTurns([]);
    setAgentText({});
    setStreamText({});
    setApprovals([]);
  }, []);

  const selectThread = useCallback(
    async (threadId: string | null) => {
      const previous = activeRef.current;
      activeRef.current = threadId;
      setActiveId(threadId);
      setTurns([]);
      if (previous && previous !== threadId) socketRef.current?.unsubscribe(previous);
      if (threadId) {
        socketRef.current?.subscribe(threadId);
        await loadTurns(threadId).catch(fail);
      }
    },
    [fail, loadTurns],
  );

  const sendMessage = useCallback(
    async (text: string, options: SendOptions = {}, poolId?: string) => {
      const input = text.trim();
      const ws = workspaceRef.current;
      if (!input || sending || !ws || !environment) return;
      setSending(true);
      setError(null);
      try {
        let threadId = activeRef.current;
        if (!threadId) {
          const created = await threadApi.create(ws.id, {
            title: input.slice(0, 60),
            environment_id: poolId ?? environment.id,
            project_id: draftProjectId,
          });
          threadId = created.id;
          await refreshThreads(ws);
          await selectThread(threadId);
        }
        // A message sent while a turn runs is a note for that turn, not a turn of its own.
        const running = turns.find((t) => (t.status === "running" || t.status === "queued") && t.codex_turn_id);
        if (running && !options.attachment_ids && !options.skill_ids) {
          try {
            await threadApi.steer(threadId, input);
            await loadTurns(threadId);
            return;
          } catch {
            // The turn finished meanwhile: the message goes ahead as the next turn.
          }
        }
        await threadApi.send(threadId, { input, ...options });
        await loadTurns(threadId);
        await refreshThreads(ws);
      } catch (err) {
        fail(err);
      } finally {
        setSending(false);
      }
    },
    [draftProjectId, environment, fail, loadTurns, refreshThreads, selectThread, sending, turns],
  );

  // Starts a new chat from a finished reply, and opens it.
  const suggestNext = useCallback(
    async (turn: Turn) => {
      if (!turn.codex_turn_id) return;
      const key = turn.codex_turn_id;
      setPredictions((prev) => ({ ...prev, [key]: { status: "pending" } }));
      try {
        await threadApi.suggestNext(turn.id);
      } catch (err) {
        setPredictions((prev) => ({ ...prev, [key]: { status: "failed" } }));
        fail(err);
      }
    },
    [fail],
  );

  const dismissSuggestion = useCallback((codexTurnId: string) => {
    setPredictions((prev) => {
      const { [codexTurnId]: _dismissed, ...rest } = prev;
      return rest;
    });
  }, []);

  const revertTurn = useCallback(
    async (turnId: string) => {
      const threadId = activeRef.current;
      if (!threadId) return;
      setError(null);
      try {
        await threadApi.revert(turnId);
        await loadTurns(threadId);
      } catch (err) {
        fail(err);
      }
    },
    [fail, loadTurns],
  );

  const forkFromTurn = useCallback(
    async (turnId: string) => {
      const threadId = activeRef.current;
      const ws = workspaceRef.current;
      if (!threadId || !ws) return;
      setError(null);
      try {
        const forked = await threadApi.fork(threadId, turnId);
        await refreshThreads(ws);
        await selectThread(forked.id);
      } catch (err) {
        fail(err);
      }
    },
    [fail, refreshThreads, selectThread],
  );

  // A review or a compaction of the open chat, from the message box.
  const runAction = useCallback(
    async (action: "review" | "compact") => {
      const threadId = activeRef.current;
      const ws = workspaceRef.current;
      if (!threadId || !ws) return;
      setError(null);
      try {
        if (action === "compact") await threadApi.compact(threadId);
        else await threadApi.review(threadId, { type: "uncommittedChanges" });
        await loadTurns(threadId);
        await refreshThreads(ws);
      } catch (err) {
        fail(err);
      }
    },
    [fail, loadTurns, refreshThreads],
  );

  const interrupt = useCallback(
    async (turnId: string) => {
      try {
        await interruptTurn(turnId);
      } catch (err) {
        fail(err);
      }
    },
    [fail],
  );

  const uploadAttachment = useCallback(
    async (file: File): Promise<string> => {
      const ws = workspaceRef.current;
      if (!ws) throw new Error(tx("No workspace yet."));
      const meta = await attachmentApi.create(ws.id, {
        filename: file.name,
        content_type: contentTypeOf(file),
        size_bytes: file.size,
      });
      await attachmentApi.upload(meta.id, file);
      return meta.id;
    },
    [],
  );

  const setFeedback = useCallback(
    async (turnId: string, rating: "up" | "down" | null) => {
      setTurns((prev) => prev.map((turn) => (turn.id === turnId ? { ...turn, feedback: rating } : turn)));
      try {
        await rateTurn(turnId, rating);
      } catch (err) {
        fail(err);
        const threadId = activeRef.current;
        if (threadId) await loadTurns(threadId).catch(fail);
      }
    },
    [fail, loadTurns],
  );

  const answerApproval = useCallback((approval: Approval, result: unknown) => {
    socketRef.current?.answerApproval(approval.requestId, result);
    setApprovals((prev) => prev.filter((a) => a.requestId !== approval.requestId));
  }, []);

  return {
    checking,
    user,
    workspace,
    environment,
    pools,
    threads,
    activeId,
    turns,
    agentText,
    streamText,
    toolUses,
    activity,
    work,
    diffs,
    commandOutput,
    approvals,
    socketStatus,
    error,
    sending,
    dismissError: () => setError(null),
    notices,
    dismissNotice: (id: number) => setNotices((prev) => prev.filter((notice) => notice.id !== id)),
    draftProjectId,
    setDraftProjectId,
    refreshThreads: () => (workspaceRef.current ? refreshThreads(workspaceRef.current) : Promise.resolve()),
    interrupt,
    uploadAttachment,
    reportError: fail,
    signIn,
    register,
    signOut,
    selectThread,
    newChat: () => void selectThread(null),
    /** Renames a chat in the sidebar and in the open view. */
    renameThread: async (threadId: string, title: string) => {
      await threadApi.rename(threadId, title);
      if (workspaceRef.current) await refreshThreads(workspaceRef.current);
    },
    /** Archives a chat: it leaves the sidebar, and the open view if it was open. */
    archiveThread: async (threadId: string) => {
      await threadApi.archive(threadId);
      if (activeRef.current === threadId) await selectThread(null);
      if (workspaceRef.current) await refreshThreads(workspaceRef.current);
    },
    /** Deletes a chat and its messages. */
    deleteThread: async (threadId: string) => {
      await threadApi.remove(threadId);
      if (activeRef.current === threadId) await selectThread(null);
      if (workspaceRef.current) await refreshThreads(workspaceRef.current);
    },
    sendMessage,
    runAction,
    forkFromTurn,
    revertTurn,
    predictions,
    suggestNext,
    dismissSuggestion,
    answerApproval,
    setFeedback,
  };
}

export type CodexState = ReturnType<typeof useCodex>;
