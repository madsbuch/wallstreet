import { createContext, useContext, useEffect, useState } from "react";
import type { Report, Status } from "../api";

/** What every place reads: the app's status, the selected account's report, and a way to reload both. */
export interface AppData {
  status: Status;
  report: Report | null;
  /** Bumped on every reload, for places that load more themselves (the ledger). */
  version: number;
  refresh: () => Promise<void>;
  /** Where the user was before opening the settings (dial.ENT-7). */
  returnTo: string;
}

export const AppDataContext = createContext<AppData | null>(null);

export function useAppData(): AppData {
  const data = useContext(AppDataContext);
  if (!data) throw new Error("useAppData outside the app's layout");
  return data;
}

/** The width below which the menu is a bar at the bottom (styles.css, UI-3). */
const NARROW = "(max-width: 720px)";

export function useNarrow(): boolean {
  const [narrow, setNarrow] = useState(() => window.matchMedia(NARROW).matches);
  useEffect(() => {
    const query = window.matchMedia(NARROW);
    const onChange = () => setNarrow(query.matches);
    query.addEventListener("change", onChange);
    return () => query.removeEventListener("change", onChange);
  }, []);
  return narrow;
}
