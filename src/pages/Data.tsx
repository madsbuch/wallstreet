import { useEffect, useRef, useState, type ReactNode } from "react";
import {
  api,
  DEPOT_KIND_LABEL,
  errorMessage,
  type DepotInfo,
  type DepotKind,
  type FxNeed,
  type IngestResult,
  type Report,
  type Status,
} from "../api";
import { Statements } from "../components/Statements";
import { formatDate, parseRate, rateToInput } from "../format";

type Log = { kind: "ok" | "error"; text: string; details?: string[] };

const KINDS = Object.keys(DEPOT_KIND_LABEL) as DepotKind[];

// Spec: DAT-1, DAT-4, DAT-5
export function Data({
  status,
  report,
  onChanged,
  onGoToSettings,
}: {
  status: Status;
  report: Report | null;
  onChanged: () => void;
  onGoToSettings: () => void;
}) {
  const [busy, setBusy] = useState(false);
  const [log, setLog] = useState<Log[]>([]);
  const [confirming, setConfirming] = useState(false);
  const [fetchingRates, setFetchingRates] = useState(false);

  const fetchRates = async () => {
    setFetchingRates(true);
    try {
      const r = await api.fetchFxRates();
      push({
        kind: "ok",
        text: r.days
          ? `Fetched ${r.days} daily ECB rates for ${r.currencies.join(", ")}.`
          : "Exchange rates are up to date.",
      });
      onChanged();
    } catch (e) {
      push({ kind: "error", text: `Exchange rates: ${errorMessage(e)}` });
    }
    setFetchingRates(false);
  };

  const push = (l: Log) => setLog((prev) => [l, ...prev].slice(0, 20));
  const run = (p: Promise<unknown>) => p.then(onChanged).catch((e) => push({ kind: "error", text: errorMessage(e) }));

  const ingestCsv = async (files: FileList) => {
    setBusy(true);
    for (const f of Array.from(files)) {
      try {
        const r: IngestResult = await api.ingestTransactions(f);
        push({
          kind: "ok",
          text: `${r.fileName}: ${r.rows} rows, ${r.stats.added} new, ${r.stats.updated} updated, ${r.stats.unchanged} already known`,
          details: r.warnings,
        });
      } catch (e) {
        push({ kind: "error", text: `${f.name}: ${errorMessage(e)}` });
      }
    }
    setBusy(false);
    onChanged();
  };

  const ingestList = async (files: FileList) => {
    const f = files[0];
    if (!f) return;
    setBusy(true);
    try {
      const r = await api.ingestPositivliste(f);
      push({ kind: "ok", text: `${r.sourceFile}: ${r.count} ISINs on the positivliste` });
    } catch (e) {
      push({ kind: "error", text: `${f.name}: ${errorMessage(e)}` });
    }
    setBusy(false);
    onChanged();
  };

  const clear = async () => {
    if (!confirming) {
      setConfirming(true);
      return;
    }
    setConfirming(false);
    await api.clearTransactions();
    push({ kind: "ok", text: "All transactions removed." });
    onChanged();
  };

  return (
    <div className="stack">
      <div className="import-grid">
        <FileCard
          title="Nordnet transactions"
          accept=".csv,.txt,text/csv,text/plain"
          multiple
          busy={busy}
          onFiles={ingestCsv}
          action="Choose CSV files"
          meta={`${status.transactionCount} transactions stored`}
        >
          In Nordnet, go to <em>Transaktioner og notaer</em>, pick a period and all accounts, and choose{" "}
          <em>Eksportér</em>. Overlapping exports are fine: rows are matched by Nordnet's transaction ID, so nothing is
          counted twice.
        </FileCard>
        <FileCard
          title="SKAT positivliste"
          accept=".xlsx,.xls,.xlsm,.ods"
          busy={busy}
          onFiles={ingestList}
          action="Choose Excel file"
          meta={
            status.positivliste
              ? `${status.positivliste.count} ISINs · ${status.positivliste.sourceFile} · ${formatDate(status.positivliste.importedAtUnix)}`
              : "Not imported yet"
          }
        >
          Download SKAT's list of share-based investment companies (aktiebaserede investeringsselskaber) from skat.dk.
          In a frit depot, funds on the list are lager under aktieindkomst. Importing a new list replaces the old one.
        </FileCard>
      </div>

      <Statements reader={status.reader} onChanged={onChanged} onGoToSettings={onGoToSettings} />

      {log.length > 0 && (
        <section className="card">
          <h2>This session</h2>
          <ul className="log">
            {log.map((l, i) => (
              <li key={i} className={l.kind}>
                {l.text}
                {l.details && l.details.length > 0 && (
                  <details>
                    <summary>{l.details.length} warning(s)</summary>
                    <ul>
                      {l.details.map((d) => (
                        <li key={d}>{d}</li>
                      ))}
                    </ul>
                  </details>
                )}
              </li>
            ))}
          </ul>
        </section>
      )}

      {status.depots.length > 0 && (
        <section className="card">
          <h2>Accounts</h2>
          <p className="muted">
            Tell Wallstreet what each Nordnet depot is. All frit depots are analysed together, sharing one average-cost
            pool per security, as the law requires. An aktiesparekonto and each pension account is its own account,
            where everything is lagerbeskattet.
          </p>
          <div className="depot-list">
            {status.depots.map((d) => (
              <DepotRow
                key={d.depot}
                depot={d}
                onKind={(k) => run(api.setDepotKind(d.depot, k))}
                onLabel={(l) => run(api.setDepotLabel(d.depot, l))}
              />
            ))}
          </div>
        </section>
      )}

      {report && report.fxNeeds.length > 0 && (
        <section className="card">
          <h2>Exchange rates · {report.account.label}</h2>
          <p className="muted">
            Some amounts in this account were settled in a foreign currency. Wallstreet converts each at the ECB
            reference rate of its trade date, which it fetches by itself. Without one it falls back to the ledger's own
            currency exchanges. A manual DKK rate for a year overrides both.
          </p>
          <div className="update-prices">
            <button className="btn" onClick={fetchRates} disabled={fetchingRates}>
              {fetchingRates ? "Fetching…" : "Fetch exchange rates"}
            </button>
            <span className="muted small">ECB euro reference rates · only currency codes and dates are sent</span>
          </div>
          <div className="table-wrap">
            <table className="num-table">
              <thead>
                <tr>
                  <th>Currency</th>
                  <th>Year</th>
                  <th>Rows</th>
                  <th>ECB (avg.)</th>
                  <th>From ledger</th>
                  <th>Manual DKK rate</th>
                </tr>
              </thead>
              <tbody>
                {report.fxNeeds.map((n) => (
                  <FxRow key={`${n.currency}-${n.year}`} need={n} onCommit={(r) => run(api.setFxRate(n.currency, n.year, r))} />
                ))}
              </tbody>
            </table>
          </div>
        </section>
      )}

      <section className="card">
        <h2>Storage</h2>
        <dl className="kv">
          <dt>Stored at</dt>
          <dd className="mono small break">{status.dataPath}</dd>
        </dl>
        {status.imports.length > 0 && (
          <>
            <h3>Recent imports</h3>
            <ul className="log">
              {status.imports.map((im, i) => (
                <li key={i}>
                  <span className="mono">{im.fileName}</span> · {formatDate(im.importedAtUnix)} · {im.added} new,{" "}
                  {im.updated} updated
                </li>
              ))}
            </ul>
          </>
        )}
        {status.transactionCount > 0 && (
          <div className="danger-zone">
            <button className={`btn danger ${confirming ? "" : "ghost"}`} onClick={clear} onBlur={() => setConfirming(false)}>
              {confirming ? "Click again to remove all transactions" : "Remove all transactions"}
            </button>
            <span className="muted small">Prices, accounts, tax treatments and the positivliste are kept.</span>
          </div>
        )}
      </section>
    </div>
  );
}

// Spec: DAT-2, ACC-6
function DepotRow({
  depot,
  onKind,
  onLabel,
}: {
  depot: DepotInfo;
  onKind: (k: DepotKind) => void;
  onLabel: (l: string | null) => void;
}) {
  const [label, setLabel] = useState(depot.label ?? "");
  useEffect(() => setLabel(depot.label ?? ""), [depot.label]);
  return (
    <div className="depot-row">
      <div className="depot-id">
        <span className="mono">{depot.depot || "(no depot)"}</span>
        <span className="muted small">{depot.transactionCount} rows</span>
      </div>
      <select value={depot.kind} onChange={(e) => onKind(e.target.value as DepotKind)} aria-label="Account type">
        {KINDS.map((k) => (
          <option key={k} value={k}>
            {DEPOT_KIND_LABEL[k]}
          </option>
        ))}
      </select>
      <input
        placeholder="Name (optional)"
        value={label}
        onChange={(e) => setLabel(e.target.value)}
        onBlur={() => label !== (depot.label ?? "") && onLabel(label.trim() || null)}
        onKeyDown={(e) => e.key === "Enter" && (e.target as HTMLInputElement).blur()}
        aria-label="Account name"
      />
    </div>
  );
}

// Spec: DAT-3, FX-1
function FxRow({ need, onCommit }: { need: FxNeed; onCommit: (rate: number | null) => void }) {
  const [text, setText] = useState(rateToInput(need.manualRate));
  useEffect(() => setText(rateToInput(need.manualRate)), [need.manualRate]);
  const commit = () => {
    const r = parseRate(text);
    if (r !== need.manualRate) onCommit(r);
  };
  return (
    <tr>
      <td className="mono">{need.currency}</td>
      <td>{need.year}</td>
      <td>
        {need.rows}
        {need.unconverted > 0 && <span className="tag warn-tag">{need.unconverted} unconverted</span>}
      </td>
      <td>{need.referenceRate != null ? rateToInput(need.referenceRate) : <span className="muted">–</span>}</td>
      <td>{need.ledgerRate != null ? rateToInput(need.ledgerRate) : <span className="muted">–</span>}</td>
      <td>
        <input
          className={`price-input ${need.unconverted > 0 ? "missing" : ""}`}
          inputMode="decimal"
          placeholder={need.unconverted > 0 ? "Needed" : "Optional"}
          value={text}
          onChange={(e) => setText(e.target.value)}
          onBlur={commit}
          onKeyDown={(e) => e.key === "Enter" && (e.target as HTMLInputElement).blur()}
          aria-label={`DKK per ${need.currency} in ${need.year}`}
        />
      </td>
    </tr>
  );
}

function FileCard(props: {
  title: string;
  accept: string;
  multiple?: boolean;
  busy: boolean;
  onFiles: (f: FileList) => void;
  action: string;
  meta: string;
  children: ReactNode;
}) {
  const ref = useRef<HTMLInputElement>(null);
  return (
    <section className="card file-card">
      <h2>{props.title}</h2>
      <p className="muted">{props.children}</p>
      <div className="file-card-foot">
        <span className="muted small">{props.meta}</span>
        <button className="btn" disabled={props.busy} onClick={() => ref.current?.click()}>
          {props.busy ? "Importing…" : props.action}
        </button>
      </div>
      <input
        ref={ref}
        type="file"
        hidden
        accept={props.accept}
        multiple={props.multiple}
        onChange={(e) => {
          if (e.target.files?.length) props.onFiles(e.target.files);
          e.target.value = "";
        }}
      />
    </section>
  );
}
