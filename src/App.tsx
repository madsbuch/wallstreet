import { useCallback, useEffect, useRef, useState } from "react";
import { api, errorMessage, DEPOT_KIND_LABEL, type Account, type Report, type Status } from "./api";
import { LogoMark, Wordmark } from "./components/Logo";
import { Data } from "./pages/Data";
import { Holdings } from "./pages/Holdings";
import { Overview } from "./pages/Overview";
import { Settings } from "./pages/Settings";
import { Transactions } from "./pages/Transactions";
import "./styles.css";

type Tab = "overview" | "holdings" | "transactions" | "data" | "settings";
// Spec: UI-1
const TABS: { id: Tab; label: string; icon: string }[] = [
  { id: "overview", label: "Overview", icon: "M4 19V9m6 10V5m6 14v-7m4 7H2" },
  { id: "holdings", label: "Holdings", icon: "M3 7h18M3 12h18M3 17h12" },
  { id: "transactions", label: "Ledger", icon: "M6 3h12v18l-3-2-3 2-3-2-3 2zM9 8h6M9 12h6" },
  { id: "data", label: "Data", icon: "M12 3v12m0 0-4-4m4 4 4-4M4 17v3h16v-3" },
  {
    id: "settings",
    label: "Settings",
    icon: "M12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6zM19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-2.9 1.2V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-2.9-1.2l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1A1.7 1.7 0 0 0 3 15H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.2-2.9l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 2.9-1.2V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 2.9 1.2l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1A1.7 1.7 0 0 0 21 9v0a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 2z",
  },
];

// Dev builds use their own key so they never share browser storage with production.
// Spec: DEV-2
const ACCOUNT_KEY = import.meta.env.DEV ? "wallstreet.dev.account" : "wallstreet.account";

function loadAccount(): string {
  try {
    return localStorage.getItem(ACCOUNT_KEY) ?? "frit";
  } catch {
    return "frit";
  }
}

// Spec: UI-5, DEV-3
export default function App() {
  const [tab, setTab] = useState<Tab>("overview");
  const [accountId, setAccountId] = useState<string>(loadAccount);
  const [status, setStatus] = useState<Status | null>(null);
  const [report, setReport] = useState<Report | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [version, setVersion] = useState(0);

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
    refresh();
  }, [refresh]);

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

  useEffect(() => {
    try {
      localStorage.setItem(ACCOUNT_KEY, accountId);
    } catch {
      /* storage unavailable: selection just won't persist */
    }
  }, [accountId]);

  const empty = status != null && status.transactionCount === 0;
  const noAccounts = status != null && !empty && status.accounts.length === 0;
  const activeTab: Tab = (empty || noAccounts) && tab !== "settings" ? "data" : tab;

  return (
    <div className="app">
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
        <nav className="tabs" aria-label="Sections">
          {TABS.map((t) => (
            <button
              key={t.id}
              className={activeTab === t.id ? "tab active" : "tab"}
              aria-current={activeTab === t.id ? "page" : undefined}
              disabled={(empty || noAccounts) && t.id !== "data" && t.id !== "settings"}
              onClick={() => setTab(t.id)}
            >
              <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true">
                <path d={t.icon} fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" />
              </svg>
              <span>{t.label}</span>
            </button>
          ))}
        </nav>
      </header>

      <main className="content">
        {error && <div className="callout error">{error}</div>}
        {empty && <Welcome />}
        {!status ? (
          !error && <div className="muted">Loading…</div>
        ) : activeTab === "settings" ? (
          <Settings status={status} onChanged={refresh} />
        ) : activeTab === "data" || !report ? (
          <Data status={status} report={report} onChanged={refresh} onGoToSettings={() => setTab("settings")} />
        ) : activeTab === "overview" ? (
          <Overview report={report} onGoToHoldings={() => setTab("holdings")} />
        ) : activeTab === "holdings" ? (
          <Holdings report={report} marketUpdatedAt={status.marketUpdatedAt} onChanged={refresh} />
        ) : (
          <Transactions depots={report.account.depots} version={version} />
        )}
      </main>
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
  if (accounts.length === 1) {
    return <span className="account-single">{accounts[0].label}</span>;
  }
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
