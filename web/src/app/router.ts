import { useCallback, useEffect, useState } from "react";
import { isAdminPath, readRoute, routeUrl, type View, type Mode } from "./routes";

function currentRoute() {
  const url = new URL(window.location.href);
  return { ...readRoute(url), admin: isAdminPath(url.pathname) };
}

export function useRouter() {
  const [route, setRoute] = useState(currentRoute);
  useEffect(() => {
    const restore = () => setRoute(currentRoute());
    window.addEventListener("popstate", restore);
    return () => window.removeEventListener("popstate", restore);
  }, []);

  const setView = useCallback((view: View, mode?: Mode) => {
    const current = currentRoute();
    if (current.admin) return;
    const next = view === "code" ? "code" : mode ?? current.mode;
    if (view === current.view && next === current.mode) return;
    window.history.pushState(null, "", routeUrl(new URL(window.location.href), view, next));
    setRoute(currentRoute());
  }, []);
  return { ...route, setView };
}
