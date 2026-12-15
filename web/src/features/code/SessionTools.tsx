import { useState } from "react";
import { threads as threadApi } from "../../services/http/resources";
import type { Thread } from "../../shared/types/types";
import { tx } from "../../locales/i18n";
import type { CommandOutput } from "./state/commandOutput";
import { CheckoutFiles } from "./CheckoutFiles";
import { RunCommand } from "./RunCommand";
import { WorkspaceChanges } from "./WorkspaceChanges";
import { BackgroundTerminals } from "./BackgroundTerminals";

interface SessionToolsProps {
  thread: Thread;
  commandOutput: Record<string, CommandOutput>;
  onError: (message: string) => void;
}

export default function SessionTools({ thread, commandOutput, onError }: SessionToolsProps) {
  return (
    <>
      <CommitBar threadId={thread.id} branch={thread.work_branch} onError={onError} />
      <PreviewBar threadId={thread.id} onError={onError} />
      <CheckoutFiles threadId={thread.id} onError={onError} />
      <RunCommand threadId={thread.id} output={commandOutput} onError={onError} />
      <WorkspaceChanges threadId={thread.id} onError={onError} />
      <BackgroundTerminals threadId={thread.id} onError={onError} />
    </>
  );
}

/** In a code session: commit what the session changed, and push its branch. */
function CommitBar({ threadId, branch, onError }: { threadId: string; branch: string | null; onError: (message: string) => void }) {
  const [open, setOpen] = useState(false);
  const [message, setMessage] = useState("");
  const [busy, setBusy] = useState(false);
  const [pushed, setPushed] = useState<string | null>(null);

  const commit = async () => {
    setBusy(true);
    setPushed(null);
    try {
      const result = await threadApi.commit(threadId, message.trim());
      setPushed(`${tx("Pushed to")} ${result.branch} · ${result.sha.slice(0, 7)}`);
      setMessage("");
      setOpen(false);
    } catch (err) {
      onError(err instanceof Error ? err.message : tx("Could not commit."));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="commit-bar">
      <button className="used-toggle" aria-expanded={open} onClick={() => setOpen((v) => !v)}>
        {tx("Commit and push")}
      </button>
      {branch && <span className="muted small">{branch}</span>}
      {pushed && <span className="muted small">{pushed}</span>}
      {open && (
        <form
          className="commit-form"
          onSubmit={(event) => {
            event.preventDefault();
            void commit();
          }}
        >
          <input
            value={message}
            onChange={(event) => setMessage(event.target.value)}
            placeholder={tx("Commit message")}
            aria-label={tx("Commit message")}
            maxLength={500}
          />
          <button className="primary" disabled={busy || !message.trim()}>
            {tx("Commit and push")}
          </button>
        </form>
      )}
    </div>
  );
}

/** In a code session: screenshot an HTML page of the checkout, as Chromium draws it on the gateway. */
function PreviewBar({ threadId, onError }: { threadId: string; onError: (message: string) => void }) {
  const [path, setPath] = useState("index.html");
  const [busy, setBusy] = useState(false);
  const [shot, setShot] = useState<string | null>(null);

  const preview = async () => {
    setBusy(true);
    try {
      const blob = await threadApi.preview(threadId, path.trim());
      setShot((previous) => {
        if (previous) URL.revokeObjectURL(previous);
        return URL.createObjectURL(blob);
      });
    } catch (err) {
      onError(err instanceof Error ? err.message : tx("The page could not be shown."));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="preview-bar">
      <form
        className="preview-form"
        onSubmit={(event) => {
          event.preventDefault();
          void preview();
        }}
      >
        <input
          value={path}
          onChange={(event) => setPath(event.target.value)}
          placeholder={tx("Page in the checkout, such as site/index.html")}
          aria-label={tx("Page to preview")}
        />
        <button className="primary" disabled={busy || !path.trim()}>
          {busy ? tx("Preview…") : tx("Preview")}
        </button>
      </form>
      {shot && (
        <figure className="preview-shot">
          <img src={shot} alt={tx("Screenshot of the page")} />
          <figcaption>
            <button className="link-button" onClick={() => {
              URL.revokeObjectURL(shot);
              setShot(null);
            }}>
              {tx("Close")}
            </button>
          </figcaption>
        </figure>
      )}
    </div>
  );
}
