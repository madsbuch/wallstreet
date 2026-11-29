// Errors the screens meet go to the diagnostics log (Settings → Diagnostics),
// where they can be read and copied. Adapted from madsbuch/learn-polish.
import { invoke } from "@tauri-apps/api/core";

/** The text of an error, whatever was thrown. */
export function describe(cause: unknown): string {
  if (typeof cause === "string") return cause;
  if (cause instanceof Error) return cause.message || cause.name;
  try {
    return JSON.stringify(cause) ?? String(cause);
  } catch {
    return String(cause);
  }
}

const recent = new Map<string, number>();

/**
 * Writes an error to the diagnostics log. The same message twice within a few
 * seconds is noted once; a log that can't be written is let be (the log must
 * never cause errors of its own).
 */
// Spec: DGN-4
export function logError(kind: string, message: string): void {
  const now = Date.now();
  const key = `${kind}|${message}`;
  const last = recent.get(key);
  if (last !== undefined && now - last < 5000) return;
  recent.set(key, now);
  if (recent.size > 200) recent.clear();
  console.error(`${kind}: ${message}`);
  invoke("diagnostics_note", { kind, message }).catch(() => undefined);
}

/** Notes what nothing else caught: uncaught exceptions and rejected promises. */
// Spec: DGN-4
export function logUncaught(): void {
  window.addEventListener("error", (event) => {
    const where = event.filename ? ` (${event.filename}:${event.lineno})` : "";
    logError("uncaught", `${event.error ? describe(event.error) : event.message}${where}`);
  });
  window.addEventListener("unhandledrejection", (event) => {
    logError("uncaught", describe(event.reason));
  });
}
