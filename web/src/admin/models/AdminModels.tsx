import { useEffect, useState } from "react";
import { api } from "../../services/http/client";
import { useI18n } from "../../locales/i18n";

type Model = {
  model: string;
  enabled: boolean;
  admins_only: boolean;
  input_price: number;
  output_price: number;
  cost: number;
  keys: { id: string; provider: string; label: string }[];
};
type Catalog = {
  managed: boolean;
  configured: boolean;
  providers: string[];
  models: Model[];
};
export function AdminModels() {
  const { locale } = useI18n();
  const tr = (zh: string, en: string) => (locale === "zh" ? zh : en);
  const [data, setData] = useState<Catalog>();
  const [edit, setEdit] = useState<Model>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [revision, refresh] = useState(0);
  useEffect(() => {
    let live = true;
    api<Catalog>("GET", "/admin/models")
      .then((d) => {
        if (live) setData(d);
      })
      .catch((e) => {
        if (live) setError(String(e));
      });
    return () => {
      live = false;
    };
  }, [revision]);
  async function save(body: object, form?: HTMLFormElement) {
    setBusy(true);
    setError("");
    try {
      await api("POST", "/admin/models", body);
      form?.reset();
      if (form?.elements.namedItem("model")) setEdit(undefined);
      refresh((v) => v + 1);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <div className="ba-models">
      {error && <p role="alert">{error}</p>}
      {!data && !error && <p>{tr("加载中…", "Loading…")}</p>}
      {data && (
        <>
          <p>
            {data.managed
              ? tr(
                  "托管已启用 · 仅本地执行环境",
                  "Managed · local environments only",
                )
              : tr(
                  "托管未启用。当前仍使用原有模型配置，设置 GATEWAY_MANAGED_MODELS=1 后重启服务生效。",
                  "Management is off. Set GATEWAY_MANAGED_MODELS=1 and restart to activate.",
                )}
          </p>
          {!data.configured && (
            <p role="alert">
              {tr(
                "存储密钥前请配置 GATEWAY_SECRET_KEY。",
                "Configure GATEWAY_SECRET_KEY before adding keys.",
              )}
            </p>
          )}
          <form
            key={edit?.model ?? ""}
            onSubmit={(e) => {
              e.preventDefault();
              const f = new FormData(e.currentTarget);
              void save(
                {
                  action: "save_model",
                  model: f.get("model"),
                  enabled: f.has("enabled"),
                  admins_only: f.has("admins_only"),
                  input_price: Number(f.get("input")),
                  output_price: Number(f.get("output")),
                },
                e.currentTarget,
              );
            }}
          >
            <label>
              {tr("模型 ID", "Model ID")}
              <input
                name="model"
                readOnly={!!edit}
                defaultValue={edit?.model}
                required
                maxLength={100}
                placeholder="gpt-5"
              />
            </label>
            <label>
              {tr("输入 $ / 百万 Token", "Input $ / 1M tokens")}
              <input
                type="number"
                name="input"
                required
                step="any"
                min={0}
                defaultValue={edit?.input_price}
              />
            </label>
            <label>
              {tr("输出 $ / 百万 Token", "Output $ / 1M tokens")}
              <input
                type="number"
                name="output"
                required
                step="any"
                min={0}
                defaultValue={edit?.output_price}
              />
            </label>
            <label>
              <input
                type="checkbox"
                name="enabled"
                defaultChecked={edit?.enabled ?? true}
              />
              {tr("启用", "Enabled")}
            </label>
            <label>
              <input
                type="checkbox"
                name="admins_only"
                defaultChecked={edit?.admins_only}
              />
              {tr("仅管理员", "Admins only")}
            </label>
            <button disabled={busy} className="ba-solid">
              {edit ? tr("保存修改", "Save") : tr("添加模型", "Add model")}
            </button>
            {edit && (
              <button type="button" onClick={() => setEdit(undefined)}>
                {tr("取消", "Cancel")}
              </button>
            )}
          </form>
          {data.models.map((m) => (
            <article key={m.model}>
              <div className="ba-row">
                <h2>{m.model}</h2>
                <span>
                  {!m.enabled
                    ? tr("已停用", "Disabled")
                    : m.admins_only
                      ? tr("仅管理员", "Admins only")
                      : tr("所有用户", "All users")}
                </span>
                <button onClick={() => setEdit(m)}>{tr("编辑", "Edit")}</button>
              </div>
              <p>
                {tr(
                  "输入 / 输出单价（美元 / 百万 Token）",
                  "Input / output USD per 1M tokens",
                )}{" "}
                {m.input_price} / {m.output_price} ·{" "}
                {tr("近 30 天预估成本", "30-day estimated cost")} $
                {m.cost.toFixed(6)}
              </p>
              <h3>
                {tr(
                  "密钥池 · 按添加顺序尝试",
                  "Keys · tried in creation order",
                )}
              </h3>
              {!m.keys.length && (
                <p>
                  {tr(
                    "尚未添加密钥，模型暂不可用。",
                    "Add a key to make this model available.",
                  )}
                </p>
              )}
              {m.keys.map((k, i) => (
                <div className="ba-row" key={k.id}>
                  <strong>
                    {i + 1}. {k.label}
                  </strong>
                  <span>
                    {k.provider}{" "}
                    {!data.providers.includes(k.provider) &&
                      tr("（供应商未授权）", "(provider unavailable)")}
                  </span>
                  <button
                    className="ba-danger"
                    disabled={busy}
                    onClick={() => {
                      if (
                        confirm(tr("移除密钥？", "Remove key?") + " " + k.label)
                      )
                        void save({ action: "remove_key", id: k.id });
                    }}
                  >
                    {tr("移除", "Remove")}
                  </button>
                </div>
              ))}
              <form
                onSubmit={(e) => {
                  e.preventDefault();
                  const f = new FormData(e.currentTarget);
                  void save(
                    {
                      action: "add_key",
                      model: m.model,
                      label: f.get("label"),
                      provider: f.get("provider"),
                      key: f.get("key"),
                    },
                    e.currentTarget,
                  );
                }}
              >
                <label>
                  {tr("供应商地址", "Provider base")}
                  <select name="provider" required>
                    {data.providers.map((p) => (
                      <option key={p}>{p}</option>
                    ))}
                  </select>
                </label>
                <label>
                  {tr("密钥标签", "Key label")}
                  <input name="label" required maxLength={80} />
                </label>
                <label>
                  API Key
                  <input
                    type="password"
                    name="key"
                    autoComplete="new-password"
                    required
                    maxLength={4096}
                  />
                </label>
                <button disabled={busy || !data.configured}>
                  {tr("添加密钥", "Add key")}
                </button>
              </form>
            </article>
          ))}
        </>
      )}
    </div>
  );
}
