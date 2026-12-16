export type Metrics = {
  cores: number;
  load: number;
  available: number;
  total: number;
  disk: number;
};
export function warnings(m: Metrics | null) {
  if (!m) return ["missing"] as const;
  const flags: ("load" | "memory" | "disk")[] = [];
  if (m.load > m.cores) flags.push("load");
  if (m.available < m.total * 0.1) flags.push("memory");
  if (m.disk < 1024) flags.push("disk");
  return flags;
}
