import { useCallback, useState } from "react";
import { useSession } from "../../features/auth/useSession";
import type { SendOptions } from "../../features/chat/types";
import { useChatStream } from "./useChatStream";
import { attachments as attachmentApi, contentTypeOf, interruptTurn, rateTurn, threads as threadApi } from "../../services/http/resources";
import { tx } from "../../locales/i18n";

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

/**
 * All gateway state for the app: the signed-in user, their workspace, threads and
 * turns, the live reply text streamed for each turn, and pending approvals.
 */
export function useCodex() {
  const [error, setError] = useState<string | null>(null);
  const [sending, setSending] = useState(false);
  const [draftProjectId, setDraftProjectId] = useState<string | null>(null);

  const fail = useCallback((err: unknown) => setError(errorMessage(err)), []);
  const {
    connect, disconnect, activeRef, workspaceRef, refreshThreads, loadTurns,
    setTurns, selectThread, ...chat
  } = useChatStream(fail, setError);
  const session = useSession({ connect, disconnect, fail, setError });
  const { environment } = session;
  const { turns } = chat;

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

  return {
    ...session,
    ...chat,
    error,
    sending,
    dismissError: () => setError(null),
    draftProjectId,
    setDraftProjectId,
    refreshThreads: () => (workspaceRef.current ? refreshThreads(workspaceRef.current) : Promise.resolve()),
    interrupt,
    uploadAttachment,
    reportError: fail,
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
    setFeedback,
  };
}

export type CodexState = ReturnType<typeof useCodex>;
