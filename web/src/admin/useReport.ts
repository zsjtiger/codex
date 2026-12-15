import { useState, useEffect } from "react";
import { api } from "../services/http/client";

export function useReport<T>(path: string, revision: number) {
  const [data, setData] = useState<T>();
  const [error, setError] = useState("");
  useEffect(() => {
    let live = true;
    setData(undefined);
    setError("");
    api<T>("GET", path)
      .then((d) => {
        if (live) setData(d);
      })
      .catch((e) => {
        if (live) setError(String(e));
      });
    return () => {
      live = false;
    };
  }, [path, revision]);
  return { data, error };
}
