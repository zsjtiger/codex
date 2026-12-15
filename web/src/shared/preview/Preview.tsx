import { createContext, lazy, Suspense, useContext, useState } from "react";

const PreviewPanel = lazy(() => import("./PreviewPanel"));

/** What the side panel shows: a code block, a document artifact, or a file sent in a message. */
export type PreviewItem =
  | { kind: "code"; title: string; lang: string; text: string }
  | { kind: "document"; title: string; content: string; artifactId?: string; live?: boolean; onSaved?: (doc: { title: string; content: string }) => void }
  | { kind: "file"; title: string; attachmentId: string; contentType: string }
  // A text file of a code chat's checkout, edited in place. `onSave` writes the new text back to the checkout.
  | { kind: "checkout"; title: string; text: string; onSave: (text: string) => Promise<void> };

interface PreviewContextValue {
  open: (item: PreviewItem) => void;
  /** What the panel shows now, or null when it is closed. */
  current: PreviewItem | null;
}

const PreviewContext = createContext<PreviewContextValue>({ open: () => {}, current: null });

/** Opens an item in the side panel. Outside a provider, opening does nothing. */
export const usePreview = () => useContext(PreviewContext);

/** Holds the open preview and renders the side panel. Wrap the app in it. */
export function PreviewProvider({ children }: { children: React.ReactNode }) {
  const [item, setItem] = useState<PreviewItem | null>(null);
  return (
    <PreviewContext.Provider value={{ open: setItem, current: item }}>
      {children}
      {item && <Suspense fallback={null}><PreviewPanel item={item} onClose={() => setItem(null)} /></Suspense>}
    </PreviewContext.Provider>
  );
}
