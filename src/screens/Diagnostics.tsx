import { useCallback, useEffect, useState } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { api, errorMessage, type DiagnosticEntry } from "../api";

/** The entries as plain text, to paste into a message. */
function asText(entries: DiagnosticEntry[]): string {
  return entries.map((e) => `${new Date(e.at * 1000).toISOString()} [${e.kind}] ${e.message}`).join("\n");
}

/** Copies text, with a fallback for webviews without the clipboard API. */
async function copyText(text: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(text);
  } catch {
    const area = document.createElement("textarea");
    area.value = text;
    document.body.appendChild(area);
    area.select();
    const ok = document.execCommand("copy");
    area.remove();
    if (!ok) throw new Error("Copying isn't allowed here.");
  }
}

/**
 * Settings → Diagnostics: what the app noted about itself, newest first, under
 * the version and build it came from. Copy puts it all on the clipboard.
 * Adapted from madsbuch/learn-polish.
 */
// Spec: DGN-2, DGN-7
export function DiagnosticsSettings() {
  const [entries, setEntries] = useState<DiagnosticEntry[] | null>(null);
  const [version, setVersion] = useState("");
  const [note, setNote] = useState<string | null>(null);
  useEffect(() => {
    getVersion().then(setVersion, () => setVersion("?"));
  }, []);
  const build = `Wallstreet ${version}${import.meta.env.DEV ? " (development)" : ""} · build ${__BUILD__}`;

  const load = useCallback(() => {
    api.diagnostics().then(setEntries, (e) => {
      setEntries([]);
      setNote(errorMessage(e));
    });
  }, []);
  useEffect(load, [load]);

  const copy = async () => {
    try {
      await copyText(`${build}\n${asText(entries ?? [])}`);
      setNote("Copied: paste it into a message.");
    } catch (e) {
      setNote(errorMessage(e));
    }
  };

  return (
    <section className="settings-section">
      <h2>Diagnostics</h2>
      <p className="muted">
        What Wallstreet noted about itself: errors, crashes, its start, and what sync did with your other devices. Copy it to
        pass it on when something seems wrong. It stays on this device until you copy it.
      </p>
      <div className="small muted mono">{build}</div>
      <pre className="diagnostics-log">
        {entries === null ? "Loading…" : entries.length === 0 ? "Nothing noted yet." : asText(entries)}
      </pre>
      <div className="row">
        <button className="btn small" disabled={!entries?.length} onClick={() => void copy()}>
          Copy all
        </button>
        <button className="btn small ghost" onClick={load}>
          Refresh
        </button>
        <button
          className="btn small ghost"
          disabled={!entries?.length}
          onClick={() => void api.diagnosticsClear().then(load, (e) => setNote(errorMessage(e)))}
        >
          Clear
        </button>
      </div>
      {note && <div className="small muted">{note}</div>}
    </section>
  );
}
