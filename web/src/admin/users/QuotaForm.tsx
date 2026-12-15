import { useI18n } from "../../locales/i18n";
import {
  accountLabels,
  fields,
  quotaMaximum,
  type Account,
  type Quotas,
} from "./quotas";

interface Props {
  target: Account;
  inherited?: Quotas;
  saving: boolean;
  onSave: (quotas: Quotas) => void;
}

export function QuotaForm({ target, inherited, saving, onSave }: Props) {
  const { labels, quotaLabels, tr } = accountLabels(useI18n().locale === "zh");
  return (
    <form
      key={target.id}
      onSubmit={(e) => {
        e.preventDefault();
        const form = new FormData(e.currentTarget);
        const read = (key: keyof Quotas) =>
          form.get(key) === "" ? null : Number(form.get(key));
        onSave({
          daily_tokens: read("daily_tokens"),
          monthly_tokens: read("monthly_tokens"),
          max_sandboxes: read("max_sandboxes"),
          daily_sandbox_seconds: read("daily_sandbox_seconds"),
          storage_mib: read("storage_mib"),
          max_active: read("max_active"),
        });
      }}
    >
      <p>
        {tr("运行沙箱", "Running sandboxes")} {target.sandbox_active} ·{" "}
        {tr("今日执行", "Today")} {target.sandbox_seconds} s ·{" "}
        {tr("附件已用", "Attachments")}{" "}
        {(target.stored_bytes / 1048576).toFixed(2)} MiB
      </p>
      {fields.map((k) => (
        <label className="ba-quota" key={k}>
          {quotaLabels[k]}
          <input
            name={k}
            type="number"
            min={0}
            max={quotaMaximum(k)}
            defaultValue={target[k] ?? ""}
            placeholder={String(inherited?.[k] ?? tr("不限", "Unlimited"))}
          />
        </label>
      ))}
      <p>
        {tr(
          "留空继承套餐，无套餐时不限，0 停用对应资源。按 UTC 统计，沙箱额度不足时排队，运行中任务可能超额。附件不含工作卷。",
          "Blank inherits the plan or is unlimited. Zero disables that resource. Sandbox limits defer queued work. Running jobs may exceed UTC quotas. Volumes excluded.",
        )}
      </p>
      <button className="ba-solid" disabled={saving}>
        {labels.set_quotas}
      </button>
    </form>
  );
}
