const views = ["chat", "artifacts", "customize", "scheduled", "projects", "code"] as const;
export type View = (typeof views)[number];
export type Mode = "chat" | "code";

export function isAdminPath(path: string) {
  return /^\/admin\/?$/.test(path);
}

export function readRoute(url: URL): { view: View; mode: Mode } {
  const query = url.searchParams;
  const view = query.has("github") ? "code" : views.find((v) => v === query.get("view")) ?? "chat";
  const mode = view === "code" || query.get("mode") === "code" ? "code" : "chat";
  return { view, mode };
}

// Keep the existing base path for Tauri, static hosting and shared links.
export function routeUrl(current: URL, view: View, mode: Mode) {
  const url = new URL(current);
  if (view === "chat") url.searchParams.delete("view");
  else url.searchParams.set("view", view);
  if (mode === "code" && view !== "code") url.searchParams.set("mode", mode);
  else url.searchParams.delete("mode");
  url.hash = "";
  return url;
}
