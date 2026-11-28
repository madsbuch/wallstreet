import { useCallback, useEffect, useRef, useState } from "react";
import { Navigate, Outlet, useLocation } from "react-router";
import { listen } from "@tauri-apps/api/event";
import { api, errorMessage, DEPOT_KIND_LABEL, type Account, type Report, type Status } from "../api";
import { AnalystPanel } from "../components/Analyst";
import { Icon, ICONS } from "../components/Icon";
import { LogoMark, Wordmark } from "../components/Logo";
import { AppDataContext } from "../lib/appData";
import { Link, useNavigate } from "../router";
import "../styles.css";

// Spec: UI-1, dial.ENT-1
const PLACES = [
  { to: "/overview", label: "Overview", icon: ICONS.overview },
  { to: "/holdings", label: "Holdings", icon: ICONS.holdings },
  { to: "/ledger", label: "Ledger", icon: ICONS.ledger },
  { to: "/data", label: "Data", icon: ICONS.data },
] as const;

// Dev builds use their own keys so they never share browser storage with production.
// Spec: DEV-2
const ACCOUNT_KEY = import.meta.env.DEV ? "wallstreet.dev.account" : "wallstreet.account";
const PANEL_KEY = import.meta.env.DEV ? "wallstreet.dev.analyst-open" : "wallstreet.analyst-open";

function stored(key: string): string | null {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}
function store(key: string, value: string) {
  try {
    localStorage.setItem(key, value);
  } catch {
    /* storage unavailable: the choice just won't persist */
  }
}

/** The app's frame: header, main menu, the settings entry and the analyst's panel, around the open place. */
// Spec: UI-5, DEV-3, UI-7
export default function Layout() {
  const [accountId, setAccountId] = useState<string>(() => stored(ACCOUNT_KEY) ?? "frit");
  const [status, setStatus] = useState<Status | null>(null);
  const [report, setReport] = useState<Report | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [version, setVersion] = useState(0);
  const [panelOpen, setPanelOpen] = useState(() => stored(PANEL_KEY) === "1");
  const location = useLocation();
  const navigate = useNavigate();

  const refresh = useCallback(async () => {
    try {
      const s = await api.status();
      setStatus(s);
      // Fall back to the first account if the remembered one no longer exists.
      const id = s.accounts.some((a) => a.id === accountId) ? accountId : s.accounts[0]?.id;
      if (id && id !== accountId) setAccountId(id);
      setReport(id ? await api.report(id) : null);
      setError(null);
      setVersion((v) => v + 1);
    } catch (e) {
      setError(errorMessage(e));
    }
  }, [accountId]);

  useEffect(() => {
    void refresh();
  }, [refresh]);
  useEffect(() => store(ACCOUNT_KEY, accountId), [accountId]);
  useEffect(() => store(PANEL_KEY, panelOpen ? "1" : "0"), [panelOpen]);

  // Amounts in a foreign currency without a rate: fetch the ECB reference rates
  // by itself, once per session, and show the result.
  // Spec: FX-8
  const fxTried = useRef(false);
  useEffect(() => {
    if (fxTried.current || !report?.fxNeeds.some((n) => n.unconverted > 0)) return;
    fxTried.current = true;
    api.fetchFxRates().then(refresh, () => {
      /* Offline or refused: the amounts stay flagged, and Data can fetch again (FX-11). */
    });
  }, [report, refresh]);

  // Changes from another device arrived: show them.
  // Spec: tandem.SYN-1
  useEffect(() => {
    const unlisten = listen("sync-changed", () => void refresh()).catch(() => () => {});
    return () => {
      void unlisten.then((f) => f());
    };
  }, [refresh]);

  // Where the user was before opening the settings, to go back there on leaving them.
  // Spec: dial.ENT-7
  const inSettings = location.pathname === "/settings" || location.pathname.startsWith("/settings/");
  const [returnTo, setReturnTo] = useState("/overview");
  useEffect(() => {
    if (!inSettings) setReturnTo(location.pathname + location.search);
  }, [inSettings, location.pathname, location.search]);

  // The macOS app menu's "Settings…" and ⌘, (the menu item sends "open-settings"); Ctrl+, elsewhere.
  // Spec: dial.ENT-5
  useEffect(() => {
    const unlisten = listen("open-settings", () => navigate("/settings")).catch(() => () => {});
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "," && (e.metaKey || e.ctrlKey) && !e.altKey && !e.shiftKey) {
        e.preventDefault();
        navigate("/settings");
      }
    };
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("keydown", onKey);
      void unlisten.then((f) => f());
    };
  }, [navigate]);

  const empty = status != null && status.transactionCount === 0;
  const noAccounts = status != null && !empty && status.accounts.length === 0;
  const locked = empty || noAccounts;
  // Until there is a ledger, only Data and the settings can be opened.
  if (locked && !inSettings && location.pathname !== "/data") return <Navigate to="/data" replace />;

  return (
    <div className={panelOpen ? "app with-panel" : "app"}>
      <header className="topbar">
        <Wordmark />
        {import.meta.env.DEV && (
          <span className="dev-badge" title="Development build: separate data directory">
            DEV
          </span>
        )}
        {status && status.accounts.length > 0 && (
          <AccountPicker accounts={status.accounts} selected={accountId} onChange={setAccountId} />
        )}
        <nav className="tabs" aria-label="Places">
          {PLACES.map((p) => {
            const current = !inSettings && (location.pathname === p.to || location.pathname.startsWith(`${p.to}/`));
            const disabled = locked && p.to !== "/data";
            return disabled ? (
              <span key={p.to} className="tab disabled" aria-disabled="true">
                <Icon d={p.icon} />
                <span>{p.label}</span>
              </span>
            ) : (
              <Link key={p.to} to={p.to} className={current ? "tab active" : "tab"} aria-current={current ? "page" : undefined}>
                <Icon d={p.icon} />
                <span>{p.label}</span>
              </Link>
            );
          })}
        </nav>
        {/* Spec: dial.ENT-2, dial.ENT-4, dial.ENT-6, UI-9 */}
        <div className="topbar-end">
          {status && (
            <button
              className={panelOpen ? "icon-btn active" : "icon-btn"}
              onClick={() => setPanelOpen((o) => !o)}
              aria-pressed={panelOpen}
              title="Analyst"
            >
              <Icon d={ICONS.analyst} />
              <span className="icon-btn-label">Analyst</span>
            </button>
          )}
          <Link
            to="/settings"
            className={inSettings ? "icon-btn active" : "icon-btn"}
            aria-current={inSettings ? "page" : undefined}
            title="Settings (⌘,)"
          >
            <Icon d={ICONS.settings} />
            <span className="icon-btn-label">Settings</span>
          </Link>
        </div>
      </header>

      <div className="body">
        <main className="content">
          {error && <div className="callout error">{error}</div>}
          {empty && !inSettings && <Welcome />}
          {!status ? (
            !error && <div className="muted">Loading…</div>
          ) : (
            <AppDataContext.Provider value={{ status, report, version, refresh, returnTo }}>
              <Outlet />
            </AppDataContext.Provider>
          )}
        </main>
        {status && panelOpen && (
          <AnalystPanel
            status={status}
            onClose={() => setPanelOpen(false)}
            onChanged={refresh}
          />
        )}
      </div>
    </div>
  );
}

// Spec: UI-2
function AccountPicker({
  accounts,
  selected,
  onChange,
}: {
  accounts: Account[];
  selected: string;
  onChange: (id: string) => void;
}) {
  const only = accounts.length === 1 ? accounts[0] : undefined;
  if (only) return <span className="account-single">{only.label}</span>;
  return (
    <label className="account-picker">
      <span className="sr-only">Account</span>
      <select value={selected} onChange={(e) => onChange(e.target.value)}>
        {accounts.map((a) => (
          <option key={a.id} value={a.id}>
            {a.label}
            {a.label.startsWith(DEPOT_KIND_LABEL[a.kind]) ? "" : ` · ${DEPOT_KIND_LABEL[a.kind]}`}
          </option>
        ))}
      </select>
    </label>
  );
}

function Welcome() {
  return (
    <section className="welcome">
      <LogoMark size={72} />
      <div>
        <h1>Welcome to Wallstreet</h1>
        <p className="muted">
          See how much of your investments' growth falls under <strong>lagerbeskatning</strong> and how much under{" "}
          <strong>realisationsbeskatning</strong>, across your frit depot, aktiesparekonto and pension accounts. Start
          by importing your Nordnet transactions and SKAT's positivliste. Everything stays on this device.
        </p>
      </div>
    </section>
  );
}
