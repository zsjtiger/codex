import { useCallback, useEffect, useRef, useState } from "react";
import { api, ApiError } from "../../services/http/client";
import { loadStoredToken, setToken } from "../../services/storage/session";
import type { Environment, LoginResponse, User, Workspace } from "../../shared/types/types";

interface SessionOptions {
  connect: (ws: Workspace) => Promise<void>;
  disconnect: () => void;
  fail: (error: unknown) => void;
  setError: (message: string | null) => void;
}

export function useSession({ connect, disconnect, fail, setError }: SessionOptions) {
  const [user, setUser] = useState<User | null>(null);
  const [checking, setChecking] = useState(true);
  const [workspace, setWorkspace] = useState<Workspace | null>(null);
  const [pools, setPools] = useState<Environment[]>([]);
  const [environment, setEnvironment] = useState<Environment | null>(null);
  const startedRef = useRef(false);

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

    setWorkspace(ws);
    setEnvironment(env);
    setPools(environments.filter((e) => e.endpoint === "worker://pool" && e.id !== env.id));
    await connect(ws);
  }, [connect]);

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
    [bootstrap, setError],
  );

  const register = useCallback(
    async (details: { username: string; email: string; password: string; display_name: string }) => {
      setError(null);
      const session = await api<LoginResponse>("POST", "/auth/users", details);
      setToken(session.token);
      await bootstrap();
    },
    [bootstrap, setError],
  );

  const signOut = useCallback(async () => {
    await api("DELETE", "/auth/sessions").catch(() => undefined);
    disconnect();
    setToken(null);
    setUser(null);
    setWorkspace(null);
    setEnvironment(null);
    setPools([]);
  }, [disconnect]);

  return { checking, user, workspace, environment, pools, signIn, register, signOut };
}
